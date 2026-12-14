//! The live connection: Lightspeed over Facebook's realtime gateway (`dgw`).
//!
//! Each synced database gets a persistent stream: Relay asks it for everything since its
//! cursor, follows the cursors until caught up, and then keeps the stream open, as the
//! server pushes every new message, edit and read receipt on it. Tasks (one more page of
//! the chat list, one more page of a chat's history) go on one-off streams, and their
//! answers arrive either there or as pushes; both are filed the same way.
//!
//! Once caught up, Relay walks back through the chat list and then through each chat's
//! history, a page at a time and slowly, so the whole conversation ends up in the log.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use serde_json::Value;
use tokio::sync::mpsc;

use super::dgw::{self, Frame, Incoming, Socket};
use super::http::FbError;
use super::lightspeed::{Batch, ThreadRange};
use super::{Command, Live, Shared, RELOAD_AFTER};
use crate::messenger_index as index;

/// The databases kept live: inbox, people, encrypted chats' list, reactions.
pub const SYNCED: [i64; 4] = [1, 2, 95, 104];
const PING_EVERY: Duration = Duration::from_secs(10);
const SILENCE: Duration = Duration::from_secs(30);
const ANSWER_WITHIN: Duration = Duration::from_secs(30);
/// Pauses between background pages, to stay well clear of Facebook's rate limits.
const THREAD_PAGE_PAUSE: Duration = Duration::from_secs(2);
const HISTORY_PAGE_PAUSE: Duration = Duration::from_secs(3);
/// Thread-list pages per connection (about 20 chats each).
const MAX_THREAD_PAGES: usize = 300;
/// A chat whose history fetch fails this often is skipped.
const MAX_HISTORY_FAILURES: u8 = 3;
/// Recursive catch-up requests per database per connection.
const MAX_FOLLOW: usize = 200;

/// Why a connection ended.
pub enum End {
    /// Lost, closed or broken: connect the socket again.
    Lost(FbError),
    /// The gateway no longer takes this session (or the page is old): load the page again.
    Reload(String),
    /// The user did something (log in again, log out) that replaces this connection.
    Command(Command),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Db(i64),
    Task,
}

struct Stream {
    kind: Kind,
    next_ack: u16,
}

enum Pending {
    Sync { db: i64, sent: Option<String>, at: Instant },
    Task { stream: u16, what: String, at: Instant },
}

/// The history page being fetched.
struct HistoryFetch {
    key: String,
    reference: Option<String>,
    at: Instant,
    got_range: bool,
}

struct Run<'a> {
    shared: &'a Shared,
    live: &'a mut Live,
    socket: Socket,
    app_id: String,
    streams: HashMap<u16, Stream>,
    db_streams: HashMap<i64, u16>,
    next_stream: u16,
    pending: HashMap<u64, Pending>,
    follows: HashMap<i64, usize>,
    reopened: HashMap<i64, usize>,
    synced: HashSet<i64>,
    last_heard: Instant,
    out: Vec<u8>,
    /// The thread-list page being fetched: (sync group, asked at, min thread key then).
    thread_page: Option<(i64, Instant, i64)>,
    thread_pages: usize,
    history: Option<HistoryFetch>,
    /// Chats to fetch the latest messages of (after a sequence-only push).
    refresh: Vec<String>,
    next_background: Instant,
    resnapshot_at: Option<Instant>,
    last_resnapshot: Option<Instant>,
    dirty: bool,
}

fn epoch_id() -> u64 {
    let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
    (ms << 22) | (rand::random::<u32>() as u64 & 0x3f_ffff)
}

fn json_str(s: Option<&str>) -> String {
    match s {
        Some(s) => serde_json::to_string(s).unwrap_or_else(|_| "null".into()),
        None => "null".into(),
    }
}

/// Connects the socket and keeps it until it ends; files everything it brings.
pub async fn run(shared: &Shared, live: &mut Live, rx: &mut mpsc::UnboundedReceiver<Command>) -> End {
    let page = &live.session.page;
    let app_id = page.text("CurrentUserInitialData", "APP_ID");
    let url = dgw::url(&page.text("DGWWebConfig", "appId"), &page.device_id(), &page.user_id());
    shared.log("opening the realtime socket");
    let socket = match Socket::connect(&url, &live.session.cookies.header()).await {
        Ok(s) => s,
        Err(e) => return End::Lost(e),
    };
    shared.log("realtime socket open");
    let mut run = Run {
        shared,
        live,
        socket,
        app_id,
        streams: HashMap::new(),
        db_streams: HashMap::new(),
        next_stream: 0,
        pending: HashMap::new(),
        follows: HashMap::new(),
        reopened: HashMap::new(),
        synced: HashSet::new(),
        last_heard: Instant::now(),
        out: vec![],
        thread_page: None,
        thread_pages: 0,
        history: None,
        refresh: vec![],
        next_background: Instant::now() + Duration::from_secs(5),
        resnapshot_at: None,
        last_resnapshot: None,
        dirty: false,
    };
    let end = run.serve(rx).await;
    if run.dirty {
        run.shared.save(&run.live.saved);
    }
    run.socket.close().await;
    end
}

impl Run<'_> {
    async fn serve(&mut self, rx: &mut mpsc::UnboundedReceiver<Command>) -> End {
        if !self.live.fetched_threads {
            self.live.fetched_threads = true;
            self.initial_thread_fetch();
        }
        for db in SYNCED {
            self.open_db(db);
        }
        if let Err(e) = self.flush().await {
            return End::Lost(e);
        }
        let mut ticker = tokio::time::interval(PING_EVERY);
        ticker.tick().await;
        loop {
            tokio::select! {
                cmd = rx.recv() => {
                    return match cmd {
                        Some(cmd) => End::Command(cmd),
                        None => End::Lost(FbError::Other("Relay is shutting down".into())),
                    };
                }
                incoming = self.socket.next() => {
                    match incoming {
                        Err(e) => return End::Lost(e),
                        Ok(Incoming::Closed(code, reason)) => {
                            self.shared.log(format!("socket closed by Facebook: {code} {reason}"));
                            return match code {
                                4003 => End::Reload("the realtime gateway refused the session".into()),
                                _ => End::Lost(FbError::Other(format!("the realtime socket closed ({code})"))),
                            };
                        }
                        Ok(Incoming::Frames(frames, note)) => {
                            self.last_heard = Instant::now();
                            if let Some(note) = note {
                                self.shared.log(note);
                            }
                            for frame in frames {
                                if let Some(end) = self.on_frame(frame) {
                                    let _ = self.flush().await;
                                    return end;
                                }
                            }
                        }
                    }
                }
                _ = ticker.tick() => {
                    if self.last_heard.elapsed() > SILENCE {
                        return End::Lost(FbError::Other("the realtime socket went silent".into()));
                    }
                    if self.live.loaded_at.elapsed() > RELOAD_AFTER {
                        return End::Reload("daily refresh of the page's tokens".into());
                    }
                    if let Some(end) = self.check_timeouts() {
                        return end;
                    }
                    if let Err(e) = self.socket.ping().await {
                        return End::Lost(e);
                    }
                    if self.dirty {
                        self.dirty = false;
                        self.shared.save(&self.live.saved);
                    }
                }
            }
            if self.resnapshot_at.is_some_and(|at| Instant::now() >= at) {
                if let Some(end) = self.resnapshot().await {
                    return end;
                }
            }
            self.background();
            if let Err(e) = self.flush().await {
                return End::Lost(e);
            }
        }
    }

    async fn flush(&mut self) -> Result<(), FbError> {
        if self.out.is_empty() {
            return Ok(());
        }
        let bytes = std::mem::take(&mut self.out);
        self.socket.send(bytes).await
    }

    fn new_stream(&mut self, kind: Kind) -> u16 {
        loop {
            let id = self.next_stream;
            self.next_stream = self.next_stream.wrapping_add(1);
            if !self.streams.contains_key(&id) {
                self.streams.insert(id, Stream { kind, next_ack: 0 });
                return id;
            }
        }
    }

    fn request_id(&mut self) -> u64 {
        let saved = &mut self.live.saved;
        saved.request_id = saved.request_id.wrapping_add(1);
        if saved.request_id == 0 {
            saved.request_id = 1;
        }
        self.dirty = true;
        saved.request_id as u64
    }

    fn envelope(&self, request_id: u64, kind: u8, payload: &str) -> Vec<u8> {
        serde_json::json!({"app_id": self.app_id, "payload": payload, "request_id": request_id, "type": kind})
            .to_string()
            .into_bytes()
    }

    /// The request that syncs a database from where Relay is.
    fn db_query(&mut self, db: i64) -> (u64, Vec<u8>, Option<String>) {
        let send_params = self.live.saved.send_params.get(&db).copied().unwrap_or(matches!(db, 2 | 104));
        let cursor = self.live.saved.cursors.get(&db).cloned().filter(|c| !c.is_empty());
        let (kind, cursor_sent, params) = if send_params || cursor.is_none() {
            (1u8, None, self.live.session.page.sync_params(db))
        } else {
            (2u8, cursor.clone(), None)
        };
        let inner = format!(
            r#"{{"database":{db},"last_applied_cursor":{},"sync_params":{},"epoch_id":{},"version":{},"failure_count":null}}"#,
            json_str(cursor_sent.as_deref()),
            json_str(params.as_deref()),
            epoch_id(),
            self.live.session.page.version_id
        );
        let id = self.request_id();
        (id, self.envelope(id, kind, &inner), cursor_sent)
    }

    fn open_db(&mut self, db: i64) {
        let stream = self.new_stream(Kind::Db(db));
        self.db_streams.insert(db, stream);
        let (id, body, sent) = self.db_query(db);
        self.pending.insert(id, Pending::Sync { db, sent, at: Instant::now() });
        dgw::estab(&mut self.out, stream, b"");
        dgw::data(&mut self.out, stream, 0, true, &body);
        if let Some(s) = self.streams.get_mut(&stream) {
            s.next_ack = 1;
        }
    }

    /// Asks a database again, on its open stream.
    fn query_db(&mut self, db: i64) {
        let Some(&stream) = self.db_streams.get(&db) else {
            self.open_db(db);
            return;
        };
        let (id, body, sent) = self.db_query(db);
        self.pending.insert(id, Pending::Sync { db, sent, at: Instant::now() });
        let ack = self.streams.get_mut(&stream).map(|s| {
            let a = s.next_ack;
            s.next_ack = (s.next_ack + 1) & 0x7fff;
            a
        });
        dgw::data(&mut self.out, stream, ack.unwrap_or(0), true, &body);
    }

    /// Sends tasks (label, queue, payload JSON) in one batch on a one-off stream.
    fn tasks(&mut self, what: &str, tasks: &[(&str, String, String)]) {
        let list: Vec<String> = tasks
            .iter()
            .map(|(label, queue, payload)| {
                let id = self.live.task_id;
                self.live.task_id += 1;
                format!(
                    r#"{{"failure_count":null,"label":"{label}","payload":{},"queue_name":{},"task_id":{id}}}"#,
                    json_str(Some(payload)),
                    json_str(Some(queue))
                )
            })
            .collect();
        let batch = format!(
            r#"{{"epoch_id":{},"tasks":[{}],"version_id":"{}"}}"#,
            epoch_id(),
            list.join(","),
            self.live.session.page.version_id
        );
        let stream = self.new_stream(Kind::Task);
        let id = self.request_id();
        let body = self.envelope(id, 3, &batch);
        self.pending.insert(id, Pending::Task { stream, what: what.to_string(), at: Instant::now() });
        dgw::estab(&mut self.out, stream, b"{}");
        dgw::data(&mut self.out, stream, 0, true, &body);
    }

    fn fetch_threads_task(&self, group: i64, parent: i64, key: i64, activity: i64, cursor: Option<&str>) -> (&'static str, String, String) {
        (
            "145",
            "trq".into(),
            format!(
                r#"{{"is_after":0,"parent_thread_key":{parent},"reference_thread_key":{key},"reference_activity_timestamp":{activity},"additional_pages_to_fetch":0,"cursor":{},"messaging_tag":null,"sync_group":{group}}}"#,
                json_str(cursor)
            ),
        )
    }

    /// The first connection's chat-list request, as Messenger's web client makes it.
    fn initial_thread_fetch(&mut self) {
        let mut parents = self.live.ptks.clone();
        if !parents.contains(&-1) {
            parents.push(-1);
        }
        let cursor = self.live.saved.cursors.get(&1).cloned();
        let mut tasks = vec![];
        for p in parents {
            tasks.push(self.fetch_threads_task(1, p, 0, 9_999_999_999_999, cursor.as_deref()));
            tasks.push(self.fetch_threads_task(95, p, 0, 9_999_999_999_999, None));
        }
        self.tasks("chat list", &tasks);
    }

    fn on_frame(&mut self, frame: Frame) -> Option<End> {
        match frame {
            Frame::Ping => dgw::pong_into(&mut self.out),
            Frame::Pong | Frame::Ack { .. } => {}
            Frame::Deauth => self.shared.log("the gateway sent a deauth frame"),
            Frame::Drain(reason) => {
                self.shared.log(format!("the gateway asks to reconnect (drain {reason})"));
                return Some(End::Lost(FbError::Other("the gateway is draining connections".into())));
            }
            Frame::Estab { stream, params } => {
                if !dgw::estab_ok(&params) {
                    let text = String::from_utf8_lossy(&params).chars().take(200).collect::<String>();
                    let kind = self.streams.remove(&stream).map(|s| s.kind);
                    self.shared.log(format!("stream {stream} ({kind:?}) refused: {text}"));
                    self.pending.retain(|_, p| !matches!(p, Pending::Task { stream: s, .. } if *s == stream));
                    if let Some(Kind::Db(db)) = kind {
                        self.db_streams.remove(&db);
                        self.pending.retain(|_, p| !matches!(p, Pending::Sync { db: d, .. } if *d == db));
                        if db == 1 {
                            return Some(End::Lost(FbError::Other(format!("the inbox stream was refused: {text}"))));
                        }
                    }
                }
            }
            Frame::End { stream, reason } => {
                let kind = self.streams.remove(&stream).map(|s| s.kind);
                if let Some(Kind::Db(db)) = kind {
                    self.db_streams.remove(&db);
                    self.shared.log(format!("the stream of database {db} ended (reason {reason:?})"));
                    if db == 1 {
                        return Some(End::Lost(FbError::Other("the inbox stream ended".into())));
                    }
                    let n = self.reopened.entry(db).or_default();
                    *n += 1;
                    if *n <= 3 {
                        self.open_db(db);
                    }
                }
            }
            Frame::Data { stream, ack, needs_ack, payload } => {
                let kind = self.streams.get(&stream).map(|s| s.kind);
                let end = self.on_data(kind, &payload);
                if needs_ack {
                    dgw::ack(&mut self.out, stream, ack);
                }
                if kind == Some(Kind::Task) {
                    dgw::end(&mut self.out, stream);
                    self.streams.remove(&stream);
                }
                return end;
            }
        }
        None
    }

    fn on_data(&mut self, kind: Option<Kind>, raw: &[u8]) -> Option<End> {
        let v: Value = match serde_json::from_slice(raw) {
            Ok(v) => v,
            Err(_) => {
                self.shared.log(format!("unreadable data frame ({} bytes)", raw.len()));
                return None;
            }
        };
        let pending = v.get("request_id").and_then(|r| r.as_u64()).and_then(|id| self.pending.remove(&id));
        let Some(payload) = v.get("payload").and_then(|p| p.as_str()) else {
            let text: String = v.to_string().chars().take(300).collect();
            self.shared.log(format!("frame without a payload: {text}"));
            if let Some(Pending::Sync { db: 1, .. }) = pending {
                return Some(End::Lost(FbError::Other("the inbox sync was refused".into())));
            }
            return None;
        };
        let label = match (&pending, kind) {
            (Some(Pending::Sync { db, sent: None, .. }), _) => format!("socket sync {db} (from scratch)"),
            (Some(Pending::Sync { db, .. }), _) => format!("socket sync {db}"),
            (Some(Pending::Task { what, .. }), _) => what.clone(),
            (None, Some(Kind::Db(db))) => format!("push on {db}"),
            (None, _) => "push".into(),
        };
        let own = self.live.own_id.clone();
        let batch = self.shared.take(&label, payload, &own)?;
        self.after(&batch, pending, kind);
        if !batch.messages.is_empty() || !batch.threads.is_empty() {
            self.shared.refresh_counts();
        }
        None
    }

    /// Bookkeeping after a payload is filed: cursors, catching up, pages.
    fn after(&mut self, batch: &Batch, pending: Option<Pending>, kind: Option<Kind>) {
        self.live.note(batch);
        // Sync positions.
        let mut resync = vec![];
        for c in batch.cursors.iter().filter(|c| SYNCED.contains(&c.database)) {
            if !c.next.is_empty() {
                self.live.saved.cursors.insert(c.database, c.next.clone());
                self.live.saved.send_params.insert(c.database, c.send_params);
                self.dirty = true;
            }
            if c.resync && pending.is_none() {
                resync.push(c.database);
            }
        }
        for db in resync {
            self.shared.log(format!("database {db}: Facebook asks to sync again"));
            self.query_db(db);
        }
        // Catching up: follow the cursor until it stops moving.
        if let Some(Pending::Sync { db, ref sent, .. }) = pending {
            let more = batch.cursors.iter().find(|c| c.database == db).is_some_and(|c| {
                !c.next.is_empty()
                    && c.next != c.current
                    && Some(&c.next) != sent.as_ref()
                    && c.next != "dummy_cursor"
            });
            let n = self.follows.entry(db).or_default();
            *n += 1;
            if more && *n < MAX_FOLLOW {
                self.query_db(db);
            } else if self.synced.insert(db) {
                self.shared.log(format!("database {db} is live"));
                if db == 1 {
                    self.shared.set(|s| {
                        s.state = "connected".into();
                        s.connected = true;
                        s.error = None;
                    });
                }
            }
        }
        // A push that only says "something changed" (some accounts get no content on the
        // socket): take a fresh inbox snapshot shortly.
        if pending.is_none() && kind == Some(Kind::Db(1)) && batch.messages.is_empty() && sequence_only(batch) {
            let since = self.last_resnapshot.map(|t| t.elapsed()).unwrap_or(Duration::from_secs(60));
            let wait = Duration::from_secs(30).saturating_sub(since).max(Duration::from_secs(3));
            let at = Instant::now() + wait;
            if self.resnapshot_at.is_none_or(|t| t > at) {
                self.resnapshot_at = Some(at);
            }
        }
        // The chat list's next page.
        if let Some((group, _, before)) = self.thread_page {
            if batch.thread_ranges.iter().any(|r| r.sync_group == group) {
                self.thread_page = None;
                if let Some(entry) = self.live.keystore.get_mut(&group) {
                    if !entry.has_more_before || entry.min_thread_key == before {
                        entry.has_more_before = false;
                        self.live.saved.thread_list_done.insert(group);
                        self.dirty = true;
                        self.shared.log(format!("chat list {group}: all pages fetched"));
                    }
                }
            }
        }
        // A chat's history page.
        let mut done = vec![];
        for r in &batch.message_ranges {
            if !r.has_more_before {
                done.push(r.thread_key.clone());
            }
            if let Some(h) = self.history.as_mut() {
                if h.key == r.thread_key {
                    h.got_range = true;
                    if r.has_more_before && r.min_id.is_empty() {
                        done.push(r.thread_key.clone());
                    }
                }
            }
        }
        for (key, _) in &batch.range_ends {
            done.push(key.clone());
        }
        for key in done {
            if self.live.saved.history_done.insert(key.clone()) {
                self.dirty = true;
            }
        }
        if let Some(h) = &self.history {
            if h.got_range {
                self.finish_history(true);
            }
        }
    }

    /// Ends the history fetch in progress; a fetch that brought nothing counts against
    /// the chat.
    fn finish_history(&mut self, answered: bool) {
        let Some(h) = self.history.take() else { return };
        let oldest = self.shared.db(|c| index::oldest_message(c, &h.key)).ok().flatten().map(|(_, id)| id);
        let moved = oldest.is_some() && oldest != h.reference;
        if !(answered && moved) && !self.live.saved.history_done.contains(&h.key) {
            let n = self.live.saved.history_failures.entry(h.key.clone()).or_default();
            *n += 1;
            if *n >= MAX_HISTORY_FAILURES {
                self.shared.log(format!("history of chat {}: no further pages; skipping it", h.key));
                self.live.saved.history_done.insert(h.key.clone());
            }
        }
        if self.live.saved.history_done.contains(&h.key) {
            self.shared.log(format!("history of chat {} is complete", h.key));
        }
        self.dirty = true;
        self.next_background = Instant::now() + HISTORY_PAGE_PAUSE;
    }

    fn check_timeouts(&mut self) -> Option<End> {
        let now = Instant::now();
        let late: Vec<u64> = self
            .pending
            .iter()
            .filter(|(_, p)| match p {
                Pending::Sync { at, .. } | Pending::Task { at, .. } => now.duration_since(*at) > ANSWER_WITHIN,
            })
            .map(|(id, _)| *id)
            .collect();
        for id in late {
            match self.pending.remove(&id) {
                Some(Pending::Sync { db, .. }) => {
                    self.shared.log(format!("database {db} did not answer"));
                    if db == 1 {
                        return Some(End::Lost(FbError::Other("the inbox did not answer".into())));
                    }
                }
                Some(Pending::Task { stream, what, .. }) => {
                    // Answers to tasks often come as pushes instead; that's fine.
                    if self.streams.remove(&stream).is_some() {
                        dgw::end(&mut self.out, stream);
                    }
                    let _ = what;
                }
                None => {}
            }
        }
        if let Some((group, _, _)) = self.thread_page.filter(|(_, at, _)| now.duration_since(*at) > ANSWER_WITHIN) {
            self.thread_page = None;
            self.shared.log(format!("chat list {group}: a page did not come"));
            if let Some(k) = self.live.keystore.get_mut(&group) {
                k.has_more_before = false;
            }
        }
        if self.history.as_ref().is_some_and(|h| now.duration_since(h.at) > ANSWER_WITHIN) {
            self.finish_history(false);
        }
        None
    }

    /// One step of background fetching, when the inbox is live and nothing is in flight.
    fn background(&mut self) {
        if !self.synced.contains(&1) || Instant::now() < self.next_background {
            return;
        }
        if self.thread_page.is_some() || self.history.is_some() {
            return;
        }
        // Chats whose latest messages Relay hasn't seen.
        if let Some(key) = self.refresh.pop() {
            if let Ok(k) = key.parse::<i64>() {
                let payload = format!(
                    r#"{{"thread_fbid":{k},"force_upsert":0,"use_open_messenger_transport":0,"sync_group":1,"metadata_only":0,"preview_only":0}}"#
                );
                self.tasks(&format!("latest of chat {key}"), &[("209", key.clone(), payload)]);
            }
            self.next_background = Instant::now() + THREAD_PAGE_PAUSE;
            return;
        }
        // The chat list, page by page.
        for group in [1, 95] {
            if self.live.saved.thread_list_done.contains(&group) || self.thread_pages >= MAX_THREAD_PAGES {
                continue;
            }
            let Some(k) = self.live.keystore.get(&group).cloned() else { continue };
            if !k.has_more_before {
                continue;
            }
            let cursor = self.live.saved.cursors.get(&group).cloned();
            let task = self.fetch_threads_task(group, k.parent, k.min_thread_key, k.min_activity_ms, cursor.as_deref());
            self.thread_pages += 1;
            self.thread_page = Some((group, Instant::now(), k.min_thread_key));
            self.tasks(&format!("chat list {group} page {}", self.thread_pages), &[task]);
            self.next_background = Instant::now() + THREAD_PAGE_PAUSE;
            return;
        }
        // Each chat's history, newest chats first.
        let done = &self.live.saved.history_done;
        let next = self
            .shared
            .db(|c| index::history_threads(c))
            .ok()
            .and_then(|keys| keys.into_iter().find(|k| !done.contains(k)));
        let Some(key) = next else {
            self.next_background = Instant::now() + Duration::from_secs(600);
            return;
        };
        let Ok(k) = key.parse::<i64>() else {
            self.live.saved.history_done.insert(key);
            return;
        };
        let oldest = self.shared.db(|c| index::oldest_message(c, &key)).ok().flatten();
        let (what, task) = match &oldest {
            Some((at, mid)) => {
                let cursor = self.live.saved.cursors.get(&1).cloned();
                (
                    format!("history of chat {key}"),
                    (
                        "228",
                        format!("mrq.{key}"),
                        format!(
                            r#"{{"thread_key":{k},"direction":0,"reference_timestamp_ms":{at},"reference_message_id":{},"sync_group":1,"cursor":{}}}"#,
                            json_str(Some(mid)),
                            json_str(cursor.as_deref())
                        ),
                    ),
                )
            }
            None => (
                format!("first messages of chat {key}"),
                (
                    "209",
                    key.clone(),
                    format!(
                        r#"{{"thread_fbid":{k},"force_upsert":0,"use_open_messenger_transport":0,"sync_group":1,"metadata_only":0,"preview_only":0}}"#
                    ),
                ),
            ),
        };
        self.history = Some(HistoryFetch { key: key.clone(), reference: oldest.map(|(_, id)| id), at: Instant::now(), got_range: false });
        self.tasks(&what, &[task]);
        self.next_background = Instant::now() + HISTORY_PAGE_PAUSE;
    }

    /// Takes a fresh inbox snapshot over HTTP (for sequence-only pushes) and asks for the
    /// latest messages of every chat that moved.
    async fn resnapshot(&mut self) -> Option<End> {
        self.resnapshot_at = None;
        self.last_resnapshot = Some(Instant::now());
        let payload = match self.live.session.ls_sync(1, None).await {
            Ok(p) => p,
            Err(e) if e.is_permanent() => return Some(End::Reload(e.to_string())),
            Err(e) => {
                self.shared.log(format!("inbox snapshot failed: {e}"));
                return None;
            }
        };
        let own = self.live.own_id.clone();
        let Some(batch) = self.shared.take("inbox snapshot", &payload.payload, &own) else { return None };
        for t in batch.threads.iter().filter(|t| t.is_chat()) {
            let Some(activity) = t.last_activity else { continue };
            let newest = self.shared.db(|c| index::newest_at(c, &t.key)).ok().flatten().unwrap_or(0);
            if activity > newest + 1000 && !self.refresh.contains(&t.key) {
                self.refresh.push(t.key.clone());
            }
        }
        // Snapshots pause the socket's pushes until the inbox is asked again.
        if let Some(c) = batch.cursors.iter().find(|c| c.database == 1 && !c.next.is_empty()) {
            self.live.saved.cursors.insert(1, c.next.clone());
            self.live.saved.send_params.insert(1, false);
            self.dirty = true;
        }
        self.query_db(1);
        self.shared.refresh_counts();
        None
    }
}

/// A push with only sync bookkeeping in it.
fn sequence_only(batch: &Batch) -> bool {
    const BOOKKEEPING: [&str; 5] = [
        "executeFirstBlockForSyncTransaction",
        "executeFirstBlockForSyncTransactionV4",
        "executeFinallyBlockForSyncTransaction",
        "upsertSequenceId",
        "disableSyncForSyncGroup",
    ];
    batch.seen.iter().any(|(n, _)| n == "upsertSequenceId") && batch.seen.iter().all(|(n, _)| BOOKKEEPING.contains(&n.as_str()))
}

pub fn initial_range(group: i64) -> ThreadRange {
    ThreadRange { sync_group: group, parent: -1, min_activity_ms: 9_999_999_999_999, has_more_before: false, min_thread_key: 0 }
}
