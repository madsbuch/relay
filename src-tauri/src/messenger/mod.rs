//! Messenger, read through the user's Facebook session, the way Messenger works in a web
//! browser. Read-only: Relay logs every message, yours and theirs, and never sends.
//!
//! The user logs in on Facebook's own page (an Android WebView); Relay keeps the session
//! cookies (`messenger.json`) and loads facebook.com/messages with them, which yields the
//! tokens every request needs and the first batch of the inbox (`http`, `page`). Relay
//! then keeps Facebook's realtime socket open (`dgw`, `live`), which pushes every new
//! message as it happens, and walks back through each chat's history. Everything is
//! decoded (`lightspeed`) and filed into Relay's own log (`messenger_index`), which the
//! UI reads.
//!
//! Everything this does is written to a connection log (without cookies or message
//! text) that the user can copy from Settings, as this talks to private, changing
//! Facebook interfaces.

pub mod dgw;
mod e2ee;
pub mod http;
pub mod lightspeed;
mod live;
pub mod page;

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager as _};
use tokio::sync::{mpsc, oneshot};

use self::http::{Cookies, FbError, Session};
use self::lightspeed::{Batch, ThreadRange};
use crate::messenger_index::{self as index, NewMessage, ThreadInfo};
use crate::AppState;

const SESSION_FILE: &str = "messenger.json";
/// Waits before connecting the realtime socket again, while it keeps failing.
const SOCKET_RETRY_FIRST: Duration = Duration::from_secs(2);
const SOCKET_RETRY_MAX: Duration = Duration::from_secs(5 * 60);
/// A connection that lasted this long was fine; Facebook closes long ones routinely.
const LASTED: Duration = Duration::from_secs(120);
/// The page's tokens last about a day; Relay reloads it well before.
const RELOAD_AFTER: Duration = Duration::from_secs(20 * 3600);
const LOG_LINES: usize = 400;

/// What the Settings screen shows about Messenger.
#[derive(Debug, Clone, Default, Serialize)]
pub struct MessengerStatus {
    /// "off", "starting", "logging_in", "connecting", "connected", "offline" or "error".
    pub state: String,
    /// The account's name, once logged in.
    pub name: Option<String>,
    /// Caught up with Facebook right now.
    pub connected: bool,
    /// Encrypted chats: "off", "connecting", "connected" or "error".
    pub encrypted: String,
    pub threads: i64,
    pub messages: i64,
    pub error: Option<String>,
}

/// What Relay keeps between runs: the session and how far it has synced.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Saved {
    cookies: Cookies,
    #[serde(default)]
    name: String,
    /// Lightspeed database → the cursor to sync on from.
    #[serde(default)]
    cursors: BTreeMap<i64, String>,
    /// Lightspeed database → whether its next request sends sync parameters.
    #[serde(default)]
    send_params: BTreeMap<i64, bool>,
    /// The socket's request counter (Facebook expects it to keep counting).
    #[serde(default)]
    request_id: u16,
    /// Chats whose whole history Relay has.
    #[serde(default)]
    history_done: BTreeSet<String>,
    /// Chats whose history pages failed, and how often.
    #[serde(default)]
    history_failures: BTreeMap<String, u8>,
    /// Chat lists (sync groups) Relay has paged through to the end.
    #[serde(default)]
    thread_list_done: BTreeSet<i64>,
}

enum Command {
    Login(String, oneshot::Sender<Result<(), String>>),
    Logout(oneshot::Sender<Result<(), String>>),
    /// Load the page again (for fresh tokens).
    Reload,
}

/// Handle to the Messenger thread, kept in Tauri's state.
pub struct Messenger {
    tx: mpsc::UnboundedSender<Command>,
    status: Arc<Mutex<MessengerStatus>>,
    log: Arc<Mutex<VecDeque<String>>>,
}

impl Messenger {
    pub fn start(app: AppHandle, data_dir: PathBuf) -> Self {
        let (tx, rx) = mpsc::unbounded_channel();
        let status = Arc::new(Mutex::new(MessengerStatus {
            state: "starting".into(),
            encrypted: "off".into(),
            ..Default::default()
        }));
        let log = Arc::new(Mutex::new(VecDeque::new()));
        let shared = Arc::new(Shared { app, status: status.clone(), log: log.clone(), data_dir });
        let worker_tx = tx.clone();
        std::thread::Builder::new()
            .name("messenger".into())
            .spawn(move || {
                let runtime = match tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .thread_name("messenger-rt")
                    .enable_all()
                    .build()
                {
                    Ok(rt) => rt,
                    Err(e) => {
                        shared.set(|s| {
                            s.state = "error".into();
                            s.error = Some(format!("Could not start Messenger: {e}"));
                        });
                        return;
                    }
                };
                runtime.block_on(worker(shared, rx, worker_tx));
            })
            .expect("spawn Messenger thread");
        Messenger { tx, status, log }
    }

    pub fn status(&self) -> MessengerStatus {
        self.status.lock().map(|s| s.clone()).unwrap_or_default()
    }

    /// Logged in: Messenger chats then come from Relay's own log, not notifications.
    pub fn is_on(&self) -> bool {
        self.status
            .lock()
            .map(|s| matches!(s.state.as_str(), "connecting" | "connected" | "offline"))
            .unwrap_or(false)
    }

    /// The connection log, newest last, with the current status on top.
    pub fn log_text(&self) -> String {
        let status = self.status();
        let mut out = format!(
            "Relay Messenger log\nstate: {} · live: {} · encrypted: {} · {} messages in {} chats\nerror: {}\n\n",
            status.state,
            status.connected,
            status.encrypted,
            status.messages,
            status.threads,
            status.error.unwrap_or_default()
        );
        if let Ok(log) = self.log.lock() {
            for line in log.iter() {
                out.push_str(line);
                out.push('\n');
            }
        }
        out
    }

    fn send(&self, cmd: Command) -> Result<(), String> {
        self.tx.send(cmd).map_err(|_| "Messenger has stopped".to_string())
    }

    /// Starts reading Messenger with this Facebook session (a Cookie header).
    pub async fn login(&self, cookies: String) -> Result<(), String> {
        let (reply, rx) = oneshot::channel();
        self.send(Command::Login(cookies, reply))?;
        rx.await.map_err(|_| "Messenger has stopped".to_string())?
    }

    pub async fn logout(&self) -> Result<(), String> {
        let (reply, rx) = oneshot::channel();
        self.send(Command::Logout(reply))?;
        rx.await.map_err(|_| "Messenger has stopped".to_string())?
    }

    pub fn set_logging_in(&self) {
        if let Ok(mut s) = self.status.lock() {
            s.state = "logging_in".into();
            s.error = None;
        }
    }

    /// The login page was closed without logging in.
    pub fn login_abandoned(&self, why: &str) {
        if let Ok(mut s) = self.status.lock() {
            if s.state == "logging_in" {
                s.state = "off".into();
                s.error = Some(why.to_string());
            }
        }
    }
}

struct Shared {
    app: AppHandle,
    status: Arc<Mutex<MessengerStatus>>,
    log: Arc<Mutex<VecDeque<String>>>,
    data_dir: PathBuf,
}

impl Shared {
    fn set(&self, f: impl FnOnce(&mut MessengerStatus)) {
        if let Ok(mut s) = self.status.lock() {
            f(&mut s);
        }
        notify_ui(&self.app);
    }

    fn log(&self, line: impl AsRef<str>) {
        let now = chrono_like_now();
        if let Ok(mut log) = self.log.lock() {
            log.push_back(format!("{now} {}", line.as_ref()));
            while log.len() > LOG_LINES {
                log.pop_front();
            }
        }
    }

    fn db<T>(&self, f: impl FnOnce(&mut diesel::SqliteConnection) -> Result<T, String>) -> Result<T, String> {
        let state = self.app.state::<AppState>();
        let mut conn = state.conn.lock().map_err(|_| "Database lock poisoned".to_string())?;
        f(&mut conn)
    }

    fn session_path(&self) -> PathBuf {
        self.data_dir.join(SESSION_FILE)
    }

    fn load_saved(&self) -> Option<Saved> {
        let text = std::fs::read_to_string(self.session_path()).ok()?;
        serde_json::from_str(&text).ok()
    }

    fn save(&self, saved: &Saved) {
        if let Ok(text) = serde_json::to_string(saved) {
            let tmp = self.data_dir.join(format!("{SESSION_FILE}.tmp"));
            if std::fs::write(&tmp, text).is_ok() {
                let _ = std::fs::rename(&tmp, self.session_path());
            }
        }
    }

    fn refresh_counts(&self) {
        if let Ok((threads, messages)) = self.db(|c| index::counts(c)) {
            self.set(|s| {
                s.threads = threads;
                s.messages = messages;
            });
        }
    }

    /// Files a decoded payload into Relay's log. Returns how many messages were new.
    fn store(&self, batch: &Batch, own_id: &str) -> usize {
        let result = self.db(|conn| {
            for (id, name) in &batch.contacts {
                index::upsert_contact(conn, id, name)?;
            }
            for t in batch.threads.iter().filter(|t| t.is_chat()) {
                let group = t.is_group();
                index::upsert_thread(
                    conn,
                    &ThreadInfo {
                        thread_key: t.key.clone(),
                        title: Some(t.name.clone()).filter(|n| !n.trim().is_empty()),
                        is_group: group,
                        // A 1:1 chat's key is the other person's id.
                        other_user_id: (group == Some(false)).then(|| t.key.clone()),
                        encrypted: t.encrypted(),
                    },
                )?;
            }
            let mut new = 0;
            for m in &batch.messages {
                let body = m.body(&batch.attachments);
                let added = index::insert_message(
                    conn,
                    &NewMessage {
                        thread_key: &m.thread_key,
                        msg_id: &m.msg_id,
                        sender_id: &m.sender_id,
                        outgoing: m.sender_id == own_id,
                        sent_at: m.at,
                        body: &body,
                    },
                )?;
                if added {
                    new += 1;
                }
                if m.unsent {
                    index::delete_message(conn, &m.msg_id)?;
                }
            }
            for (id, text) in &batch.edits {
                index::edit_message(conn, id, text)?;
            }
            for id in &batch.unsent {
                index::delete_message(conn, id)?;
            }
            for t in &batch.threads {
                if let Some(at) = t.read_until {
                    index::mark_read_until(conn, &t.key, at)?;
                }
            }
            for (key, at) in &batch.read {
                index::mark_read_until(conn, key, *at)?;
            }
            Ok(new)
        });
        match result {
            Ok(n) => n,
            Err(e) => {
                self.log(format!("storing failed: {e}"));
                0
            }
        }
    }

    /// Decodes and files a payload; notes what it held. Returns its batch.
    fn take(&self, what: &str, payload: &str, own_id: &str) -> Option<Batch> {
        let calls = match lightspeed::decode_payload(payload) {
            Ok(c) => c,
            Err(e) => {
                self.log(format!("{what}: {e}"));
                return None;
            }
        };
        let batch = lightspeed::interpret(&calls);
        let new = self.store(&batch, own_id);
        let procs: Vec<String> = batch.seen.iter().map(|(n, c)| format!("{n}×{c}")).collect();
        self.log(format!(
            "{what}: {} calls, {} threads, {} people, {} messages ({new} new); {}",
            calls.len(),
            batch.threads.len(),
            batch.contacts.len(),
            batch.messages.len(),
            truncate(&procs.join(" "), 600)
        ));
        Some(batch)
    }
}

fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        return s.to_string();
    }
    format!("{}…", s.chars().take(n).collect::<String>())
}

/// "HH:MM:SS" (UTC) for log lines.
fn chrono_like_now() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let day = secs % 86_400;
    format!("{:02}:{:02}:{:02}", day / 3600, day % 3600 / 60, day % 60)
}

fn notify_ui(app: &AppHandle) {
    for window in app.webview_windows().values() {
        let _ = window.eval("window.dispatchEvent(new Event('relay:messenger-changed'))");
    }
}

/// A connected session and what it knows.
struct Live {
    session: Session,
    saved: Saved,
    loaded_at: Instant,
    own_id: String,
    /// Folders of the inbox (parent thread keys), for chat-list requests.
    ptks: Vec<i64>,
    /// Where each chat list continues.
    keystore: HashMap<i64, ThreadRange>,
    /// The first connection's chat-list request was made.
    fetched_threads: bool,
    task_id: u64,
}

impl Live {
    /// Notes what a payload says about the chat list.
    fn note(&mut self, batch: &Batch) {
        for p in &batch.parent_thread_keys {
            if !self.ptks.contains(p) {
                self.ptks.push(*p);
            }
        }
        for r in batch.thread_ranges.iter().filter(|r| matches!(r.sync_group, 1 | 95)) {
            let entry = self.keystore.entry(r.sync_group).or_insert_with(|| live::initial_range(r.sync_group));
            if r.has_more_before {
                *entry = r.clone();
            } else if r.parent == 0 {
                entry.has_more_before = false;
            }
        }
    }
}

/// Loads the messages page with the saved session and catches up. The page's own inbox
/// data comes first; then each database syncs from its cursor (or from scratch).
async fn connect(shared: &Shared, saved: Saved, e2ee: &e2ee::E2ee) -> Result<Live, FbError> {
    let mut session = Session::new(saved.cookies.clone())?;
    shared.log("loading facebook.com/messages");
    let result = session.load_page().await;
    for note in session.notes.drain(..) {
        shared.log(note);
    }
    result?;
    let own_id = session.page.user_id();
    let name = session.page.name();
    let (cat, cat_expires) = session.page.crypto_auth_token();
    shared.log(format!(
        "logged in; device id {}; encrypted-chat token {} (expires {cat_expires})",
        if session.page.device_id().is_empty() { "missing" } else { "present" },
        if cat.is_empty() { "missing" } else { "present" },
    ));
    let page = &session.page;
    let revision = match page.int("SiteData", "client_revision") {
        0 => page.int("SiteData", "__spin_r"),
        r => r,
    };
    e2ee.configure(e2ee::Config {
        fbid: own_id.clone(),
        cat: cat.clone(),
        app_id: page.text("MessengerWebInitData", "appId"),
        revision: revision.clamp(0, u32::MAX as i64) as u32,
    });
    let mut saved = saved;
    saved.name = name.clone();
    saved.cookies = session.cookies.clone();
    shared.set(|s| {
        s.state = "connecting".into();
        s.name = Some(name.clone()).filter(|n| !n.is_empty());
        s.error = None;
    });

    let mut live = Live {
        session,
        saved,
        loaded_at: Instant::now(),
        own_id: own_id.clone(),
        ptks: vec![],
        keystore: HashMap::new(),
        fetched_threads: false,
        task_id: 0,
    };
    let mut page_synced = false;
    for (i, p) in live.session.page.ls_payloads.clone().iter().enumerate() {
        if let Some(batch) = shared.take(&format!("page inbox {}", i + 1), &p.payload, &own_id) {
            page_synced |= !batch.cursors.is_empty();
            live.note(&batch);
            for c in &batch.cursors {
                if !c.next.is_empty() {
                    live.saved.cursors.insert(c.database, c.next.clone());
                    live.saved.send_params.insert(c.database, c.send_params);
                }
            }
        }
    }
    // The inbox (1), people (2) and encrypted chats' list (95): from scratch when the
    // page brought no sync position, else from where it left off.
    if !page_synced || !live.saved.cursors.contains_key(&1) {
        for db in [1, 2, 95] {
            live.saved.cursors.remove(&db);
            live.saved.send_params.insert(db, true);
        }
    }
    sync(shared, &mut live, &[1, 2, 95]).await?;
    shared.save(&live.saved);
    Ok(live)
}

/// Asks Facebook for what changed in these databases since their cursors.
async fn sync(shared: &Shared, live: &mut Live, databases: &[i64]) -> Result<usize, FbError> {
    let own_id = live.session.page.user_id();
    let mut new = 0;
    for &db in databases {
        let cursor = live.saved.cursors.get(&db).cloned();
        let payload = match live.session.ls_sync(db, cursor.as_deref()).await {
            Ok(p) => p,
            Err(e) if !e.is_permanent() && db != 1 => {
                shared.log(format!("sync of database {db} failed: {e}"));
                continue;
            }
            Err(e) => return Err(e),
        };
        let label = if cursor.is_some() { format!("sync {db}") } else { format!("first sync {db}") };
        if let Some(batch) = shared.take(&label, &payload.payload, &own_id) {
            new += batch.messages.len();
            live.note(&batch);
            for c in batch.cursors.into_iter().filter(|c| c.database == db) {
                if c.resync {
                    shared.log(format!("database {db}: Facebook asks for a full resync"));
                    live.saved.cursors.remove(&db);
                    live.saved.send_params.insert(db, true);
                } else if !c.next.is_empty() {
                    live.saved.cursors.insert(db, c.next);
                    live.saved.send_params.insert(db, c.send_params);
                }
            }
        }
    }
    live.saved.cookies = live.session.cookies.clone();
    Ok(new)
}

/// What the worker loop keeps.
struct State {
    e2ee: e2ee::E2ee,
    live: Option<Live>,
    next_try: Option<Instant>,
    /// Wait before loading the page again after a failure.
    retry_in: Duration,
    /// Wait before connecting the socket again after a failure.
    socket_retry: Duration,
}

impl State {
    /// Handles the user's login or logout.
    fn command(&mut self, shared: &Shared, cmd: Command) {
        match cmd {
            Command::Login(header, reply) => {
                let cookies = Cookies::parse(&header);
                let missing = cookies.missing();
                if !missing.is_empty() {
                    let _ = reply.send(Err(format!("The Facebook session is missing cookies: {}", missing.join(", "))));
                    return;
                }
                shared.log(format!("new login for account {}", cookies.user_id()));
                // A different account's log doesn't mix with this one.
                if let Some(old) = shared.load_saved() {
                    if old.cookies.get("xs") == cookies.get("xs") {
                        shared.log("the login gave back the same session as before (Facebook wasn't logged into again)");
                    }
                    if old.cookies.user_id() != cookies.user_id() {
                        let _ = shared.db(|c| index::clear(c));
                        self.e2ee.forget();
                    }
                }
                shared.save(&Saved { cookies, ..Default::default() });
                shared.set(|s| {
                    s.state = "connecting".into();
                    s.error = None;
                });
                self.live = None;
                self.next_try = Some(Instant::now());
                self.retry_in = Duration::from_secs(30);
                self.socket_retry = SOCKET_RETRY_FIRST;
                let _ = reply.send(Ok(()));
            }
            Command::Reload => {
                if self.live.take().is_some() {
                    shared.log("reloading the page for fresh tokens");
                    self.next_try = Some(Instant::now());
                }
            }
            Command::Logout(reply) => {
                self.e2ee.logout();
                self.live = None;
                self.next_try = None;
                let _ = std::fs::remove_file(shared.session_path());
                let cleared = shared.db(|c| index::clear(c));
                shared.log("logged out; log cleared");
                shared.set(|s| {
                    *s = MessengerStatus { state: "off".into(), encrypted: "off".into(), ..Default::default() };
                });
                let _ = reply.send(cleared);
            }
        }
    }

    /// Loading the page or the first sync failed.
    fn failed(&mut self, shared: &Shared, e: FbError) {
        shared.log(format!("error: {e}"));
        self.live = None;
        if e.is_permanent() {
            shared.set(|s| {
                s.state = "error".into();
                s.connected = false;
                s.error = Some(e.to_string());
            });
        } else {
            self.next_try = Some(Instant::now() + self.retry_in);
            self.retry_in = (self.retry_in * 2).min(Duration::from_secs(30 * 60));
            shared.set(|s| {
                s.state = if s.name.is_some() { "offline".into() } else { "connecting".into() };
                s.connected = false;
                s.error = Some(e.to_string());
            });
        }
    }
}

async fn worker(shared: Arc<Shared>, mut rx: mpsc::UnboundedReceiver<Command>, tx: mpsc::UnboundedSender<Command>) {
    let e2ee = e2ee::E2ee::start(shared.clone(), tx);
    let mut st = State { e2ee, live: None, next_try: None, retry_in: Duration::from_secs(30), socket_retry: SOCKET_RETRY_FIRST };

    shared.refresh_counts();
    match shared.load_saved() {
        Some(_) => st.next_try = Some(Instant::now()),
        None => shared.set(|s| s.state = "off".into()),
    }

    loop {
        let wait = match st.next_try {
            Some(at) => at.saturating_duration_since(Instant::now()),
            None => Duration::from_secs(3600),
        };
        tokio::select! {
            cmd = rx.recv() => {
                let Some(cmd) = cmd else { return };
                st.command(&shared, cmd);
            }
            _ = tokio::time::sleep(wait) => {
                if st.next_try.is_none() {
                    continue;
                }
                st.next_try = None;
                // Load the page (and catch up over HTTP) when there's no session yet.
                if st.live.is_none() {
                    let Some(saved) = shared.load_saved() else {
                        shared.set(|s| s.state = "off".into());
                        continue;
                    };
                    match connect(&shared, saved, &st.e2ee).await {
                        Ok(l) => {
                            st.retry_in = Duration::from_secs(30);
                            shared.refresh_counts();
                            st.live = Some(l);
                        }
                        Err(e) => {
                            st.failed(&shared, e);
                            continue;
                        }
                    }
                }
                let Some(l) = st.live.as_mut() else { continue };
                // Then stay connected to the realtime socket.
                let started = Instant::now();
                match live::run(&shared, l, &mut rx).await {
                    live::End::Command(cmd) => st.command(&shared, cmd),
                    live::End::Reload(why) => {
                        shared.log(format!("reloading the page: {why}"));
                        shared.save(&l.saved);
                        st.live = None;
                        st.next_try = Some(Instant::now() + st.socket_retry);
                        st.socket_retry = (st.socket_retry * 2).min(SOCKET_RETRY_MAX);
                    }
                    live::End::Lost(e) => {
                        shared.log(format!("realtime connection lost: {e}"));
                        shared.save(&l.saved);
                        if started.elapsed() > LASTED {
                            st.socket_retry = SOCKET_RETRY_FIRST;
                        }
                        shared.set(|s| {
                            s.state = "offline".into();
                            s.connected = false;
                            s.error = Some(e.to_string());
                        });
                        // While the socket keeps failing, catch up over HTTP in between.
                        if st.socket_retry >= Duration::from_secs(30) {
                            match sync(&shared, l, &[1, 2, 95]).await {
                                Ok(_) => {
                                    shared.save(&l.saved);
                                    shared.refresh_counts();
                                }
                                Err(e) => {
                                    st.failed(&shared, e);
                                    continue;
                                }
                            }
                        }
                        st.next_try = Some(Instant::now() + st.socket_retry);
                        st.socket_retry = (st.socket_retry * 2).min(SOCKET_RETRY_MAX);
                    }
                }
            }
        }
    }
}
