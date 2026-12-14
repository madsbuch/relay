use diesel::prelude::*;
use serde::{Deserialize, Serialize};
use tauri_plugin_relay_phone::models::{Attachment, PermissionStatus};

use crate::schema::{people, person_tags, reminders, tags, touchpoints};

#[derive(Debug, Clone, Queryable, Selectable)]
#[diesel(table_name = people)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub struct PersonRow {
    pub lookup_key: String,
    pub display_name: String,
    #[allow(dead_code)]
    pub given_name: Option<String>,
    #[allow(dead_code)]
    pub family_name: Option<String>,
    pub company: Option<String>,
    pub job_title: Option<String>,
    pub phones_json: String,
    pub emails_json: String,
    pub device_note: String,
    pub personal_note: String,
    pub checkin_days: Option<i32>,
    pub last_touch_at: Option<i64>,
    pub last_touch_channel: Option<String>,
    #[allow(dead_code)]
    pub updated_at: String,
}

#[derive(Debug, Insertable)]
#[diesel(table_name = people)]
pub struct NewPersonRow<'a> {
    pub lookup_key: &'a str,
    pub display_name: &'a str,
    pub given_name: Option<&'a str>,
    pub family_name: Option<&'a str>,
    pub company: Option<&'a str>,
    pub job_title: Option<&'a str>,
    pub phones_json: &'a str,
    pub emails_json: &'a str,
    pub device_note: &'a str,
    pub last_touch_at: Option<i64>,
    pub last_touch_channel: Option<&'a str>,
}

#[derive(Debug, Clone, Queryable, Selectable)]
#[diesel(table_name = tags)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub struct TagRow {
    pub id: i32,
    pub name: String,
}

#[derive(Debug, Insertable)]
#[diesel(table_name = tags)]
pub struct NewTagRow<'a> {
    pub name: &'a str,
}

#[derive(Debug, Clone, Queryable, Selectable, Insertable)]
#[diesel(table_name = person_tags)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub struct PersonTagRow {
    pub lookup_key: String,
    pub tag_id: i32,
}

#[derive(Debug, Clone, Queryable, Selectable)]
#[diesel(table_name = touchpoints)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub struct TouchpointRow {
    pub id: i32,
    #[allow(dead_code)]
    pub lookup_key: String,
    pub kind: String,
    pub body: String,
    pub at: i64,
    #[allow(dead_code)]
    pub created_at: String,
}

#[derive(Debug, Insertable)]
#[diesel(table_name = touchpoints)]
pub struct NewTouchpointRow<'a> {
    pub lookup_key: &'a str,
    pub kind: &'a str,
    pub body: &'a str,
    pub at: i64,
}

#[derive(Debug, Clone, Queryable, Selectable)]
#[diesel(table_name = reminders)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub struct ReminderRow {
    pub id: i32,
    pub lookup_key: Option<String>,
    pub title: String,
    pub due_at: String,
    pub completed: i32,
    #[allow(dead_code)]
    pub created_at: String,
}

#[derive(Debug, Insertable)]
#[diesel(table_name = reminders)]
pub struct NewReminderRow<'a> {
    pub lookup_key: Option<&'a str>,
    pub title: &'a str,
    pub due_at: &'a str,
}

// --- DTOs exchanged with Elm ---

#[derive(Debug, Clone, Serialize)]
pub struct PersonSummaryDto {
    pub lookup_key: String,
    pub display_name: String,
    pub company: String,
    pub job_title: String,
    pub phones: Vec<String>,
    pub emails: Vec<String>,
    pub device_note: String,
    pub personal_note: String,
    pub checkin_days: Option<i32>,
    pub last_touch_at: Option<i64>,
    pub last_touch_channel: String,
    pub tags: Vec<String>,
    /// Their 1:1 Signal chat, when their number is on Signal.
    pub signal_thread: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ReminderDto {
    pub id: i32,
    pub lookup_key: Option<String>,
    pub person_name: String,
    pub title: String,
    pub due_at: String,
    pub completed: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct AppSnapshotDto {
    pub permissions: PermissionStatus,
    pub people: Vec<PersonSummaryDto>,
    pub tags: Vec<String>,
    pub reminders: Vec<ReminderDto>,
    /// Check-in cadence choices offered on a person, in days, ascending.
    pub cadence_presets: Vec<i32>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TimelineEventDto {
    pub id: String,
    pub channel: String,
    pub kind: String,
    pub direction: String,
    pub at: i64,
    pub body: String,
    pub duration_seconds: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct SmsMessageDto {
    pub id: i64,
    pub address: String,
    pub direction: String,
    pub status: String,
    pub at: i64,
    pub body: String,
    pub read: bool,
    /// Pictures in a picture message (MMS), as data URLs.
    pub images: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ConversationDto {
    /// "sms", "signal", "whatsapp" or "messenger".
    pub channel: String,
    /// Android's SMS thread id (0 for Signal).
    pub thread_id: i64,
    /// Signal's, WhatsApp's or Messenger's thread key ("" for SMS).
    pub thread_key: String,
    /// Signal's name for the chat ("" for SMS, which the UI names from contacts).
    pub title: String,
    pub address: String,
    pub at: i64,
    pub direction: String,
    pub status: String,
    pub snippet: String,
    pub unread: i64,
    /// "people" or "other" (one-time codes, shops, deliveries): see `categories`.
    pub category: String,
    /// Names the conversation when it's moved between People and Other.
    pub category_key: String,
    /// More than one other person: a group text, or a Signal, WhatsApp or Messenger group.
    pub is_group: bool,
    /// When it falls due as waiting on your reply (ms), if it does: see `replies`.
    pub reply_due_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct LaunchRequestDto {
    pub address: String,
    pub body: String,
    pub attachments: Vec<Attachment>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SmsThreadDto {
    /// Echoes the paging cursor so the UI knows whether to replace or prepend.
    pub before: Option<i64>,
    /// Oldest first.
    pub messages: Vec<SmsMessageDto>,
    pub has_more: bool,
    /// Relay can answer here (WhatsApp and Messenger only while the chat's notification shows).
    pub can_reply: bool,
}

#[derive(Debug, Deserialize)]
pub struct LogTouchpointInput {
    pub lookup_key: String,
    pub kind: String,
    pub body: String,
    /// When it happened (ms since the epoch); now when absent. Never later than now.
    #[serde(default)]
    pub at: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct CreateReminderInput {
    pub lookup_key: Option<String>,
    pub title: String,
    pub due_at: String,
}

#[derive(Debug, Deserialize)]
pub struct UpdateReminderInput {
    pub id: i32,
    pub title: String,
    pub due_at: String,
}
