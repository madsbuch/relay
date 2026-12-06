mod db;
mod models;
mod schema;

use std::sync::Mutex;

use diesel::sqlite::SqliteConnection;
use tauri::{Manager, State};

use crate::models::{CreateChannelInput, CreateContactInput, OverviewDto};

struct AppState {
    conn: Mutex<SqliteConnection>,
}

fn lock_db<'a>(state: &'a State<'a, AppState>) -> Result<std::sync::MutexGuard<'a, SqliteConnection>, String> {
    state
        .conn
        .lock()
        .map_err(|_| "Database lock poisoned".to_string())
}

#[tauri::command]
fn list_overview(state: State<'_, AppState>) -> Result<OverviewDto, String> {
    let mut conn = lock_db(&state)?;
    db::load_overview(&mut conn)
}

#[tauri::command]
fn create_contact(
    state: State<'_, AppState>,
    input: CreateContactInput,
) -> Result<OverviewDto, String> {
    let mut conn = lock_db(&state)?;
    db::create_contact(&mut conn, &input)
}

#[tauri::command]
fn toggle_contact_star(
    state: State<'_, AppState>,
    contact_id: i32,
) -> Result<OverviewDto, String> {
    let mut conn = lock_db(&state)?;
    db::toggle_contact_star(&mut conn, contact_id)
}

#[tauri::command]
fn create_channel(
    state: State<'_, AppState>,
    input: CreateChannelInput,
) -> Result<OverviewDto, String> {
    let mut conn = lock_db(&state)?;
    db::create_channel(&mut conn, &input)
}

#[tauri::command]
fn mark_message_read(
    state: State<'_, AppState>,
    message_id: i32,
) -> Result<OverviewDto, String> {
    let mut conn = lock_db(&state)?;
    db::mark_message_read(&mut conn, message_id)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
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
            list_overview,
            create_contact,
            toggle_contact_star,
            create_channel,
            mark_message_read,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Relay");
}
