//! WhatsApp, as a linked device of the user's phone (like WhatsApp Web), through the
//! unofficial whatsapp-rust client library. Read-only: Relay logs every message, yours
//! and theirs, and never sends.
//!
//! Linking is by pairing code, typed into WhatsApp on the same phone (Linked devices →
//! Link with phone number instead), so no second screen is needed. Relay asks for the
//! full history when it links, which WhatsApp then sends in batches.
//!
//! The client runs on its own thread and runtime, reconnecting by itself while the app
//! runs, and copies each message into Relay's index (`whatsapp_index`), which the UI reads.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Manager as _};
use tokio::sync::{mpsc, oneshot};
use whatsapp_rust::pair_code::PairCodeOptions;
use whatsapp_rust::prelude::*;
use whatsapp_rust::types::presence::ReceiptType;
use whatsapp_rust::wacore::store::DevicePropsOverride;
use whatsapp_rust_sqlite_storage::SqliteStore;

use crate::whatsapp_index::{self as index, NewMessage};
use crate::AppState;

pub const STORE_FILE: &str = "whatsapp.sqlite";
/// Present while Relay is linked: holds your number. Without it, Relay doesn't connect
/// (an unlinked client would only ask to pair).
const LINKED_FILE: &str = "whatsapp.linked";
/// How long a link may wait for the code to be entered before Relay gives up.
const LINK_TIMEOUT: Duration = Duration::from_secs(10 * 60);

/// What the Settings screen shows about WhatsApp.
#[derive(Debug, Clone, Default, Serialize)]
pub struct WhatsAppStatus {
    /// "off", "starting", "linking", "linked" or "error".
    pub state: String,
    /// While linking: the 8-character code to type into WhatsApp.
    pub pair_code: Option<String>,
    /// Your WhatsApp number: while linking, the one asked for; once linked, the account's.
    pub phone: Option<String>,
    /// Connected to WhatsApp right now.
    pub connected: bool,
    /// Caught up with the messages WhatsApp queued while Relay was away.
    pub synced: bool,
    /// Chats received from WhatsApp's history so far (it arrives in batches after linking).
    pub history_chats: u32,
    pub error: Option<String>,
}

enum Command {
    Link(String),
    CancelLink,
    Unlink(oneshot::Sender<Result<(), String>>),
    /// From the client: the link went through.
    Linked(String),
    /// From the client: linking failed, or this code is finished.
    LinkFailed(String),
    /// From the client: WhatsApp removed this device (from the phone, or after a long
    /// absence). The log stays.
    LoggedOut,
    LinkTimeout(u64),
}

/// Handle to the WhatsApp thread, kept in Tauri's state.
pub struct WhatsApp {
    tx: mpsc::UnboundedSender<Command>,
    status: Arc<Mutex<WhatsAppStatus>>,
}

impl WhatsApp {
    pub fn start(app: AppHandle, data_dir: PathBuf) -> Self {
        let (tx, rx) = mpsc::unbounded_channel();
        let status = Arc::new(Mutex::new(WhatsAppStatus {
            state: "starting".into(),
            ..Default::default()
        }));
        let shared = Arc::new(Shared { app, status: status.clone(), tx: tx.clone(), data_dir });
        std::thread::Builder::new()
            .name("whatsapp".into())
            .spawn(move || {
                let runtime = match tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .thread_name("whatsapp-rt")
                    .enable_all()
                    .build()
                {
                    Ok(rt) => rt,
                    Err(e) => {
                        shared.set(|s| {
                            s.state = "error".into();
                            s.error = Some(format!("Could not start WhatsApp: {e}"));
                        });
                        return;
                    }
                };
                runtime.block_on(worker(shared, rx));
            })
            .expect("spawn WhatsApp thread");
        WhatsApp { tx, status }
    }

    pub fn status(&self) -> WhatsAppStatus {
        self.status.lock().map(|s| s.clone()).unwrap_or_default()
    }

    /// Linked, or holding messages from an earlier link: WhatsApp chats then come from
    /// Relay's own log rather than from notifications.
    pub fn is_linked(&self) -> bool {
        self.status.lock().map(|s| s.state == "linked").unwrap_or(false)
    }

    fn send(&self, cmd: Command) -> Result<(), String> {
        self.tx.send(cmd).map_err(|_| "WhatsApp has stopped".to_string())
    }

    /// Starts linking to the WhatsApp account of this number (with country code).
    pub fn link(&self, phone: String) -> Result<(), String> {
        let digits = digits(&phone);
        if digits.len() < 8 {
            return Err("Enter your WhatsApp number with its country code, like +45 12 34 56 78.".into());
        }
        self.send(Command::Link(digits))
    }

    pub fn cancel_link(&self) -> Result<(), String> {
        self.send(Command::CancelLink)
    }

    pub async fn unlink(&self) -> Result<(), String> {
        let (reply, rx) = oneshot::channel();
        self.send(Command::Unlink(reply))?;
        rx.await.map_err(|_| "WhatsApp has stopped".to_string())?
    }
}

fn digits(s: &str) -> String {
    let d: String = s.chars().filter(|c| c.is_ascii_digit()).collect();
    // "00" is the international prefix in much of the world.
    d.strip_prefix("00").map(str::to_string).unwrap_or(d)
}

/// What the client's handlers share with the worker.
struct Shared {
    app: AppHandle,
    status: Arc<Mutex<WhatsAppStatus>>,
    tx: mpsc::UnboundedSender<Command>,
    data_dir: PathBuf,
}

impl Shared {
    fn set(&self, f: impl FnOnce(&mut WhatsAppStatus)) {
        if let Ok(mut s) = self.status.lock() {
            f(&mut s);
        }
        notify_ui(&self.app);
    }

    fn state(&self) -> String {
        self.status.lock().map(|s| s.state.clone()).unwrap_or_default()
    }

    fn db<T>(&self, f: impl FnOnce(&mut diesel::SqliteConnection) -> Result<T, String>) -> Result<T, String> {
        let state = self.app.state::<AppState>();
        let mut conn = state.conn.lock().map_err(|_| "Database lock poisoned".to_string())?;
        f(&mut conn)
    }

    fn learn_lid(&self, lid: &str, number: &str) {
        let _ = self.db(|c| index::learn_lid(c, lid, number));
    }

    /// The key Relay files a chat under, and its number for a 1:1 chat when known. None
    /// for what isn't a chat (status updates, broadcast lists, channels).
    async fn chat_key(&self, client: &Client, chat: &Jid, alt: Option<&Jid>) -> Option<(String, Option<String>)> {
        let chat = chat.to_non_ad();
        match chat.server {
            Server::Group => Some((chat.to_string(), None)),
            Server::Pn => Some((index::number_key(&chat.user), Some(format!("+{}", chat.user)))),
            Server::Lid => {
                let lid = chat.user.to_string();
                let number = match alt.filter(|a| a.server == Server::Pn) {
                    Some(pn) => {
                        self.learn_lid(&lid, &pn.user);
                        Some(pn.user.to_string())
                    }
                    None => match self.db(|c| index::number_for_lid(c, &lid)).ok().flatten() {
                        Some(n) => Some(n),
                        None => match client.get_lid_pn_entry(&chat).await {
                            Ok(Some(entry)) => {
                                self.learn_lid(&lid, &entry.phone_number);
                                Some(entry.phone_number.to_string())
                            }
                            _ => None,
                        },
                    },
                };
                Some(match number {
                    Some(n) => (index::number_key(&n), Some(format!("+{n}"))),
                    None => (format!("{lid}@{}", index::LID_SERVER), None),
                })
            }
            _ => None,
        }
    }

    /// A message that arrived while Relay was connected.
    async fn on_message(&self, client: &Client, info: &MessageInfo, message: &wa::Message) {
        let src = &info.source;
        // WhatsApp gives the other id of whoever is on the other side, when it has one.
        if let Some(alt) = &src.sender_alt {
            learn_pair(self, &src.sender, alt);
        }
        if let Some(alt) = &src.recipient_alt {
            if let Some(recipient) = &src.recipient {
                learn_pair(self, recipient, alt);
            }
        }
        let alt = if src.is_from_me { src.recipient_alt.as_ref() } else { src.sender_alt.as_ref() };
        let Some((chat, phone)) = self.chat_key(client, &src.chat, alt).await else { return };
        let item = Item {
            chat: chat.clone(),
            phone: phone.clone(),
            msg_id: info.id.to_string(),
            sender_key: src.sender.to_non_ad().to_string(),
            sender_name: info.push_name.to_string(),
            outgoing: src.is_from_me,
            at: info.timestamp.as_millis(),
            content: content(message),
        };
        let is_group = index::is_group_key(&chat);
        let name = if !src.is_from_me && !is_group { info.push_name.to_string() } else { String::new() };
        let _ = self.db(|c| {
            index::upsert_chat(c, &chat, &name, false, phone.as_deref())?;
            apply(c, &item)
        });
        if is_group && !self.db(|c| index::has_chat_title(c, &chat)).unwrap_or(true) {
            if let Ok(meta) = client.groups().fetch_metadata(&src.chat.to_non_ad()).await {
                if let Some(subject) = meta.subject.filter(|s| !s.trim().is_empty()) {
                    let _ = self.db(|c| index::upsert_chat(c, &chat, &subject, true, None));
                }
            }
        }
        notify_ui(&self.app);
    }

    /// A batch of WhatsApp's history: chats, their messages, names and hidden ids.
    async fn on_history(&self, client: &Client, sync: &wa::HistorySync) {
        for m in &sync.phone_number_to_lid_mappings {
            if let (Some(pn), Some(lid)) = (jid(m.pn_jid.as_deref()), jid(m.lid_jid.as_deref())) {
                self.learn_lid(&lid.user, &pn.user);
            }
        }
        let mut chats = 0;
        for conv in &sync.conversations {
            let Some(chat_jid) = jid(Some(&conv.id)) else { continue };
            let alt = jid(conv.pn_jid.as_deref());
            if let (Some(pn), true) = (&alt, chat_jid.server == Server::Lid) {
                self.learn_lid(&chat_jid.user, &pn.user);
            }
            let Some((chat, phone)) = self.chat_key(client, &chat_jid, alt.as_ref()).await else { continue };
            chats += 1;
            let name = conv
                .name
                .as_deref()
                .or(conv.display_name.as_deref())
                .unwrap_or("")
                .to_string();
            let is_group = index::is_group_key(&chat);
            let items: Vec<Item> = conv
                .messages
                .iter()
                .filter_map(|hm| hm.message.as_option())
                .filter_map(|w| {
                    let key = w.key.as_option()?;
                    let msg_id = key.id.clone()?;
                    let message = w.message.as_option()?;
                    let outgoing = key.from_me.unwrap_or(false);
                    let sender = w.participant.clone().or_else(|| key.participant.clone()).unwrap_or_else(|| conv.id.clone());
                    Some(Item {
                        chat: chat.clone(),
                        phone: phone.clone(),
                        msg_id,
                        sender_key: jid(Some(&sender)).map(|j| j.to_non_ad().to_string()).unwrap_or(sender),
                        sender_name: w.push_name.clone().unwrap_or_default(),
                        outgoing,
                        at: w.message_timestamp.unwrap_or(0) as i64 * 1000,
                        content: content(message),
                    })
                })
                .collect();
            let _ = self.db(|c| {
                // History names a contact as you saved them, and a group by its subject.
                index::upsert_chat(c, &chat, &name, !name.trim().is_empty(), phone.as_deref())?;
                for item in &items {
                    apply(c, item)?;
                }
                Ok(())
            });
            if is_group && name.trim().is_empty() && !self.db(|c| index::has_chat_title(c, &chat)).unwrap_or(true) {
                if let Ok(meta) = client.groups().fetch_metadata(&chat_jid).await {
                    if let Some(subject) = meta.subject.filter(|s| !s.trim().is_empty()) {
                        let _ = self.db(|c| index::upsert_chat(c, &chat, &subject, true, None));
                    }
                }
            }
        }
        for p in &sync.pushnames {
            if let (Some(j), Some(name)) = (jid(p.id.as_deref()), p.pushname.as_deref()) {
                if let Some((chat, phone)) = self.chat_key(client, &j, None).await {
                    let _ = self.db(|c| index::upsert_chat(c, &chat, name, false, phone.as_deref()));
                }
            }
        }
        self.set(|s| s.history_chats += chats);
    }

    async fn on_event(&self, event: &Event, client: &Arc<Client>) {
        match event {
            Event::Connected(_) => self.set(|s| {
                s.connected = true;
                if s.state == "linked" {
                    s.error = None;
                }
            }),
            Event::Disconnected(_) => self.set(|s| {
                s.connected = false;
                s.synced = false;
            }),
            Event::PairSuccess(p) => {
                let _ = self.tx.send(Command::Linked(format!("+{}", p.id.user)));
            }
            Event::PairError(e) => {
                let _ = self.tx.send(Command::LinkFailed(format!("WhatsApp didn't accept the link: {}", e.error)));
            }
            Event::PairingCodeError(e) => {
                let _ = self.tx.send(Command::LinkFailed(format!(
                    "WhatsApp didn't give a code for this number. Check that it's the number WhatsApp runs on, with its country code. ({})",
                    e.error
                )));
            }
            Event::PairingCodeRefresh(_) => {
                // The code is finished: ask for a new one for the same number.
                let phone = self.status.lock().ok().and_then(|s| s.phone.clone());
                if let Some(phone) = phone {
                    self.set(|s| s.pair_code = None);
                    let options = PairCodeOptions { phone_number: digits(&phone), ..Default::default() };
                    let _ = client.pair_with_code(options).await;
                }
            }
            Event::LoggedOut(_) => {
                let _ = self.tx.send(Command::LoggedOut);
            }
            Event::OfflineSyncCompleted(_) => {
                self.set(|s| s.synced = true);
                keep_awake(&self.app, false);
            }
            Event::HistorySync(h) => {
                if let Some(sync) = h.get() {
                    self.on_history(client, sync).await;
                }
            }
            Event::ContactUpdate(u) => {
                let action = &u.action;
                if let (Some(lid), Some(pn)) = (jid(action.lid_jid.as_deref()), jid(action.pn_jid.as_deref())) {
                    self.learn_lid(&lid.user, &pn.user);
                }
                let name = action.full_name.as_deref().or(action.first_name.as_deref()).unwrap_or("");
                if !name.trim().is_empty() {
                    if let Some((chat, phone)) = self.chat_key(client, &u.jid, jid(action.pn_jid.as_deref()).as_ref()).await {
                        let _ = self.db(|c| index::upsert_chat(c, &chat, name, true, phone.as_deref()));
                        notify_ui(&self.app);
                    }
                }
            }
            Event::MarkChatAsReadUpdate(u) => {
                if u.action.read == Some(true) {
                    if let Some((chat, _)) = self.chat_key(client, &u.jid, None).await {
                        if self.db(|c| index::mark_chat_read(c, &chat)).unwrap_or(false) {
                            notify_ui(&self.app);
                        }
                    }
                }
            }
            // You read (or played) messages on your phone or another linked device. The
            // client files these under the chat they were read in; `is_from_me` marks the
            // ones it could, so a read is never filed under a chat with yourself.
            Event::Receipt(r)
                if r.source.is_from_me && matches!(r.r#type, ReceiptType::ReadSelf | ReceiptType::PlayedSelf) =>
            {
                if let Some((chat, _)) = self.chat_key(client, &r.source.chat, None).await {
                    let ids: Vec<&str> = r.message_ids.iter().map(|id| id.as_str()).collect();
                    if self.db(|c| index::mark_read_through(c, &chat, &ids, r.timestamp.as_millis())).unwrap_or(false) {
                        notify_ui(&self.app);
                    }
                }
            }
            Event::TemporaryBan(_) => self.set(|s| {
                s.error = Some("WhatsApp has temporarily blocked this account from linked devices. Relay will try again later.".into());
            }),
            _ => {}
        }
    }
}

/// Two ids of the same person (a hidden id and a number), in either order.
fn learn_pair(shared: &Shared, a: &Jid, b: &Jid) {
    match (a.server, b.server) {
        (Server::Lid, Server::Pn) => shared.learn_lid(&a.user, &b.user),
        (Server::Pn, Server::Lid) => shared.learn_lid(&b.user, &a.user),
        _ => {}
    }
}

fn jid(s: Option<&str>) -> Option<Jid> {
    s.filter(|s| !s.is_empty())?.parse::<Jid>().ok()
}

/// Tell the web view that WhatsApp's state or messages changed.
fn notify_ui(app: &AppHandle) {
    for window in app.webview_windows().values() {
        let _ = window.eval("window.dispatchEvent(new Event('relay:whatsapp-changed'))");
    }
}

/// Keeps the app awake on Android while linking: the code is typed into WhatsApp, with
/// Relay in the background, where Android would otherwise freeze it and drop the
/// connection, and the first history arrives right after.
fn keep_awake(app: &AppHandle, active: bool) {
    use tauri_plugin_relay_phone::RelayPhoneExt;
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let _ = app.relay_phone().set_linking(active, "whatsapp").await;
    });
}

fn remove_store(dir: &Path) {
    for suffix in ["", "-wal", "-shm", "-journal"] {
        let _ = std::fs::remove_file(dir.join(format!("{STORE_FILE}{suffix}")));
    }
}

async fn worker(shared: Arc<Shared>, mut rx: mpsc::UnboundedReceiver<Command>) {
    let dir = shared.data_dir.clone();
    let linked_file = dir.join(LINKED_FILE);
    let mut running: Option<BotHandle> = None;
    let mut link_generation = 0u64;

    match std::fs::read_to_string(&linked_file) {
        Ok(phone) => match start_bot(&shared, None).await {
            Ok(handle) => {
                running = Some(handle);
                shared.set(|s| {
                    *s = WhatsAppStatus { state: "linked".into(), phone: Some(phone.trim().to_string()), ..Default::default() }
                });
            }
            Err(e) => shared.set(|s| {
                s.state = "error".into();
                s.error = Some(e);
            }),
        },
        Err(_) => shared.set(|s| s.state = "off".into()),
    }

    while let Some(cmd) = rx.recv().await {
        match cmd {
            Command::Link(phone) => {
                if shared.state() == "linked" {
                    continue;
                }
                // A new code: whatever link was waiting starts over.
                if let Some(handle) = running.take() {
                    handle.abort();
                }
                remove_store(&dir);
                link_generation += 1;
                shared.set(|s| {
                    *s = WhatsAppStatus { state: "linking".into(), phone: Some(format!("+{phone}")), ..Default::default() }
                });
                keep_awake(&shared.app, true);
                let options = PairCodeOptions { phone_number: phone, ..Default::default() };
                match start_bot(&shared, Some(options)).await {
                    Ok(handle) => {
                        running = Some(handle);
                        let tx = shared.tx.clone();
                        let generation = link_generation;
                        tokio::spawn(async move {
                            tokio::time::sleep(LINK_TIMEOUT).await;
                            let _ = tx.send(Command::LinkTimeout(generation));
                        });
                    }
                    Err(e) => {
                        keep_awake(&shared.app, false);
                        shared.set(|s| *s = WhatsAppStatus { state: "error".into(), error: Some(e), ..Default::default() });
                    }
                }
            }
            Command::CancelLink => {
                if shared.state() == "linking" {
                    if let Some(handle) = running.take() {
                        handle.abort();
                    }
                    remove_store(&dir);
                    keep_awake(&shared.app, false);
                    shared.set(|s| *s = WhatsAppStatus { state: "off".into(), ..Default::default() });
                }
            }
            Command::LinkTimeout(generation) => {
                if generation == link_generation && shared.state() == "linking" {
                    if let Some(handle) = running.take() {
                        handle.abort();
                    }
                    remove_store(&dir);
                    keep_awake(&shared.app, false);
                    shared.set(|s| {
                        *s = WhatsAppStatus {
                            state: "error".into(),
                            error: Some("No code was entered in time. Try again, and enter the code in WhatsApp within a few minutes.".into()),
                            ..Default::default()
                        }
                    });
                }
            }
            Command::Linked(phone) => {
                let _ = std::fs::write(&linked_file, &phone);
                shared.set(|s| {
                    s.state = "linked".into();
                    s.phone = Some(phone);
                    s.pair_code = None;
                    s.error = None;
                });
                // keep_awake ends once the first sync is done (OfflineSyncCompleted), or
                // when the service's own time limit runs out.
            }
            Command::LinkFailed(message) => {
                if shared.state() == "linking" {
                    if let Some(handle) = running.take() {
                        handle.abort();
                    }
                    remove_store(&dir);
                    keep_awake(&shared.app, false);
                    shared.set(|s| *s = WhatsAppStatus { state: "error".into(), error: Some(message), ..Default::default() });
                }
            }
            Command::LoggedOut => {
                if let Some(handle) = running.take() {
                    handle.abort();
                }
                remove_store(&dir);
                let _ = std::fs::remove_file(&linked_file);
                shared.set(|s| {
                    *s = WhatsAppStatus {
                        state: "off".into(),
                        error: Some("WhatsApp logged Relay out (it was removed under Linked devices, or not opened for a long time). Relay keeps the messages it logged; link again to go on logging.".into()),
                        ..Default::default()
                    }
                });
            }
            Command::Unlink(reply) => {
                let mut remote_error = None;
                if let Some(handle) = running.take() {
                    let client = handle.client();
                    // Remove this device from the account; if WhatsApp can't be reached, the
                    // phone still lists it until removed there.
                    let report = tokio::time::timeout(Duration::from_secs(20), client.logout()).await;
                    if report.is_err() {
                        remote_error = Some("WhatsApp didn't answer".to_string());
                    }
                    handle.abort();
                }
                remove_store(&dir);
                let _ = std::fs::remove_file(&linked_file);
                let cleared = shared.db(index::clear);
                shared.set(|s| {
                    *s = WhatsAppStatus {
                        state: "off".into(),
                        error: remote_error.map(|e| {
                            format!("Relay forgot the link, but couldn't remove it from WhatsApp ({e}). Remove it under Linked devices in WhatsApp.")
                        }),
                        ..Default::default()
                    }
                });
                let _ = reply.send(cleared);
            }
        }
    }
}

/// Opens the store and starts the client: linking with `pair` (a fresh store), or
/// reconnecting as the linked device.
async fn start_bot(shared: &Arc<Shared>, pair: Option<PairCodeOptions>) -> Result<BotHandle, String> {
    let path = shared.data_dir.join(STORE_FILE);
    let store = SqliteStore::open(&path.to_string_lossy())
        .await
        .map_err(|e| format!("Could not open the WhatsApp store: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    let on_code = shared.clone();
    let on_msg = shared.clone();
    let on_evt = shared.clone();
    let mut builder = Bot::builder()
        .with_backend(store)
        // Shown in WhatsApp's Linked devices; and asks the phone for the full history.
        .with_device_props(
            DevicePropsOverride::new()
                .with_platform_type(wa::device_props::PlatformType::DESKTOP)
                .with_require_full_sync(true),
        )
        .on_pair_code(move |code, _timeout| {
            let shared = on_code.clone();
            async move { shared.set(|s| s.pair_code = Some(code)) }
        })
        .on_message(move |ctx| {
            let shared = on_msg.clone();
            async move { shared.on_message(&ctx.client, &ctx.info, &ctx.message).await }
        })
        .on_event(move |event, client| {
            let shared = on_evt.clone();
            async move { shared.on_event(&event, &client).await }
        });
    if let Some(options) = pair {
        builder = builder.with_pair_code(options);
    }
    let bot = builder.build().await.map_err(|e| format!("Could not start WhatsApp: {e}"))?;
    Ok(bot.spawn())
}

/// One message, ready for the index.
struct Item {
    chat: String,
    phone: Option<String>,
    msg_id: String,
    sender_key: String,
    sender_name: String,
    outgoing: bool,
    at: i64,
    content: Content,
}

/// What a WhatsApp message changes in Relay's log.
#[derive(Debug, PartialEq)]
enum Content {
    Text(String),
    Edit { msg_id: String, body: String },
    Delete { msg_id: String },
    /// Nothing to log: reactions, receipts, key exchanges, settings.
    Skip,
}

fn apply(conn: &mut diesel::SqliteConnection, item: &Item) -> Result<(), String> {
    match &item.content {
        Content::Text(body) => {
            let new = index::insert_message(
                conn,
                &NewMessage {
                    chat_key: &item.chat,
                    msg_id: &item.msg_id,
                    sender_key: &item.sender_key,
                    sender_name: &item.sender_name,
                    outgoing: item.outgoing,
                    sent_at: item.at,
                    body,
                },
            )?;
            if new && !index::is_group_key(&item.chat) {
                if let Some(phone) = &item.phone {
                    index::record_touch(conn, phone, item.at)?;
                }
            }
        }
        Content::Edit { msg_id, body } => {
            index::edit_message(conn, msg_id, body)?;
        }
        Content::Delete { msg_id } => {
            index::delete_message(conn, msg_id)?;
        }
        Content::Skip => {}
    }
    Ok(())
}

fn content(message: &wa::Message) -> Content {
    use wa::message::protocol_message::Type;
    let base = message.get_base_message();
    if let Some(p) = base.protocol_message.as_option() {
        let target = p.key.as_option().and_then(|k| k.id.clone());
        return match (p.r#type, target) {
            (Some(Type::REVOKE), Some(msg_id)) => Content::Delete { msg_id },
            (Some(Type::MESSAGE_EDIT), Some(msg_id)) => match p.edited_message.as_option().and_then(message_text) {
                Some(body) => Content::Edit { msg_id, body },
                None => Content::Skip,
            },
            _ => Content::Skip,
        };
    }
    message_text(base).map(Content::Text).unwrap_or(Content::Skip)
}

/// The text Relay logs for a message: its text, with a label for what it carries
/// ("[Photo] caption"); None for messages with nothing to show.
fn message_text(message: &wa::Message) -> Option<String> {
    let m = message.get_base_message();
    let poll = [
        &m.poll_creation_message,
        &m.poll_creation_message_v2,
        &m.poll_creation_message_v3,
        &m.poll_creation_message_v5,
        &m.poll_creation_message_v6,
    ]
    .into_iter()
    .find_map(|p| p.as_option());
    let label: Option<String> = if m.image_message.is_set() || m.instant_image_message.is_set() {
        Some("Photo".into())
    } else if m.ptv_message.is_set() || m.instant_video_message.is_set() {
        Some("Video message".into())
    } else if m.video_message.is_set() {
        Some("Video".into())
    } else if let Some(audio) = m.audio_message.as_option() {
        Some(if audio.ptt == Some(true) { "Voice message" } else { "Audio" }.into())
    } else if let Some(doc) = m.document_message.as_option() {
        Some(match doc.file_name.as_deref().filter(|n| !n.is_empty()) {
            Some(name) => format!("File: {name}"),
            None => "File".into(),
        })
    } else if m.sticker_message.is_set() || m.lottie_sticker_message.is_set() {
        Some("Sticker".into())
    } else if m.contact_message.is_set() || m.contacts_array_message.is_set() {
        Some("Contact".into())
    } else if m.location_message.is_set() || m.live_location_message.is_set() {
        Some("Location".into())
    } else if let Some(p) = poll {
        Some(match p.name.as_deref().filter(|n| !n.is_empty()) {
            Some(name) => format!("Poll: {name}"),
            None => "Poll".into(),
        })
    } else if m.event_message.is_set() {
        Some("Event".into())
    } else {
        None
    };
    let text = m.text_content().or_else(|| m.get_caption()).unwrap_or("").trim().to_string();
    match (text.is_empty(), label) {
        (false, Some(label)) => Some(format!("[{label}] {text}")),
        (false, None) => Some(text),
        (true, Some(label)) => Some(format!("[{label}]")),
        (true, None) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // The protobuf types are non-exhaustive: built from their defaults, field by field.
    fn text(s: &str) -> wa::Message {
        let mut m = wa::Message::default();
        m.conversation = Some(s.into());
        m
    }

    #[test]
    fn numbers_are_digits_without_the_international_prefix() {
        assert_eq!(digits("+45 20 41 88 12"), "4520418812");
        assert_eq!(digits("0045 20 41 88 12"), "4520418812");
    }

    #[test]
    fn logs_text_and_labels_media() {
        assert_eq!(content(&text("Hi")), Content::Text("Hi".into()));
        assert_eq!(content(&text("  ")), Content::Skip);

        let mut image = wa::message::ImageMessage::default();
        image.caption = Some("Look".into());
        let mut photo = wa::Message::default();
        photo.image_message = MessageField::some(image);
        assert_eq!(content(&photo), Content::Text("[Photo] Look".into()));

        let mut audio = wa::message::AudioMessage::default();
        audio.ptt = Some(true);
        let mut voice = wa::Message::default();
        voice.audio_message = MessageField::some(audio);
        assert_eq!(content(&voice), Content::Text("[Voice message]".into()));

        let mut reaction = wa::Message::default();
        reaction.reaction_message = MessageField::some(Default::default());
        assert_eq!(content(&reaction), Content::Skip);
    }

    #[test]
    fn reads_edits_and_deletions() {
        use wa::message::protocol_message::Type;
        let mut key = wa::MessageKey::default();
        key.id = Some("ABC".into());

        let mut p = wa::message::ProtocolMessage::default();
        p.key = MessageField::some(key.clone());
        p.r#type = Some(Type::REVOKE);
        let mut revoke = wa::Message::default();
        revoke.protocol_message = MessageField::some(p);
        assert_eq!(content(&revoke), Content::Delete { msg_id: "ABC".into() });

        let mut p = wa::message::ProtocolMessage::default();
        p.key = MessageField::some(key);
        p.r#type = Some(Type::MESSAGE_EDIT);
        p.edited_message = MessageField::some(text("Fixed"));
        let mut edit = wa::Message::default();
        edit.protocol_message = MessageField::some(p);
        assert_eq!(content(&edit), Content::Edit { msg_id: "ABC".into(), body: "Fixed".into() });
    }
}

#[cfg(test)]
mod live {
    use super::*;

    /// Connects to WhatsApp with a fresh store and waits for a link code (QR), which needs
    /// no account and touches none. Needs a direct connection to WhatsApp (the transport
    /// doesn't go through an HTTP proxy):
    /// `cargo test whatsapp_link_code -- --ignored`.
    #[test]
    #[ignore]
    fn whatsapp_link_code() {
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        rt.block_on(async {
            let dir = std::env::temp_dir().join(format!("relay-whatsapp-test-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            let store = SqliteStore::open(&dir.join(STORE_FILE).to_string_lossy()).await.unwrap();
            let (tx, mut rx) = mpsc::unbounded_channel::<String>();
            let bot = Bot::builder()
                .with_backend(store)
                .on_qr_code(move |code, _timeout| {
                    let tx = tx.clone();
                    async move {
                        let _ = tx.send(code);
                    }
                })
                .build()
                .await
                .unwrap();
            let handle = bot.spawn();
            let code = tokio::time::timeout(Duration::from_secs(60), rx.recv()).await.expect("timed out").expect("no code");
            handle.abort();
            println!("link code: {}…", &code[..12.min(code.len())]);
            assert!(code.len() > 20);
            let _ = std::fs::remove_dir_all(&dir);
        });
    }
}
