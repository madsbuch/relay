mod agent;
mod categories;
mod db;
mod drafts;
mod models;
mod replies;
mod schema;
mod signal;
mod signal_index;
mod whatsapp;
mod whatsapp_index;
mod messenger;
mod messenger_index;

use std::collections::HashMap;
use std::sync::Mutex;

use diesel::sqlite::SqliteConnection;
use tauri::{AppHandle, Manager, State};
use tauri_plugin_relay_phone::RelayPhoneExt;

use crate::signal::{Signal, SignalStatus};
use crate::messenger::{Messenger, MessengerStatus};
use crate::whatsapp::{WhatsApp, WhatsAppStatus};

use crate::models::{
    AppSnapshotDto, ConversationDto, CreateReminderInput, LaunchRequestDto, LogTouchpointInput,
    SmsMessageDto, SmsThreadDto, TimelineEventDto, UpdateReminderInput,
};

/// How many SMS messages the in-app thread reader loads per page.
const SMS_THREAD_PAGE: u32 = 150;
/// How many conversations the Messages tab lists.
const CONVERSATION_LIMIT: u32 = 400;

pub(crate) struct AppState {
    pub(crate) conn: Mutex<SqliteConnection>,
}


fn lock_db<'a>(
    state: &'a State<'a, AppState>,
) -> Result<std::sync::MutexGuard<'a, SqliteConnection>, String> {
    state
        .conn
        .lock()
        .map_err(|_| "Database lock poisoned".to_string())
}

/// WhatsApp chats come from Relay's own log (the linked device) once it is linked or
/// holds messages; until then, from the notification reader.
fn whatsapp_logged(app: &AppHandle, state: &State<'_, AppState>) -> bool {
    if app.state::<WhatsApp>().is_linked() {
        return true;
    }
    lock_db(state)
        .ok()
        .and_then(|mut conn| whatsapp_index::has_messages(&mut conn).ok())
        .unwrap_or(false)
}

/// Messenger chats come from Relay's own log (the Facebook session) once logged in or
/// holding messages; until then, from the notification reader.
fn messenger_logged(app: &AppHandle, state: &State<'_, AppState>) -> bool {
    if app.state::<Messenger>().is_on() {
        return true;
    }
    lock_db(state)
        .ok()
        .and_then(|mut conn| messenger_index::has_messages(&mut conn).ok())
        .unwrap_or(false)
}

async fn sync_and_snapshot(
    app: &AppHandle,
    state: &State<'_, AppState>,
) -> Result<AppSnapshotDto, String> {
    let phone = app.relay_phone();
    let perms = phone.permissions().await.map_err(|e| e.to_string())?;
    let contacts = if perms.contacts {
        phone.list_contacts().await.map_err(|e| e.to_string())?
    } else {
        vec![]
    };
    let touches = if perms.sms || perms.calls {
        phone.latest_touches().await.map_err(|e| e.to_string())?
    } else {
        vec![]
    };

    // WhatsApp and Messenger chats: by number when the chat has one, else by name.
    let mut touches = touches;
    let mut named_touches = vec![];
    for t in phone.chat_touches().await.unwrap_or_default() {
        match db::phone_suffix(&t.phone) {
            Some(phone_suffix) => touches.push(tauri_plugin_relay_phone::models::PhoneTouch {
                phone_suffix,
                at: t.at,
                channel: t.channel,
            }),
            None if !t.name.trim().is_empty() => named_touches.push((t.name, t.at, t.channel)),
            None => {}
        }
    }

    let mut conn = lock_db(state)?;
    // WhatsApp, from the linked device's log: 1:1 chats by number.
    for (phone, at) in whatsapp_index::touches(&mut conn)? {
        if let Some(phone_suffix) = db::phone_suffix(&phone) {
            touches.push(tauri_plugin_relay_phone::models::PhoneTouch {
                phone_suffix,
                at,
                channel: "whatsapp".into(),
            });
        }
    }
    // Messenger, from the session's log: 1:1 chats by the person's name.
    for (name, at) in messenger_index::touches(&mut conn)? {
        named_touches.push((name, at, "messenger".into()));
    }
    if !contacts.is_empty() {
        db::sync_device_data(&mut conn, &contacts, &touches)?;
        db::record_named_touches(&mut conn, &named_touches)?;
    }
    db::load_snapshot(&mut conn, perms)
}

#[tauri::command]
async fn sync_and_load(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<AppSnapshotDto, String> {
    sync_and_snapshot(&app, &state).await
}

#[tauri::command]
async fn request_permission(
    app: AppHandle,
    state: State<'_, AppState>,
    kind: String,
) -> Result<AppSnapshotDto, String> {
    app.relay_phone()
        .request_permission(&kind)
        .await
        .map_err(|e| e.to_string())?;
    sync_and_snapshot(&app, &state).await
}

#[tauri::command]
async fn get_person_timeline(
    app: AppHandle,
    state: State<'_, AppState>,
    lookup_key: String,
) -> Result<Vec<TimelineEventDto>, String> {
    let phones = {
        let mut conn = lock_db(&state)?;
        db::phones_for_person(&mut conn, &lookup_key)?
    };
    let phone_events = app
        .relay_phone()
        .person_history(phones)
        .await
        .map_err(|e| e.to_string())?;
    let mut conn = lock_db(&state)?;
    db::load_merged_timeline(&mut conn, &lookup_key, phone_events)
}

/// The numbers a conversation covers: all of a person's numbers, or the one address.
/// A conversation can also be named by Android's thread id alone (e.g. senders like
/// "PostNord" that have no number).
fn thread_phones(
    state: &State<'_, AppState>,
    lookup_key: Option<&str>,
    address: Option<&str>,
) -> Result<Vec<String>, String> {
    if let Some(key) = lookup_key {
        let mut conn = lock_db(state)?;
        return db::phones_for_person(&mut conn, key);
    }
    Ok(address.map(|a| vec![a.to_string()]).unwrap_or_default())
}

#[tauri::command]
async fn get_sms_thread(
    app: AppHandle,
    state: State<'_, AppState>,
    lookup_key: Option<String>,
    thread_id: Option<i64>,
    address: Option<String>,
    before: Option<i64>,
) -> Result<SmsThreadDto, String> {
    let phones = thread_phones(&state, lookup_key.as_deref(), address.as_deref())?;
    // A person's conversation spans their numbers; otherwise prefer Android's thread.
    let thread_id = if lookup_key.is_some() { None } else { thread_id };
    let thread = app
        .relay_phone()
        .sms_thread(phones, thread_id, before, SMS_THREAD_PAGE)
        .await
        .map_err(|e| e.to_string())?;
    Ok(SmsThreadDto {
        before,
        messages: thread
            .messages
            .into_iter()
            .map(|m| SmsMessageDto {
                id: m.id,
                address: m.address,
                direction: m.direction,
                status: m.status,
                at: m.at,
                body: m.body,
                read: m.read,
                images: m.images,
            })
            .collect(),
        has_more: thread.has_more,
        can_reply: true,
    })
}

#[tauri::command]
async fn list_conversations(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<Vec<ConversationDto>, String> {
    let (marks, signal, moved, contacts, dismissed) = {
        let mut conn = lock_db(&state)?;
        (
            db::sms_read_marks(&mut conn)?,
            signal_index::conversations(&mut conn, CONVERSATION_LIMIT as i64)?,
            categories::overrides(&mut conn)?,
            categories::contact_suffixes(&mut conn)?,
            replies::dismissals(&mut conn)?,
        )
    };
    let conversations = match app.relay_phone().conversations(CONVERSATION_LIMIT).await {
        Ok(list) => list,
        // Without SMS access, still list Signal.
        Err(_) if !signal.is_empty() => vec![],
        Err(e) => return Err(e.to_string()),
    };
    let mut all: Vec<ConversationDto> = conversations
        .into_iter()
        .map(|c| {
            // Unread on the phone, less what was read in Relay (when it isn't the
            // default SMS app, Android keeps no read state for it).
            let unread = match marks.get(&db::sms_address_key(&c.address)) {
                Some(&read_at) if !c.unread_at.is_empty() => {
                    c.unread_at.iter().filter(|&&at| at > read_at).count() as i64
                }
                _ => c.unread,
            };
            let category_key = categories::sms_key(&c.address);
            let category = categories::classify_sms(&c.address, c.replied, &contacts).to_string();
            ConversationDto {
                channel: "sms".into(),
                thread_id: c.thread_id,
                thread_key: String::new(),
                title: String::new(),
                address: c.address,
                at: c.at,
                direction: c.direction,
                status: c.status,
                snippet: c.snippet,
                unread,
                category,
                category_key,
                is_group: c.is_group,
                reply_due_at: None,
            }
        })
        .collect();
    all.extend(signal);
    let logged = whatsapp_logged(&app, &state);
    if logged {
        let mut conn = lock_db(&state)?;
        all.extend(whatsapp_index::conversations(&mut conn, CONVERSATION_LIMIT as i64)?);
    }
    let messenger_logged = messenger_logged(&app, &state);
    if messenger_logged {
        let mut conn = lock_db(&state)?;
        all.extend(messenger_index::conversations(&mut conn, CONVERSATION_LIMIT as i64)?);
    }
    // The logs have every message of their app; the notification reader's copies would
    // show each chat twice.
    let from_log = |app: &str| (logged && app == "whatsapp") || (messenger_logged && app == "messenger");
    let chats = app
        .relay_phone()
        .chat_conversations(CONVERSATION_LIMIT)
        .await
        .unwrap_or_default();
    // When each chat was last opened in its own app, where Relay can't see replies (the
    // WhatsApp log sees both sides, so it needs none).
    let opened: HashMap<String, i64> = chats
        .iter()
        .filter(|c| !from_log(&c.app))
        .map(|c| (format!("{}:{}", c.app, c.thread_key), c.opened_at))
        .collect();
    all.extend(
        chats
            .into_iter()
            .filter(|c| !from_log(&c.app))
            .map(|c| ConversationDto {
                is_group: c.is_group,
                reply_due_at: None,
                category_key: format!("{}:{}", c.app, c.thread_key),
                channel: c.app,
                thread_id: 0,
                thread_key: c.thread_key,
                title: c.title,
                address: c.phone,
                at: c.at,
                status: if c.direction == "outgoing" { "sent" } else { "received" }.into(),
                direction: c.direction,
                snippet: c.snippet,
                unread: c.unread,
                category: categories::PEOPLE.into(),
            }),
    );
    let now = db::now_ms();
    for convo in &mut all {
        if let Some(category) = moved.get(&convo.category_key) {
            convo.category = category.clone();
        }
        let handling = replies::Handling {
            is_group: convo.is_group,
            opened_at: opened.get(&convo.category_key).copied().unwrap_or(0),
            dismissed_at: dismissed.get(&convo.category_key).copied().unwrap_or(0),
        };
        convo.reply_due_at = replies::reply_due_at(convo, handling, now);
    }
    all.sort_by(|a, b| b.at.cmp(&a.at));
    Ok(all)
}

/// Marks a conversation "Conversation over": it no longer waits on a reply, until they
/// write again.
#[tauri::command]
fn dismiss_reply(state: State<'_, AppState>, key: String) -> Result<(), String> {
    let mut conn = lock_db(&state)?;
    replies::dismiss(&mut conn, &key, db::now_ms())
}

/// Moves a conversation between People and Other; it stays there.
#[tauri::command]
fn set_conversation_category(
    state: State<'_, AppState>,
    key: String,
    category: String,
) -> Result<(), String> {
    let mut conn = lock_db(&state)?;
    categories::set(&mut conn, &key, &category)
}

#[tauri::command]
async fn mark_sms_read(
    app: AppHandle,
    state: State<'_, AppState>,
    lookup_key: Option<String>,
    thread_id: Option<i64>,
    address: Option<String>,
) -> Result<(), String> {
    let phones = thread_phones(&state, lookup_key.as_deref(), address.as_deref())?;
    {
        let mut conn = lock_db(&state)?;
        db::mark_sms_read(&mut conn, &phones, db::now_ms())?;
    }
    let thread_id = if lookup_key.is_some() { None } else { thread_id };
    // Also store it on the phone, which Android allows only the default SMS app.
    app.relay_phone()
        .mark_read(phones, thread_id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn load_snapshot(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<AppSnapshotDto, String> {
    let perms = app.relay_phone().permissions().await.map_err(|e| e.to_string())?;
    let mut conn = lock_db(&state)?;
    db::load_snapshot(&mut conn, perms)
}

/// Looks up whether this person's numbers are on Signal (once; quietly, since it runs as
/// a page opens), and returns the snapshot, with their Signal chat if they are.
#[tauri::command]
async fn signal_discover(
    app: AppHandle,
    state: State<'_, AppState>,
    signal: State<'_, Signal>,
    lookup_key: String,
) -> Result<AppSnapshotDto, String> {
    let _ = signal.discover(Some(vec![lookup_key])).await;
    load_snapshot(app, state).await
}

#[tauri::command]
fn signal_status(signal: State<'_, Signal>) -> SignalStatus {
    signal.status()
}

#[tauri::command]
fn signal_link(signal: State<'_, Signal>) -> Result<(), String> {
    signal.link()
}

#[tauri::command]
fn signal_cancel_link(signal: State<'_, Signal>) -> Result<(), String> {
    signal.cancel_link()
}

#[tauri::command]
fn signal_resume(signal: State<'_, Signal>) -> Result<(), String> {
    signal.resume()
}

#[tauri::command]
async fn signal_unlink(signal: State<'_, Signal>) -> Result<(), String> {
    signal.unlink().await
}

#[tauri::command]
fn messenger_status(messenger: State<'_, Messenger>) -> MessengerStatus {
    messenger.status()
}

/// Opens Facebook's login page (Android), then reads Messenger with that session.
#[tauri::command]
async fn messenger_login(app: AppHandle, messenger: State<'_, Messenger>) -> Result<(), String> {
    // Log in again from scratch when the old session failed: otherwise the login page
    // finds the dead session's cookies still in the WebView and hands them straight back.
    // Read this before set_logging_in, which clears the error.
    let fresh = messenger.status().error.is_some();
    messenger.set_logging_in();
    match app.relay_phone().facebook_login(fresh).await {
        Ok(cookies) => messenger.login(cookies).await,
        Err(e) => {
            messenger.login_abandoned(&e.to_string());
            Err(e.to_string())
        }
    }
}

/// Reads Messenger with pasted facebook.com cookies (desktop, or as a fallback).
#[tauri::command]
async fn messenger_login_cookies(messenger: State<'_, Messenger>, cookies: String) -> Result<(), String> {
    messenger.login(cookies).await
}

#[tauri::command]
async fn messenger_logout(app: AppHandle, messenger: State<'_, Messenger>) -> Result<(), String> {
    messenger.logout().await?;
    let _ = app.relay_phone().facebook_forget().await;
    Ok(())
}

#[tauri::command]
fn messenger_log(messenger: State<'_, Messenger>) -> String {
    messenger.log_text()
}

#[tauri::command]
fn whatsapp_status(whatsapp: State<'_, WhatsApp>) -> WhatsAppStatus {
    whatsapp.status()
}

/// Starts linking to the WhatsApp account of this number: Relay shows a code to enter in
/// WhatsApp.
#[tauri::command]
fn whatsapp_link(whatsapp: State<'_, WhatsApp>, phone: String) -> Result<(), String> {
    whatsapp.link(phone)
}

#[tauri::command]
fn whatsapp_cancel_link(whatsapp: State<'_, WhatsApp>) -> Result<(), String> {
    whatsapp.cancel_link()
}

/// Removes Relay from WhatsApp's linked devices and forgets the messages it logged.
#[tauri::command]
async fn whatsapp_unlink(whatsapp: State<'_, WhatsApp>) -> Result<(), String> {
    whatsapp.unlink().await
}

#[tauri::command]
async fn list_sims(app: AppHandle) -> Result<serde_json::Value, String> {
    app.relay_phone().list_sims().await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn set_sms_sim(app: AppHandle, id: i32) -> Result<(), String> {
    app.relay_phone().set_sms_sim(id).await.map_err(|e| e.to_string())
}

/// The open check-ins and reminders, each with when it falls due, for the to-do notification.
#[tauri::command]
async fn set_agenda(app: AppHandle, items: serde_json::Value) -> Result<(), String> {
    app.relay_phone()
        .set_agenda(&items.to_string())
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn share_image(app: AppHandle, png_base64: String, file_name: String, text: String) -> Result<(), String> {
    app.relay_phone()
        .share_image(&png_base64, &file_name, &text)
        .await
        .map_err(|e| e.to_string())
}

/// Opens a Signal chat in Signal's own app (a 1:1 chat by its number; otherwise the app),
/// and counts it as read here.
#[tauri::command]
async fn open_signal_chat(app: AppHandle, state: State<'_, AppState>, thread_key: String) -> Result<(), String> {
    let phone = {
        let mut conn = lock_db(&state)?;
        signal_index::mark_thread_read(&mut conn, &thread_key)?;
        signal_index::phone_for_thread(&mut conn, &thread_key)?
    };
    app.relay_phone().open_signal(&phone).await.map_err(|e| e.to_string())
}

/// A page of a WhatsApp or Messenger chat, as seen in its notifications.
#[tauri::command]
async fn get_chat_thread(
    app: AppHandle,
    state: State<'_, AppState>,
    channel: String,
    thread_key: String,
    before: Option<i64>,
) -> Result<SmsThreadDto, String> {
    if channel == "whatsapp" && whatsapp_logged(&app, &state) {
        let mut conn = lock_db(&state)?;
        let (messages, has_more) = whatsapp_index::thread(&mut conn, &thread_key, before, SMS_THREAD_PAGE as i64)?;
        // Read-only: Relay logs WhatsApp and never sends.
        return Ok(SmsThreadDto { before, messages, has_more, can_reply: false });
    }
    if channel == "messenger" && messenger_logged(&app, &state) {
        let mut conn = lock_db(&state)?;
        let (messages, has_more) = messenger_index::thread(&mut conn, &thread_key, before, SMS_THREAD_PAGE as i64)?;
        return Ok(SmsThreadDto { before, messages, has_more, can_reply: false });
    }
    let thread = app
        .relay_phone()
        .chat_thread(&channel, &thread_key, before, SMS_THREAD_PAGE)
        .await
        .map_err(|e| e.to_string())?;
    Ok(SmsThreadDto {
        before,
        messages: thread
            .messages
            .into_iter()
            .map(|m| SmsMessageDto {
                id: m.id,
                address: m.address,
                direction: m.direction,
                status: m.status,
                at: m.at,
                body: m.body,
                read: m.read,
                images: m.images,
            })
            .collect(),
        has_more: thread.has_more,
        can_reply: thread.can_reply,
    })
}

#[tauri::command]
async fn mark_chat_read(
    app: AppHandle,
    state: State<'_, AppState>,
    channel: String,
    thread_key: String,
) -> Result<(), String> {
    if channel == "whatsapp" && whatsapp_logged(&app, &state) {
        let mut conn = lock_db(&state)?;
        return whatsapp_index::mark_chat_read(&mut conn, &thread_key).map(|_| ());
    }
    if channel == "messenger" && messenger_logged(&app, &state) {
        let mut conn = lock_db(&state)?;
        return messenger_index::mark_chat_read(&mut conn, &thread_key).map(|_| ());
    }
    app.relay_phone()
        .chat_mark_read(&channel, &thread_key)
        .await
        .map_err(|e| e.to_string())
}

/// Answers a WhatsApp or Messenger chat through its notification's Reply button.
#[tauri::command]
async fn send_chat(
    app: AppHandle,
    state: State<'_, AppState>,
    channel: String,
    thread_key: String,
    body: String,
) -> Result<(), String> {
    if channel == "whatsapp" && whatsapp_logged(&app, &state) {
        return Err("Relay only reads WhatsApp. Answer in WhatsApp.".into());
    }
    if channel == "messenger" && messenger_logged(&app, &state) {
        return Err("Relay only reads Messenger. Answer in Messenger.".into());
    }
    app.relay_phone()
        .chat_reply(&channel, &thread_key, &body)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn open_chat(
    app: AppHandle,
    state: State<'_, AppState>,
    channel: String,
    thread_key: String,
    phone: Option<String>,
    text: Option<String>,
) -> Result<(), String> {
    // A number given (a person's, from their page) opens the chat with that number.
    // A chat from the WhatsApp log opens by its number (Android has no notification of it).
    let phone = if let Some(phone) = phone.filter(|p| !p.trim().is_empty()) {
        phone
    } else if channel == "whatsapp" && whatsapp_logged(&app, &state) {
        let mut conn = lock_db(&state)?;
        whatsapp_index::mark_chat_read(&mut conn, &thread_key)?;
        // WhatsApp's numbers are international; the + keeps them from being read as local.
        let number = whatsapp_index::phone_for_chat(&mut conn, &thread_key)?;
        if number.is_empty() || number.starts_with('+') {
            number
        } else {
            format!("+{number}")
        }
    } else if channel == "messenger" && messenger_logged(&app, &state) {
        // A 1:1 chat from the Messenger log opens by the person's Facebook id.
        let mut conn = lock_db(&state)?;
        messenger_index::mark_chat_read(&mut conn, &thread_key)?;
        messenger_index::other_user_for(&mut conn, &thread_key)?
    } else {
        String::new()
    };
    app.relay_phone()
        .open_chat(&channel, &thread_key, &phone, text.as_deref().unwrap_or(""))
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn open_chat_access(app: AppHandle) -> Result<(), String> {
    app.relay_phone().open_chat_access().await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn open_app_info(app: AppHandle) -> Result<(), String> {
    app.relay_phone().open_app_info().await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn send_sms(app: AppHandle, to: String, body: String) -> Result<(), String> {
    app.relay_phone()
        .send_sms(&to, &body)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn request_default_sms(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<AppSnapshotDto, String> {
    app.relay_phone()
        .request_default_sms()
        .await
        .map_err(|e| e.to_string())?;
    sync_and_snapshot(&app, &state).await
}

#[tauri::command]
async fn open_default_apps_settings(app: AppHandle) -> Result<(), String> {
    app.relay_phone()
        .open_default_apps_settings()
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn take_launch_request(app: AppHandle) -> Result<Option<LaunchRequestDto>, String> {
    let request = app
        .relay_phone()
        .take_launch_request()
        .await
        .map_err(|e| e.to_string())?;
    Ok(request.map(|r| LaunchRequestDto {
        address: r.address,
        body: r.body,
        attachments: r.attachments,
    }))
}

#[tauri::command]
async fn send_mms(
    app: AppHandle,
    to: String,
    body: String,
    attachments: Vec<String>,
) -> Result<(), String> {
    app.relay_phone()
        .send_mms(&to, &body, attachments)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn pick_attachments(
    app: AppHandle,
) -> Result<tauri_plugin_relay_phone::models::AttachmentsResponse, String> {
    app.relay_phone()
        .pick_attachments()
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn discard_attachment(app: AppHandle, id: String) -> Result<(), String> {
    app.relay_phone()
        .discard_attachment(&id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn set_checkin(
    app: AppHandle,
    state: State<'_, AppState>,
    lookup_key: String,
    days: Option<i32>,
) -> Result<AppSnapshotDto, String> {
    {
        let mut conn = lock_db(&state)?;
        db::set_checkin(&mut conn, &lookup_key, days)?;
    }
    let perms = app.relay_phone().permissions().await.unwrap_or_default();
    let mut conn = lock_db(&state)?;
    db::load_snapshot(&mut conn, perms)
}

#[tauri::command]
async fn add_cadence_preset(
    app: AppHandle,
    state: State<'_, AppState>,
    days: i32,
) -> Result<AppSnapshotDto, String> {
    {
        let mut conn = lock_db(&state)?;
        db::add_cadence_preset(&mut conn, days)?;
    }
    let perms = app.relay_phone().permissions().await.unwrap_or_default();
    let mut conn = lock_db(&state)?;
    db::load_snapshot(&mut conn, perms)
}

#[tauri::command]
async fn remove_cadence_preset(
    app: AppHandle,
    state: State<'_, AppState>,
    days: i32,
) -> Result<AppSnapshotDto, String> {
    {
        let mut conn = lock_db(&state)?;
        db::remove_cadence_preset(&mut conn, days)?;
    }
    let perms = app.relay_phone().permissions().await.unwrap_or_default();
    let mut conn = lock_db(&state)?;
    db::load_snapshot(&mut conn, perms)
}

#[tauri::command]
async fn add_tag(
    app: AppHandle,
    state: State<'_, AppState>,
    lookup_key: String,
    tag: String,
) -> Result<AppSnapshotDto, String> {
    {
        let mut conn = lock_db(&state)?;
        db::add_tag(&mut conn, &lookup_key, &tag)?;
    }
    let perms = app.relay_phone().permissions().await.unwrap_or_default();
    let mut conn = lock_db(&state)?;
    db::load_snapshot(&mut conn, perms)
}

#[tauri::command]
async fn remove_tag(
    app: AppHandle,
    state: State<'_, AppState>,
    lookup_key: String,
    tag: String,
) -> Result<AppSnapshotDto, String> {
    {
        let mut conn = lock_db(&state)?;
        db::remove_tag(&mut conn, &lookup_key, &tag)?;
    }
    let perms = app.relay_phone().permissions().await.unwrap_or_default();
    let mut conn = lock_db(&state)?;
    db::load_snapshot(&mut conn, perms)
}

#[tauri::command]
async fn log_touchpoint(
    app: AppHandle,
    state: State<'_, AppState>,
    input: LogTouchpointInput,
) -> Result<AppSnapshotDto, String> {
    {
        let mut conn = lock_db(&state)?;
        db::log_touchpoint(&mut conn, &input)?;
    }
    let perms = app.relay_phone().permissions().await.unwrap_or_default();
    let mut conn = lock_db(&state)?;
    db::load_snapshot(&mut conn, perms)
}

#[tauri::command]
async fn create_reminder(
    app: AppHandle,
    state: State<'_, AppState>,
    input: CreateReminderInput,
) -> Result<AppSnapshotDto, String> {
    {
        let mut conn = lock_db(&state)?;
        db::create_reminder(&mut conn, &input)?;
    }
    let perms = app.relay_phone().permissions().await.unwrap_or_default();
    let mut conn = lock_db(&state)?;
    db::load_snapshot(&mut conn, perms)
}

#[tauri::command]
async fn update_reminder(
    app: AppHandle,
    state: State<'_, AppState>,
    input: UpdateReminderInput,
) -> Result<AppSnapshotDto, String> {
    {
        let mut conn = lock_db(&state)?;
        db::update_reminder(&mut conn, &input)?;
    }
    let perms = app.relay_phone().permissions().await.unwrap_or_default();
    let mut conn = lock_db(&state)?;
    db::load_snapshot(&mut conn, perms)
}

#[tauri::command]
async fn delete_reminder(
    app: AppHandle,
    state: State<'_, AppState>,
    id: i32,
) -> Result<AppSnapshotDto, String> {
    {
        let mut conn = lock_db(&state)?;
        db::delete_reminder(&mut conn, id)?;
    }
    let perms = app.relay_phone().permissions().await.unwrap_or_default();
    let mut conn = lock_db(&state)?;
    db::load_snapshot(&mut conn, perms)
}

#[tauri::command]
async fn toggle_reminder(
    app: AppHandle,
    state: State<'_, AppState>,
    id: i32,
) -> Result<AppSnapshotDto, String> {
    {
        let mut conn = lock_db(&state)?;
        db::toggle_reminder(&mut conn, id)?;
    }
    let perms = app.relay_phone().permissions().await.unwrap_or_default();
    let mut conn = lock_db(&state)?;
    db::load_snapshot(&mut conn, perms)
}

#[tauri::command]
async fn set_system_bars(app: AppHandle, dark: bool, color: String) -> Result<(), String> {
    app.relay_phone()
        .set_system_bars(dark, &color)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn open_contact(app: AppHandle, lookup_key: String) -> Result<(), String> {
    app.relay_phone()
        .open_contact(&lookup_key)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn open_sms(app: AppHandle, phone: String, body: String) -> Result<(), String> {
    app.relay_phone()
        .open_sms(&phone, &body)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn open_dialer(app: AppHandle, phone: String) -> Result<(), String> {
    app.relay_phone()
        .open_dialer(&phone)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn open_email(
    app: AppHandle,
    email: String,
    subject: Option<String>,
    body: Option<String>,
) -> Result<(), String> {
    app.relay_phone()
        .open_email(&email, subject.as_deref().unwrap_or(""), body.as_deref().unwrap_or(""))
        .await
        .map_err(|e| e.to_string())
}

/// The operator's model and phone, for real: OpenRouter, and this phone's call log and texts.
struct OperatorBackend {
    app: AppHandle,
    openrouter: agent::OpenRouter,
}

impl agent::Backend for OperatorBackend {
    async fn chat(&self, body: &serde_json::Value) -> Result<serde_json::Value, String> {
        self.openrouter.complete(body).await
    }

    /// Calls and texts with these numbers: when and which way, never what was written.
    async fn phone_events(&self, phones: Vec<String>) -> agent::PhoneEvents {
        const CALLS_KEPT: usize = 200;
        const TEXTS_READ: u32 = 500;
        let mut out = agent::PhoneEvents::default();
        if phones.is_empty() {
            return out;
        }
        let phone = self.app.relay_phone();
        if let Ok(calls) = phone.person_history(phones.clone()).await {
            if calls.len() >= CALLS_KEPT {
                out.truncated.push("calls");
            }
            out.events.extend(calls.into_iter().map(|e| agent::Event {
                channel: e.channel,
                direction: e.direction,
                at: e.at,
                duration_seconds: e.duration_seconds,
            }));
        }
        if let Ok(thread) = phone.sms_thread(phones, None, None, TEXTS_READ).await {
            if thread.has_more {
                out.truncated.push("sms");
            }
            out.events.extend(thread.messages.into_iter().map(|m| agent::Event {
                channel: "sms".into(),
                direction: m.direction,
                at: m.at,
                duration_seconds: 0,
            }));
        }
        out
    }
}

#[derive(serde::Serialize)]
struct OperatorSettings {
    /// An OpenRouter API key is stored (it is never sent back to the UI).
    configured: bool,
    model: String,
    /// What the operator has cost so far.
    usage: agent::Usage,
}

fn operator_settings_now(conn: &mut SqliteConnection) -> Result<OperatorSettings, String> {
    Ok(OperatorSettings {
        configured: db::get_setting(conn, agent::KEY_SETTING)?.is_some(),
        model: db::get_setting(conn, agent::MODEL_SETTING)?.unwrap_or_else(|| agent::DEFAULT_MODEL.into()),
        usage: agent::usage(conn, db::now_ms())?,
    })
}

/// The models the operator can use (they must call tools), with their prices.
#[tauri::command]
async fn operator_models() -> Result<Vec<agent::ModelInfo>, String> {
    agent::fetch_models().await
}

/// Starts the operator's cost count again from zero.
#[tauri::command]
async fn reset_operator_usage(state: State<'_, AppState>) -> Result<OperatorSettings, String> {
    let mut conn = lock_db(&state)?;
    agent::reset_usage(&mut conn)?;
    operator_settings_now(&mut conn)
}

#[tauri::command]
async fn operator_settings(state: State<'_, AppState>) -> Result<OperatorSettings, String> {
    operator_settings_now(&mut *lock_db(&state)?)
}

/// Stores the operator's API key and model; a field left out stays as it is, an empty
/// key removes the key and an empty model goes back to the default.
#[tauri::command]
async fn set_operator_settings(
    state: State<'_, AppState>,
    key: Option<String>,
    model: Option<String>,
) -> Result<OperatorSettings, String> {
    let mut conn = lock_db(&state)?;
    if let Some(key) = key {
        db::set_setting(&mut conn, agent::KEY_SETTING, key.trim())?;
    }
    if let Some(model) = model {
        db::set_setting(&mut conn, agent::MODEL_SETTING, model.trim())?;
    }
    operator_settings_now(&mut conn)
}

/// One line to the operator, in the conversation named or a new one. `now_ms` and
/// `offset_minutes` are the phone's clock and its offset from UTC, so "yesterday" and
/// "at 15" mean what they do where the user is.
#[tauri::command]
async fn operator_send(
    app: AppHandle,
    state: State<'_, AppState>,
    operator: State<'_, agent::Operator>,
    conversation_id: Option<i32>,
    text: String,
    now_ms: i64,
    offset_minutes: i64,
) -> Result<agent::Reply, String> {
    let text = text.trim();
    if text.is_empty() {
        return Err("Write something to the operator first.".into());
    }
    let (key, model) = {
        let mut conn = lock_db(&state)?;
        let settings = operator_settings_now(&mut conn)?;
        (db::get_setting(&mut conn, agent::KEY_SETTING)?, settings.model)
    };
    let key = key.ok_or("The operator needs an OpenRouter API key. Add one in Settings.")?;
    let backend = OperatorBackend { app, openrouter: agent::OpenRouter::new(key)? };
    let clock = agent::Clock { now_ms, offset_minutes };
    agent::converse(&backend, &operator, &state.conn, &model, clock, conversation_id, text).await
}

/// Writes one person's message of a mass text, with the operator's model and key.
#[tauri::command]
async fn draft_message(
    app: AppHandle,
    state: State<'_, AppState>,
    lookup_key: String,
    purpose: String,
    channel: String,
    now_ms: i64,
    offset_minutes: i64,
) -> Result<String, String> {
    let (key, model) = {
        let mut conn = lock_db(&state)?;
        let settings = operator_settings_now(&mut conn)?;
        (db::get_setting(&mut conn, agent::KEY_SETTING)?, settings.model)
    };
    let key = key.ok_or("Writing messages needs an OpenRouter API key. Add one in Settings → Operator.")?;
    let backend = OperatorBackend { app, openrouter: agent::OpenRouter::new(key)? };
    let clock = agent::Clock { now_ms, offset_minutes };
    drafts::draft(&backend, &state.conn, &model, clock, &lookup_key, &purpose, &channel).await
}

#[tauri::command]
async fn operator_undo(state: State<'_, AppState>, id: i32) -> Result<(), String> {
    agent::undo(&mut *lock_db(&state)?, id)
}

/// The saved conversations with the operator, the one last written in first.
#[tauri::command]
async fn operator_conversations(state: State<'_, AppState>) -> Result<Vec<agent::ConversationSummary>, String> {
    agent::conversations(&mut *lock_db(&state)?)
}

#[tauri::command]
async fn operator_conversation(state: State<'_, AppState>, id: i32) -> Result<agent::ConversationDto, String> {
    agent::conversation(&mut *lock_db(&state)?, id)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_relay_phone::init())
        .setup(|app| {
            let data_dir = app
                .path()
                .app_data_dir()
                .map_err(|e| format!("Failed to resolve app data dir: {e}"))?;
            let db_path = data_dir.join(db::FILE_NAME);
            let conn = db::open(&db_path)?;
            app.manage(AppState {
                conn: Mutex::new(conn),
            });
            app.manage(agent::Operator::default());
            app.manage(Signal::start(app.handle().clone(), data_dir.clone()));
            app.manage(WhatsApp::start(app.handle().clone(), data_dir.clone()));
            app.manage(Messenger::start(app.handle().clone(), data_dir));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            sync_and_load,
            load_snapshot,
            signal_status,
            signal_link,
            signal_cancel_link,
            signal_resume,
            signal_unlink,
            messenger_status,
            messenger_login,
            messenger_login_cookies,
            messenger_logout,
            messenger_log,
            whatsapp_status,
            whatsapp_link,
            whatsapp_cancel_link,
            whatsapp_unlink,
            open_signal_chat,
            get_chat_thread,
            mark_chat_read,
            send_chat,
            open_chat,
            open_chat_access,
            open_app_info,
            share_image,
            set_agenda,
            list_sims,
            set_conversation_category,
            dismiss_reply,
            set_sms_sim,
            request_permission,
            get_person_timeline,
            get_sms_thread,
            list_conversations,
            mark_sms_read,
            send_sms,
            send_mms,
            signal_discover,
            pick_attachments,
            discard_attachment,
            request_default_sms,
            open_default_apps_settings,
            take_launch_request,
            set_checkin,
            add_cadence_preset,
            remove_cadence_preset,
            add_tag,
            remove_tag,
            log_touchpoint,
            create_reminder,
            update_reminder,
            delete_reminder,
            toggle_reminder,
            open_contact,
            set_system_bars,
            open_sms,
            open_dialer,
            open_email,
            operator_settings,
            set_operator_settings,
            operator_models,
            reset_operator_usage,
            operator_send,
            draft_message,
            operator_undo,
            operator_conversations,
            operator_conversation,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Relay");
}
