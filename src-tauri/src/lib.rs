mod db;
mod models;
mod schema;

use std::sync::Mutex;

use diesel::sqlite::SqliteConnection;
use tauri::{AppHandle, Manager, State};
use tauri_plugin_relay_phone::RelayPhoneExt;

use crate::models::{
    AppSnapshotDto, CreateReminderInput, LogTouchpointInput, SmsMessageDto, SmsThreadDto,
    TimelineEventDto,
};

/// How many SMS messages the in-app thread reader loads per page.
const SMS_THREAD_PAGE: u32 = 150;

struct AppState {
    conn: Mutex<SqliteConnection>,
}

fn lock_db<'a>(
    state: &'a State<'a, AppState>,
) -> Result<std::sync::MutexGuard<'a, SqliteConnection>, String> {
    state
        .conn
        .lock()
        .map_err(|_| "Database lock poisoned".to_string())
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

    let mut conn = lock_db(state)?;
    if !contacts.is_empty() {
        db::sync_device_data(&mut conn, &contacts, &touches)?;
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

#[tauri::command]
async fn get_sms_thread(
    app: AppHandle,
    state: State<'_, AppState>,
    lookup_key: String,
    before: Option<i64>,
) -> Result<SmsThreadDto, String> {
    let phones = {
        let mut conn = lock_db(&state)?;
        db::phones_for_person(&mut conn, &lookup_key)?
    };
    let thread = app
        .relay_phone()
        .sms_thread(phones, before, SMS_THREAD_PAGE)
        .await
        .map_err(|e| e.to_string())?;
    Ok(SmsThreadDto {
        lookup_key,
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
            })
            .collect(),
        has_more: thread.has_more,
    })
}

#[tauri::command]
async fn toggle_star(
    app: AppHandle,
    state: State<'_, AppState>,
    lookup_key: String,
) -> Result<AppSnapshotDto, String> {
    {
        let mut conn = lock_db(&state)?;
        db::toggle_star(&mut conn, &lookup_key)?;
    }
    let perms = app.relay_phone().permissions().await.unwrap_or_default();
    let mut conn = lock_db(&state)?;
    db::load_snapshot(&mut conn, perms)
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
async fn save_note(
    app: AppHandle,
    state: State<'_, AppState>,
    lookup_key: String,
    note: String,
) -> Result<AppSnapshotDto, String> {
    {
        let mut conn = lock_db(&state)?;
        db::save_note(&mut conn, &lookup_key, &note)?;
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
async fn open_email(app: AppHandle, email: String) -> Result<(), String> {
    app.relay_phone()
        .open_email(&email)
        .await
        .map_err(|e| e.to_string())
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
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            sync_and_load,
            request_permission,
            get_person_timeline,
            get_sms_thread,
            toggle_star,
            set_checkin,
            add_cadence_preset,
            remove_cadence_preset,
            save_note,
            add_tag,
            remove_tag,
            log_touchpoint,
            create_reminder,
            toggle_reminder,
            open_contact,
            set_system_bars,
            open_sms,
            open_dialer,
            open_email,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Relay");
}
