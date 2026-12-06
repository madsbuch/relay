//! Signal, as a linked device of the user's phone (like Signal Desktop), through the
//! unofficial presage client library.
//!
//! presage's store is not `Send`, so the client lives on its own thread with a
//! single-threaded runtime. Tauri commands talk to it over a channel. It keeps a
//! connection open while the app runs, reconnecting with backoff, and copies each
//! message into Relay's index (`signal_index`), which the UI reads.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use futures::channel::oneshot as fut_oneshot;
use futures::{future, pin_mut, StreamExt};
use presage::libsignal_service::configuration::SignalServers;
use presage::libsignal_service::content::{Content, ContentBody, DataMessage, GroupContextV2};
use presage::libsignal_service::prelude::Uuid;
use presage::libsignal_service::protocol::{Aci, ServiceId};
use presage::manager::Registered;
use presage::model::identity::OnNewIdentity;
use presage::model::messages::Received;
use presage::proto::sync_message::Content as SyncContent;
use presage::proto::{AttachmentPointer, EditMessage};
use presage::store::{ContentExt, ContentsStore, StateStore, Store, Thread};
use presage::Manager;
use presage_store_sqlite::SqliteStore;
use serde::Serialize;
use tauri::{AppHandle, Manager as _};
use tokio::sync::{mpsc, oneshot, Notify};
use tokio::task::{spawn_local, JoinHandle};

use crate::signal_index::{self as index, NewMessage};
use crate::AppState;

const DEVICE_NAME: &str = "Relay";
pub const STORE_FILE: &str = "signal.sqlite";
const MAX_BACKOFF: Duration = Duration::from_secs(300);

/// What the Settings screen shows about Signal.
#[derive(Debug, Clone, Default, Serialize)]
pub struct SignalStatus {
    /// "off", "starting", "linking", "linked" or "error".
    pub state: String,
    /// While linking: the link to show as a QR code, and that code as an SVG data URL.
    pub link_url: Option<String>,
    pub link_qr: Option<String>,
    /// Your Signal number, once linked.
    pub phone: Option<String>,
    /// Connected to Signal right now.
    pub connected: bool,
    /// Caught up with the messages Signal queued while Relay was away.
    pub synced: bool,
    pub error: Option<String>,
}

enum Command {
    Link,
    CancelLink,
    Unlink(oneshot::Sender<Result<(), String>>),
    Send {
        thread_key: String,
        body: String,
        reply: oneshot::Sender<Result<(), String>>,
    },
    /// The app came to the foreground: reconnect now if the connection dropped.
    Resume,
    /// Ask Signal which of these people's numbers (everyone's, if None) are on Signal.
    Discover {
        lookup_keys: Option<Vec<String>>,
        reply: oneshot::Sender<Result<usize, String>>,
    },
}

/// Handle to the Signal thread, kept in Tauri's state.
pub struct Signal {
    tx: mpsc::UnboundedSender<Command>,
    status: Arc<Mutex<SignalStatus>>,
}

impl Signal {
    pub fn start(app: AppHandle, data_dir: PathBuf) -> Self {
        let (tx, rx) = mpsc::unbounded_channel();
        let status = Arc::new(Mutex::new(SignalStatus {
            state: "starting".into(),
            ..Default::default()
        }));
        let thread_status = status.clone();
        std::thread::Builder::new()
            .name("signal".into())
            .spawn(move || {
                let runtime = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
                    Ok(rt) => rt,
                    Err(e) => {
                        set_status(&app, &thread_status, |s| {
                            s.state = "error".into();
                            s.error = Some(format!("Could not start Signal: {e}"));
                        });
                        return;
                    }
                };
                let local = tokio::task::LocalSet::new();
                local.block_on(&runtime, worker(app, data_dir, rx, thread_status));
            })
            .expect("spawn Signal thread");
        Signal { tx, status }
    }

    pub fn status(&self) -> SignalStatus {
        self.status.lock().map(|s| s.clone()).unwrap_or_default()
    }

    fn send(&self, cmd: Command) -> Result<(), String> {
        self.tx.send(cmd).map_err(|_| "Signal has stopped".to_string())
    }

    pub fn link(&self) -> Result<(), String> {
        self.send(Command::Link)
    }

    pub fn cancel_link(&self) -> Result<(), String> {
        self.send(Command::CancelLink)
    }

    pub fn resume(&self) -> Result<(), String> {
        self.send(Command::Resume)
    }

    pub async fn unlink(&self) -> Result<(), String> {
        let (reply, rx) = oneshot::channel();
        self.send(Command::Unlink(reply))?;
        rx.await.map_err(|_| "Signal has stopped".to_string())?
    }

    pub async fn send_message(&self, thread_key: String, body: String) -> Result<(), String> {
        let (reply, rx) = oneshot::channel();
        self.send(Command::Send { thread_key, body, reply })?;
        rx.await.map_err(|_| "Signal has stopped".to_string())?
    }

    /// Finds which of these people are on Signal; returns how many accounts were found.
    pub async fn discover(&self, lookup_keys: Option<Vec<String>>) -> Result<usize, String> {
        let (reply, rx) = oneshot::channel();
        self.send(Command::Discover { lookup_keys, reply })?;
        rx.await.map_err(|_| "Signal has stopped".to_string())?
    }
}

/// Tell the web view that Signal's state or messages changed.
fn notify_ui(app: &AppHandle) {
    for window in app.webview_windows().values() {
        let _ = window.eval("window.dispatchEvent(new Event('relay:signal-changed'))");
    }
}

fn set_status(app: &AppHandle, status: &Arc<Mutex<SignalStatus>>, f: impl FnOnce(&mut SignalStatus)) {
    if let Ok(mut s) = status.lock() {
        f(&mut s);
    }
    notify_ui(app);
}

/// Link codes shown in a row before giving up. Signal's server closes an unscanned code
/// after about 90 seconds (measured: `signal_link_code_lifetime`), so ten is about 15
/// minutes of codes, as long as the keep-awake service runs.
const MAX_LINK_CODES: u32 = 10;

/// Numbers per contact discovery request.
const DISCOVERY_CHUNK: usize = 500;

/// The link code's connection closed with no scan: the code expired (or the network
/// dropped). Anything else (a refused link, a network error at the start) is a real error.
fn code_expired<E: std::error::Error>(e: &presage::Error<E>) -> bool {
    use presage::libsignal_service::provisioning::ProvisioningError as P;
    matches!(
        e,
        presage::Error::NoProvisioningMessageReceived
            | presage::Error::ProvisioningError(P::MissingMessage | P::WsClosing | P::WsError { .. })
    )
}

/// Keeps the app awake on Android while linking: the code is scanned in Signal, with Relay
/// in the background, where Android would otherwise freeze it and drop the connection.
fn keep_awake(app: &AppHandle, active: bool) {
    use tauri_plugin_relay_phone::RelayPhoneExt;
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let _ = app.relay_phone().set_signal_linking(active).await;
    });
}

fn with_db<T>(app: &AppHandle, f: impl FnOnce(&mut diesel::SqliteConnection) -> Result<T, String>) -> Result<T, String> {
    let state = app.state::<AppState>();
    let mut conn = state.conn.lock().map_err(|_| "Database lock poisoned".to_string())?;
    f(&mut conn)
}

fn now_ms() -> u64 {
    crate::db::now_ms() as u64
}

type Client = Manager<SqliteStore, Registered>;

struct Worker {
    app: AppHandle,
    status: Arc<Mutex<SignalStatus>>,
    store: SqliteStore,
    client: RefCell<Option<Client>>,
    receiving: RefCell<Option<JoinHandle<()>>>,
    linking: RefCell<Option<JoinHandle<()>>>,
    /// Everyone's numbers were looked up this session (after the first sync).
    discovered_all: std::cell::Cell<bool>,
    /// Wakes the receive loop out of its backoff.
    wake: Notify,
}

async fn worker(
    app: AppHandle,
    data_dir: PathBuf,
    mut rx: mpsc::UnboundedReceiver<Command>,
    status: Arc<Mutex<SignalStatus>>,
) {
    let path = data_dir.join(STORE_FILE);
    let url = format!("sqlite://{}", path.display());
    let store = match SqliteStore::open(&url, OnNewIdentity::Trust).await {
        Ok(store) => store,
        Err(e) => {
            set_status(&app, &status, |s| {
                s.state = "error".into();
                s.error = Some(format!("Could not open the Signal store: {e}"));
            });
            return;
        }
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }

    let w = Rc::new(Worker {
        app: app.clone(),
        status: status.clone(),
        store: store.clone(),
        client: RefCell::new(None),
        receiving: RefCell::new(None),
        linking: RefCell::new(None),
        discovered_all: std::cell::Cell::new(false),
        wake: Notify::new(),
    });

    if store.is_registered().await {
        match Manager::load_registered(store.clone()).await {
            Ok(client) => w.start(client),
            Err(e) => set_status(&app, &status, |s| {
                s.state = "error".into();
                s.error = Some(format!("Could not load the Signal link: {e}"));
            }),
        }
    } else {
        set_status(&app, &status, |s| s.state = "off".into());
    }

    while let Some(cmd) = rx.recv().await {
        match cmd {
            Command::Link => w.clone().link(),
            Command::CancelLink => {
                if let Some(task) = w.linking.borrow_mut().take() {
                    task.abort();
                    keep_awake(&app, false);
                }
                if w.client.borrow().is_none() {
                    set_status(&app, &status, |s| *s = SignalStatus { state: "off".into(), ..Default::default() });
                }
            }
            Command::Unlink(reply) => {
                let result = w.unlink().await;
                let _ = reply.send(result);
            }
            Command::Send { thread_key, body, reply } => {
                let w = w.clone();
                spawn_local(async move {
                    let _ = reply.send(w.send(&thread_key, &body).await);
                });
            }
            Command::Discover { lookup_keys, reply } => {
                let w = w.clone();
                spawn_local(async move {
                    let _ = reply.send(w.discover(lookup_keys).await);
                });
            }
            Command::Resume => {
                let connected = status.lock().map(|s| s.connected).unwrap_or(false);
                if !connected {
                    w.wake.notify_one();
                }
            }
        }
    }
}

impl Worker {
    /// Linked: show it and start receiving.
    fn start(self: &Rc<Self>, client: Client) {
        let phone = client.registration_data().phone_number.to_string();
        *self.client.borrow_mut() = Some(client.clone());
        set_status(&self.app, &self.status, |s| {
            *s = SignalStatus {
                state: "linked".into(),
                phone: Some(phone),
                ..Default::default()
            }
        });
        if let Some(task) = self.receiving.borrow_mut().take() {
            task.abort();
        }
        let w = self.clone();
        *self.receiving.borrow_mut() = Some(spawn_local(async move { w.receive_loop(client).await }));
    }

    fn link(self: Rc<Self>) {
        if self.client.borrow().is_some() || self.linking.borrow().is_some() {
            return;
        }
        set_status(&self.app, &self.status, |s| {
            *s = SignalStatus { state: "linking".into(), ..Default::default() }
        });
        keep_awake(&self.app, true);
        let w = self.clone();
        let task = spawn_local(async move {
            let mut attempt = 0;
            let result = loop {
                attempt += 1;
                let result = w.link_once().await;
                match &result {
                    // The code's connection closed before the phone scanned it (it expired,
                    // or the network dropped): show a fresh code, as Signal Desktop does.
                    Err(e) if code_expired(e) && attempt < MAX_LINK_CODES => {
                        set_status(&w.app, &w.status, |s| {
                            s.link_url = None;
                            s.link_qr = None;
                        });
                        tokio::time::sleep(Duration::from_secs(1)).await;
                    }
                    _ => break result,
                }
            };
            w.linking.borrow_mut().take();
            keep_awake(&w.app, false);
            match result {
                Ok(client) => {
                    // Linking already synced contacts and groups from Signal's storage.
                    w.copy_contacts(&client).await;
                    w.start(client);
                }
                Err(e) => set_status(&w.app, &w.status, |s| {
                    *s = SignalStatus {
                        state: "error".into(),
                        error: Some(if code_expired(&e) {
                            "No code was scanned in time. Try again: each code works for about 90 seconds, and a new one appears on its own.".into()
                        } else {
                            format!("Linking failed: {e}")
                        }),
                        ..Default::default()
                    }
                }),
            }
        });
        *self.linking.borrow_mut() = Some(task);
    }

    /// One link code: shows it, and waits for the phone to scan it.
    async fn link_once(self: &Rc<Self>) -> Result<Client, presage::Error<<SqliteStore as Store>::Error>> {
        let (url_tx, url_rx) = fut_oneshot::channel::<url::Url>();
        let show_url = async {
            if let Ok(url) = url_rx.await {
                let url = url.to_string();
                let qr = qr_data_url(&url);
                set_status(&self.app, &self.status, |s| {
                    s.link_url = Some(url);
                    s.link_qr = qr;
                });
            }
        };
        let (result, ()) = future::join(
            Manager::link_secondary_device(
                self.store.clone(),
                SignalServers::Production,
                DEVICE_NAME.into(),
                url_tx,
            ),
            show_url,
        )
        .await;
        result
    }

    async fn unlink(&self) -> Result<(), String> {
        if let Some(task) = self.receiving.borrow_mut().take() {
            task.abort();
        }
        let client = self.client.borrow_mut().take();
        let mut remote_error = None;
        if let Some(client) = client {
            // Remove this device from the account; if Signal can't be reached, the phone
            // still lists it until removed there.
            if let Err(e) = client.unlink_self().await {
                remote_error = Some(e.to_string());
            }
        }
        let mut store = self.store.clone();
        store.clear().await.map_err(|e| format!("Could not clear the Signal store: {e}"))?;
        with_db(&self.app, index::clear)?;
        set_status(&self.app, &self.status, |s| {
            *s = SignalStatus {
                state: "off".into(),
                error: remote_error.map(|e| {
                    format!("Relay forgot the link, but couldn't remove it from Signal ({e}). Remove \"{DEVICE_NAME}\" under Linked devices in Signal.")
                }),
                ..Default::default()
            }
        });
        Ok(())
    }

    /// Keep a connection open, reconnecting with backoff, and index what arrives.
    async fn receive_loop(self: Rc<Self>, client: Client) {
        let mut backoff = Duration::from_secs(2);
        loop {
            let mut receiver = client.clone();
            match receiver.receive_messages().await {
                Ok(stream) => {
                    set_status(&self.app, &self.status, |s| {
                        s.connected = true;
                        s.error = None;
                    });
                    backoff = Duration::from_secs(2);
                    pin_mut!(stream);
                    while let Some(item) = stream.next().await {
                        match item {
                            Received::QueueEmpty => {
                                self.copy_contacts(&client).await;
                                set_status(&self.app, &self.status, |s| s.synced = true);
                                if !self.discovered_all.replace(true) {
                                    // Which of your contacts are on Signal, so you can write
                                    // to them before either of you has.
                                    let w = self.clone();
                                    spawn_local(async move {
                                        let _ = w.discover(None).await;
                                    });
                                }
                            }
                            Received::Content(content) => self.index(&client, &content).await,
                            Received::DecryptionError(_) => {}
                        }
                    }
                    set_status(&self.app, &self.status, |s| {
                        s.connected = false;
                        s.synced = false;
                    });
                }
                Err(e) => set_status(&self.app, &self.status, |s| {
                    s.connected = false;
                    s.error = Some(format!("Can't reach Signal: {e}"));
                }),
            }
            tokio::select! {
                _ = tokio::time::sleep(backoff) => {}
                _ = self.wake.notified() => {}
            }
            backoff = (backoff * 2).min(MAX_BACKOFF);
        }
    }

    /// Asks Signal's contact discovery which of these people's numbers (everyone's, if
    /// None) have an account, and records the answers. Numbers are asked about once, and
    /// "not on Signal" again after a week. Returns how many accounts were found.
    async fn discover(self: &Rc<Self>, lookup_keys: Option<Vec<String>>) -> Result<usize, String> {
        use presage::libsignal_service::prelude::phonenumber;
        let Some(mut client) = self.client.borrow().clone() else {
            return Ok(0);
        };
        let now = crate::db::now_ms();
        let phones = with_db(&self.app, |c| index::undiscovered_phones(c, lookup_keys.as_deref(), now))?;
        if phones.is_empty() {
            return Ok(0);
        }
        // Numbers saved without a country code are taken to be in your own country.
        let region = client.registration_data().phone_number.country().id();
        let e164 = |n: &phonenumber::PhoneNumber| n.format().mode(phonenumber::Mode::E164).to_string();
        let mut asked: Vec<(String, String, phonenumber::PhoneNumber)> = Vec::new();
        for raw in phones {
            let digits: String = raw.chars().filter(|c| c.is_ascii_digit() || *c == '+').collect();
            let digits = match digits.strip_prefix("00") {
                Some(rest) => format!("+{rest}"),
                None => digits,
            };
            if let Ok(number) = phonenumber::parse(region, &digits) {
                if phonenumber::is_valid(&number) {
                    asked.push((raw, e164(&number), number));
                }
            }
        }
        let mut found = 0;
        for chunk in asked.chunks(DISCOVERY_CHUNK) {
            let results = client
                .discover_contacts_by_phone_number(chunk.iter().map(|(_, _, n)| n.clone()))
                .await
                .map_err(|e| format!("Signal contact discovery: {e}"))?;
            let by_number: std::collections::HashMap<String, String> = results
                .into_iter()
                .filter_map(|(number, service_id)| match service_id {
                    Some(ServiceId::Aci(aci)) => Some((e164(&number), aci.service_id_string())),
                    _ => None,
                })
                .collect();
            let answers: Vec<(String, Option<String>)> = chunk
                .iter()
                .map(|(raw, number, _)| (raw.clone(), by_number.get(number).cloned()))
                .collect();
            found += answers.iter().filter(|(_, uuid)| uuid.is_some()).count();
            with_db(&self.app, |c| index::record_discovery(c, &answers, now))?;
        }
        if found > 0 {
            notify_ui(&self.app);
        }
        Ok(found)
    }

    /// Copy Signal's contacts and group names into Relay's index.
    async fn copy_contacts(&self, client: &Client) {
        let store = client.store();
        let mut contacts = Vec::new();
        if let Ok(iter) = store.contacts().await {
            for contact in iter.flatten() {
                contacts.push(index::ContactEntry {
                    uuid: contact.uuid.to_string(),
                    name: contact.name.clone(),
                    phone: contact.phone_number.as_ref().map(|p| p.to_string()),
                });
            }
        }
        let mut groups = Vec::new();
        if let Ok(iter) = store.groups().await {
            for (key, group) in iter.flatten() {
                groups.push((index::group_key(&key), group.title));
            }
        }
        let _ = with_db(&self.app, |conn| {
            if !contacts.is_empty() {
                index::replace_contacts(conn, &contacts)?;
            }
            for (key, title) in &groups {
                index::upsert_group(conn, key, title)?;
            }
            Ok(())
        });
        notify_ui(&self.app);
    }

    async fn index(&self, client: &Client, content: &Content) {
        let me = client.registration_data().service_ids.aci.to_string();
        let changes = extract(content, &me);
        if changes.is_empty() {
            return;
        }
        // Name groups we haven't seen yet.
        for change in &changes {
            if let Change::Message { thread_key, .. } = change {
                if let Some(hex) = thread_key.strip_prefix("g:") {
                    let known = with_db(&self.app, |c| index::has_group(c, thread_key)).unwrap_or(true);
                    if !known {
                        if let Some(key) = hex_to_key(hex) {
                            if let Ok(Some(group)) = client.store().group(key).await {
                                let _ = with_db(&self.app, |c| index::upsert_group(c, thread_key, &group.title));
                            }
                        }
                    }
                }
            }
        }
        let result = with_db(&self.app, |conn| {
            for change in &changes {
                apply(conn, change)?;
            }
            Ok(())
        });
        if result.is_ok() {
            notify_ui(&self.app);
        }
    }

    async fn send(&self, thread_key: &str, body: &str) -> Result<(), String> {
        let Some(mut client) = self.client.borrow().clone() else {
            return Err("Signal isn't linked".into());
        };
        let me = client.registration_data().service_ids.aci.to_string();
        // Link previews are fetched with reqwest's platform certificate verifier, which
        // panics on Android unless initialised through JNI. Relay doesn't show them, so
        // keep them off (a settings sync from the phone can turn them back on).
        let _ = client.set_link_previews(false).await;
        let timestamp = now_ms();
        let at = timestamp as i64;
        with_db(&self.app, |conn| {
            index::insert_message(
                conn,
                &NewMessage {
                    thread_key,
                    sender_uuid: &me,
                    outgoing: true,
                    status: "sending",
                    sent_at: at,
                    body,
                },
            )
        })?;
        notify_ui(&self.app);

        let result = if let Some(uuid) = thread_key.strip_prefix("c:") {
            match Uuid::parse_str(uuid) {
                Ok(uuid) => {
                    let message = DataMessage {
                        body: Some(body.to_string()),
                        timestamp: Some(timestamp),
                        ..Default::default()
                    };
                    client
                        .send_message(ServiceId::Aci(Aci::from(uuid)), message, timestamp)
                        .await
                        .map(|_| ())
                        .map_err(|e| e.to_string())
                }
                Err(e) => Err(e.to_string()),
            }
        } else if let Some(key) = thread_key.strip_prefix("g:").and_then(hex_to_key) {
            let message = DataMessage {
                body: Some(body.to_string()),
                timestamp: Some(timestamp),
                group_v2: Some(GroupContextV2 {
                    master_key: Some(key.to_vec()),
                    revision: Some(0),
                    ..Default::default()
                }),
                ..Default::default()
            };
            client
                .send_message_to_group(&key, message, timestamp)
                .await
                .map(|_| ())
                .map_err(|e| e.to_string())
        } else {
            Err("Unknown Signal chat".into())
        };

        let status = if result.is_ok() { "sent" } else { "failed" };
        let _ = with_db(&self.app, |conn| {
            index::set_status(conn, thread_key, &me, at, status)?;
            if result.is_ok() {
                if let Some(uuid) = thread_key.strip_prefix("c:") {
                    index::record_touch(conn, uuid, at)?;
                }
            }
            Ok(())
        });
        notify_ui(&self.app);
        result.map_err(|e| format!("Signal couldn't send it: {e}"))
    }
}

/// A change to Relay's index that one Signal message makes.
#[derive(Debug, PartialEq)]
enum Change {
    Message {
        thread_key: String,
        sender: String,
        outgoing: bool,
        at: i64,
        body: String,
    },
    Edit {
        thread_key: String,
        sender: String,
        at: i64,
        body: String,
    },
    Delete {
        thread_key: String,
        sender: String,
        at: i64,
    },
    Read {
        sender: String,
        at: i64,
    },
}

fn apply(conn: &mut diesel::SqliteConnection, change: &Change) -> Result<(), String> {
    match change {
        Change::Message { thread_key, sender, outgoing, at, body } => {
            let new = index::insert_message(
                conn,
                &NewMessage {
                    thread_key,
                    sender_uuid: sender,
                    outgoing: *outgoing,
                    status: if *outgoing { "sent" } else { "received" },
                    sent_at: *at,
                    body,
                },
            )?;
            if new {
                if let Some(uuid) = thread_key.strip_prefix("c:") {
                    index::record_touch(conn, uuid, *at)?;
                }
            }
        }
        Change::Edit { thread_key, sender, at, body } => {
            index::edit_message(conn, thread_key, sender, *at, body)?;
        }
        Change::Delete { thread_key, sender, at } => {
            index::delete_message(conn, thread_key, sender, *at)?;
        }
        Change::Read { sender, at } => {
            index::mark_read_by_sender(conn, sender, *at)?;
        }
    }
    Ok(())
}

fn thread_key(content: &Content) -> Option<String> {
    match Thread::try_from(content).ok()? {
        Thread::Contact(id) => Some(index::contact_key(&id.raw_uuid().to_string())),
        Thread::Group(key) => Some(index::group_key(&key)),
    }
}

/// The text Relay shows for a message, or None for messages with nothing to show
/// (reactions, profile and group updates, timers).
fn message_text(dm: &DataMessage) -> Option<String> {
    if dm.reaction.is_some() || dm.delete.is_some() {
        return None;
    }
    let text = dm.body.clone().unwrap_or_default();
    let extra = attachments_label(&dm.attachments)
        .or_else(|| dm.sticker.as_ref().map(|_| "Sticker".to_string()));
    match (text.trim().is_empty(), extra) {
        (false, Some(extra)) => Some(format!("[{extra}] {text}")),
        (false, None) => Some(text),
        (true, Some(extra)) => Some(format!("[{extra}]")),
        (true, None) => None,
    }
}

fn attachments_label(attachments: &[AttachmentPointer]) -> Option<String> {
    let first = attachments.first()?;
    let kind = match first.content_type.as_deref().unwrap_or("") {
        t if t.starts_with("image/") => "Photo",
        t if t.starts_with("video/") => "Video",
        t if t.starts_with("audio/") => "Voice message",
        _ => "File",
    };
    Some(if attachments.len() > 1 {
        format!("{kind} +{}", attachments.len() - 1)
    } else {
        kind.to_string()
    })
}

fn data_message_changes(thread_key: &str, sender: &str, outgoing: bool, at: i64, dm: &DataMessage) -> Vec<Change> {
    if let Some(target) = dm.delete.as_ref().and_then(|d| d.target_sent_timestamp) {
        return vec![Change::Delete {
            thread_key: thread_key.into(),
            sender: sender.into(),
            at: target as i64,
        }];
    }
    match message_text(dm) {
        Some(body) => vec![Change::Message {
            thread_key: thread_key.into(),
            sender: sender.into(),
            outgoing,
            at,
            body,
        }],
        None => vec![],
    }
}

fn edit_changes(thread_key: &str, sender: &str, edit: &EditMessage) -> Vec<Change> {
    match (edit.target_sent_timestamp, edit.data_message.as_ref().and_then(message_text)) {
        (Some(target), Some(body)) => vec![Change::Edit {
            thread_key: thread_key.into(),
            sender: sender.into(),
            at: target as i64,
            body,
        }],
        _ => vec![],
    }
}

/// What a decrypted Signal message changes in Relay's index. `me` is our ACI.
fn extract(content: &Content, me: &str) -> Vec<Change> {
    let sender = content.metadata.sender.raw_uuid().to_string();
    match &content.body {
        ContentBody::DataMessage(dm) => {
            let Some(key) = thread_key(content) else { return vec![] };
            let at = dm.timestamp.unwrap_or_else(|| content.timestamp()) as i64;
            data_message_changes(&key, &sender, sender == me, at, dm)
        }
        ContentBody::EditMessage(edit) => {
            let Some(key) = thread_key(content) else { return vec![] };
            edit_changes(&key, &sender, edit)
        }
        ContentBody::SynchronizeMessage(sync) => {
            let mut changes = Vec::new();
            if let Some(SyncContent::Sent(sent)) = &sync.content {
                if let Some(key) = thread_key(content) {
                    if let Some(dm) = &sent.message {
                        let at = sent.timestamp.or(dm.timestamp).unwrap_or_else(|| content.timestamp()) as i64;
                        changes.extend(data_message_changes(&key, me, true, at, dm));
                    }
                    if let Some(edit) = &sent.edit_message {
                        changes.extend(edit_changes(&key, me, edit));
                    }
                }
            }
            for read in &sync.read {
                let sender = read
                    .sender_aci_binary
                    .as_deref()
                    .and_then(|b| Uuid::from_slice(b).ok())
                    .map(|u| u.to_string())
                    .or_else(|| read.sender_aci.clone());
                if let (Some(sender), Some(at)) = (sender, read.timestamp) {
                    changes.push(Change::Read { sender, at: at as i64 });
                }
            }
            changes
        }
        _ => vec![],
    }
}

fn hex_to_key(hex: &str) -> Option<[u8; 32]> {
    if hex.len() != 64 {
        return None;
    }
    let mut key = [0u8; 32];
    for (i, byte) in key.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(key)
}

/// The link as a QR code, as an SVG data URL for an <img>.
fn qr_data_url(url: &str) -> Option<String> {
    let code = qrcode::QrCode::new(url.as_bytes()).ok()?;
    let svg = code
        .render::<qrcode::render::svg::Color>()
        .min_dimensions(320, 320)
        .quiet_zone(true)
        .dark_color(qrcode::render::svg::Color("#000000"))
        .light_color(qrcode::render::svg::Color("#ffffff"))
        .build();
    Some(format!(
        "data:image/svg+xml;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(svg)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn group_keys_round_trip() {
        let key = [7u8; 32];
        let thread = index::group_key(&key);
        assert_eq!(hex_to_key(thread.strip_prefix("g:").unwrap()), Some(key));
    }

    #[test]
    fn message_text_labels_attachments() {
        let photo = AttachmentPointer {
            content_type: Some("image/jpeg".into()),
            ..Default::default()
        };
        let dm = DataMessage {
            body: Some("Look".into()),
            attachments: vec![photo.clone(), photo],
            ..Default::default()
        };
        assert_eq!(message_text(&dm).as_deref(), Some("[Photo +1] Look"));
        assert_eq!(message_text(&DataMessage::default()), None);
    }

    #[test]
    fn qr_is_an_svg_data_url() {
        assert!(qr_data_url("sgnl://linkdevice?uuid=x&pub_key=y")
            .unwrap()
            .starts_with("data:image/svg+xml;base64,"));
    }
}

#[cfg(test)]
mod live {
    use super::*;

    /// Asks Signal's servers for a link code (no account needed). Needs network:
    /// `cargo test signal_link_code -- --ignored`.
    #[test]
    #[ignore]
    fn signal_link_code() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let local = tokio::task::LocalSet::new();
        local.block_on(&rt, async {
            // The same URL form the app uses, at a real path.
            let dir = std::env::temp_dir().join(format!("relay-signal-test-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            let path = dir.join(STORE_FILE);
            let store = SqliteStore::open(&format!("sqlite://{}", path.display()), OnNewIdentity::Trust)
                .await
                .unwrap();
            assert!(path.exists());
            let (tx, rx) = fut_oneshot::channel::<url::Url>();
            let link = spawn_local(Manager::link_secondary_device(
                store,
                SignalServers::Production,
                DEVICE_NAME.into(),
                tx,
            ));
            let url = tokio::time::timeout(Duration::from_secs(30), rx).await.expect("timed out").expect("no url");
            link.abort();
            println!("link url: {}", &url.as_str()[..40.min(url.as_str().len())]);
            assert_eq!(url.scheme(), "sgnl");
            assert!(qr_data_url(url.as_str()).is_some());
        });
    }

    /// How long Signal's server keeps an unscanned link code open. Takes minutes:
    /// `cargo test signal_link_code_lifetime -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn signal_link_code_lifetime() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let local = tokio::task::LocalSet::new();
        local.block_on(&rt, async {
            let dir = std::env::temp_dir().join(format!("relay-signal-life-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            let store = SqliteStore::open(&format!("sqlite://{}", dir.join(STORE_FILE).display()), OnNewIdentity::Trust)
                .await
                .unwrap();
            let (tx, rx) = fut_oneshot::channel::<url::Url>();
            let started = std::time::Instant::now();
            let link = spawn_local(Manager::link_secondary_device(store, SignalServers::Production, DEVICE_NAME.into(), tx));
            rx.await.expect("no url");
            println!("code after {:?}", started.elapsed());
            match tokio::time::timeout(Duration::from_secs(900), link).await {
                Ok(Ok(Err(e))) => println!("closed after {:?}: {e} (expired: {})", started.elapsed(), code_expired(&e)),
                Ok(other) => println!("ended after {:?}: {:?}", started.elapsed(), other.map(|r| r.map(|_| ()))),
                Err(_) => println!("still open after 15 minutes"),
            }
        });
    }
}
