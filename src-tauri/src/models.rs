use diesel::prelude::*;
use serde::{Deserialize, Serialize};

use crate::schema::{channels, contact_handles, contacts, messages};

#[derive(Debug, Clone, Queryable, Selectable)]
#[diesel(table_name = channels)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub struct ChannelRow {
    pub id: i32,
    pub kind: String,
    pub label: String,
    pub account_handle: String,
    pub status: String,
    #[allow(dead_code)]
    pub created_at: String,
}

#[derive(Debug, Insertable)]
#[diesel(table_name = channels)]
pub struct NewChannelRow<'a> {
    pub kind: &'a str,
    pub label: &'a str,
    pub account_handle: &'a str,
    pub status: &'a str,
}

#[derive(Debug, Clone, Queryable, Selectable)]
#[diesel(table_name = contacts)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub struct ContactRow {
    pub id: i32,
    pub display_name: String,
    pub notes: String,
    pub starred: i32,
    #[allow(dead_code)]
    pub created_at: String,
    #[allow(dead_code)]
    pub updated_at: String,
}

#[derive(Debug, Insertable)]
#[diesel(table_name = contacts)]
pub struct NewContactRow<'a> {
    pub display_name: &'a str,
    pub notes: &'a str,
}

#[derive(Debug, Clone, Queryable, Selectable)]
#[diesel(table_name = contact_handles)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub struct ContactHandleRow {
    pub id: i32,
    pub contact_id: i32,
    pub channel_kind: String,
    pub handle: String,
    pub is_primary: i32,
    #[allow(dead_code)]
    pub created_at: String,
}

#[derive(Debug, Insertable)]
#[diesel(table_name = contact_handles)]
pub struct NewContactHandleRow<'a> {
    pub contact_id: i32,
    pub channel_kind: &'a str,
    pub handle: &'a str,
    pub is_primary: i32,
}

#[derive(Debug, Clone, Queryable, Selectable)]
#[diesel(table_name = messages)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub struct MessageRow {
    pub id: i32,
    pub channel_id: i32,
    pub contact_id: Option<i32>,
    pub direction: String,
    pub body: String,
    pub read: i32,
    pub sent_at: String,
    #[allow(dead_code)]
    pub created_at: String,
}

#[derive(Debug, Insertable)]
#[diesel(table_name = messages)]
pub struct NewMessageRow<'a> {
    pub channel_id: i32,
    pub contact_id: Option<i32>,
    pub direction: &'a str,
    pub body: &'a str,
    pub read: i32,
}

// --- DTOs exchanged with the Elm frontend ---

#[derive(Debug, Clone, Serialize)]
pub struct ChannelDto {
    pub id: i32,
    pub kind: String,
    pub label: String,
    pub account_handle: String,
    pub status: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ContactHandleDto {
    pub id: i32,
    pub channel_kind: String,
    pub handle: String,
    pub is_primary: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ContactDto {
    pub id: i32,
    pub display_name: String,
    pub notes: String,
    pub starred: bool,
    pub handles: Vec<ContactHandleDto>,
}

#[derive(Debug, Clone, Serialize)]
pub struct MessageDto {
    pub id: i32,
    pub channel_id: i32,
    pub channel_kind: String,
    pub channel_label: String,
    pub contact_id: Option<i32>,
    pub contact_name: String,
    pub direction: String,
    pub body: String,
    pub read: bool,
    pub sent_at: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct OverviewDto {
    pub channels: Vec<ChannelDto>,
    pub contacts: Vec<ContactDto>,
    pub messages: Vec<MessageDto>,
}

#[derive(Debug, Deserialize)]
pub struct CreateContactInput {
    pub display_name: String,
    pub notes: String,
    pub channel_kind: String,
    pub handle: String,
}

#[derive(Debug, Deserialize)]
pub struct CreateChannelInput {
    pub kind: String,
    pub label: String,
    pub account_handle: String,
}
