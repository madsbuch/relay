//! Messenger, read through the user's Facebook session, the way Messenger works in a web
//! browser. Read-only: Relay logs every message, yours and theirs, and never sends.
//!
//! The user logs in on Facebook's own page (an Android WebView); Relay keeps the session
//! cookies (`messenger.json`) and loads facebook.com/messages with them, which yields the
//! tokens every request needs and the first batch of the inbox. Relay then keeps up with
//! Lightspeed sync requests (`http`, `lightspeed`), and files everything into its own
//! log (`messenger_index`), which the UI reads.
//!
//! Everything this does is written to a connection log (without cookies or message
//! text) that the user can copy from Settings, as this talks to private, changing
//! Facebook interfaces.

pub mod http;
pub mod lightspeed;
pub mod page;

use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager as _};
use tokio::sync::{mpsc, oneshot};

use self::http::{Cookies, FbError, Session};
use self::lightspeed::Batch;
use crate::messenger_index::{self as index, NewMessage, ThreadInfo};
use crate::AppState;

const SESSION_FILE: &str = "messenger.json";
/// How often Relay asks Facebook for what's new while it runs.
const POLL: Duration = Duration::from_secs(90);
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
}

enum Command {
    Login(String, oneshot::Sender<Result<(), String>>),
    Logout(oneshot::Sender<Result<(), String>>),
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
                runtime.block_on(worker(shared, rx));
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
}

/// Loads the messages page with the saved session and catches up. The page's own inbox
/// data comes first; then each database syncs from its cursor (or from scratch).
async fn connect(shared: &Shared, saved: Saved) -> Result<Live, FbError> {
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
    let mut saved = saved;
    saved.name = name.clone();
    saved.cookies = session.cookies.clone();
    shared.set(|s| {
        s.state = "connecting".into();
        s.name = Some(name.clone()).filter(|n| !n.is_empty());
        s.error = None;
    });

    let mut page_synced = false;
    for (i, p) in session.page.ls_payloads.clone().iter().enumerate() {
        if let Some(batch) = shared.take(&format!("page inbox {}", i + 1), &p.payload, &own_id) {
            page_synced |= !batch.cursors.is_empty();
            for c in batch.cursors {
                if !c.next.is_empty() {
                    saved.cursors.insert(c.database, c.next);
                }
            }
        }
    }
    let mut live = Live { session, saved, loaded_at: Instant::now() };
    // The inbox (1), people (2) and encrypted chats' list (95): from scratch when the
    // page brought no sync position, else from where it left off.
    if !page_synced || !live.saved.cursors.contains_key(&1) {
        for db in [1, 2, 95] {
            live.saved.cursors.remove(&db);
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
            for c in batch.cursors.into_iter().filter(|c| c.database == db) {
                if c.resync {
                    shared.log(format!("database {db}: Facebook asks for a full resync"));
                    live.saved.cursors.remove(&db);
                } else if !c.next.is_empty() {
                    live.saved.cursors.insert(db, c.next);
                }
            }
        }
    }
    live.saved.cookies = live.session.cookies.clone();
    Ok(new)
}

async fn worker(shared: Arc<Shared>, mut rx: mpsc::UnboundedReceiver<Command>) {
    let mut live: Option<Live> = None;
    let mut retry_in = Duration::from_secs(30);
    let mut next_try: Option<Instant> = None;

    let saved = shared.load_saved();
    shared.refresh_counts();
    match saved {
        Some(_) => next_try = Some(Instant::now()),
        None => shared.set(|s| s.state = "off".into()),
    }

    loop {
        let wait = match (&live, next_try) {
            (_, Some(at)) => at.saturating_duration_since(Instant::now()),
            (Some(_), None) => POLL,
            (None, None) => Duration::from_secs(3600),
        };
        tokio::select! {
            cmd = rx.recv() => {
                let Some(cmd) = cmd else { return };
                match cmd {
                    Command::Login(header, reply) => {
                        let cookies = Cookies::parse(&header);
                        let missing = cookies.missing();
                        if !missing.is_empty() {
                            let _ = reply.send(Err(format!("The Facebook session is missing cookies: {}", missing.join(", "))));
                            continue;
                        }
                        shared.log(format!("new login for account {}", cookies.user_id()));
                        // A different account's log doesn't mix with this one.
                        if let Some(old) = shared.load_saved() {
                            if old.cookies.user_id() != cookies.user_id() {
                                let _ = shared.db(|c| index::clear(c));
                            }
                        }
                        shared.save(&Saved { cookies, ..Default::default() });
                        shared.set(|s| { s.state = "connecting".into(); s.error = None; });
                        live = None;
                        next_try = Some(Instant::now());
                        retry_in = Duration::from_secs(30);
                        let _ = reply.send(Ok(()));
                    }
                    Command::Logout(reply) => {
                        live = None;
                        next_try = None;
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
            _ = tokio::time::sleep(wait) => {
                next_try = None;
                let stale = live.as_ref().is_some_and(|l| l.loaded_at.elapsed() > RELOAD_AFTER);
                let result = match live.as_mut() {
                    Some(l) if !stale => sync(&shared, l, &[1, 2, 95]).await.map(|n| {
                        shared.save(&l.saved);
                        n
                    }),
                    _ => match shared.load_saved() {
                        Some(saved) => connect(&shared, saved).await.map(|l| {
                            live = Some(l);
                            0
                        }),
                        None => {
                            shared.set(|s| s.state = "off".into());
                            continue;
                        }
                    },
                };
                match result {
                    Ok(_) => {
                        retry_in = Duration::from_secs(30);
                        shared.set(|s| {
                            s.state = "connected".into();
                            s.connected = true;
                            s.error = None;
                        });
                        shared.refresh_counts();
                    }
                    Err(e) => {
                        shared.log(format!("error: {e}"));
                        live = None;
                        if e.is_permanent() {
                            shared.set(|s| {
                                s.state = "error".into();
                                s.connected = false;
                                s.error = Some(e.to_string());
                            });
                        } else {
                            next_try = Some(Instant::now() + retry_in);
                            retry_in = (retry_in * 2).min(Duration::from_secs(30 * 60));
                            shared.set(|s| {
                                s.state = if s.name.is_some() { "offline".into() } else { "connecting".into() };
                                s.connected = false;
                                s.error = Some(e.to_string());
                            });
                        }
                    }
                }
            }
        }
    }
}
