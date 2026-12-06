use std::collections::HashMap;
use std::path::Path;

use diesel::connection::SimpleConnection;
use diesel::prelude::*;
use diesel::sqlite::SqliteConnection;
use diesel_migrations::{embed_migrations, EmbeddedMigrations, MigrationHarness};

use crate::models::{
    ChannelDto, ChannelRow, ContactDto, ContactHandleDto, ContactHandleRow, ContactRow,
    CreateChannelInput, CreateContactInput, MessageDto, MessageRow, NewChannelRow,
    NewContactHandleRow, NewContactRow, OverviewDto,
};
use crate::schema::{channels, contact_handles, contacts, messages};

pub const MIGRATIONS: EmbeddedMigrations = embed_migrations!("migrations");
pub const FILE_NAME: &str = "relay.sqlite";

pub type DbResult<T> = Result<T, String>;

fn err(e: impl std::fmt::Display) -> String {
    format!("Database: {e}")
}

/// Open (or create) the SQLite database and apply all embedded Diesel migrations.
pub fn open(path: &Path) -> DbResult<SqliteConnection> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(err)?;
    }
    let url = path.to_str().ok_or("Database path is not valid UTF-8")?;
    let mut conn = SqliteConnection::establish(url).map_err(err)?;
    conn.batch_execute(
        "PRAGMA foreign_keys = ON; PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL; PRAGMA busy_timeout = 5000;",
    )
    .map_err(err)?;
    conn.run_pending_migrations(MIGRATIONS).map_err(err)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(conn)
}

#[cfg(test)]
pub fn open_in_memory() -> DbResult<SqliteConnection> {
    let mut conn = SqliteConnection::establish(":memory:").map_err(err)?;
    conn.batch_execute("PRAGMA foreign_keys = ON;").map_err(err)?;
    conn.run_pending_migrations(MIGRATIONS).map_err(err)?;
    Ok(conn)
}

pub fn load_overview(conn: &mut SqliteConnection) -> DbResult<OverviewDto> {
    let channel_rows = channels::table
        .order(channels::id.asc())
        .select(ChannelRow::as_select())
        .load(conn)
        .map_err(err)?;

    let contact_rows = contacts::table
        .order((contacts::starred.desc(), contacts::display_name.asc()))
        .select(ContactRow::as_select())
        .load(conn)
        .map_err(err)?;

    let handle_rows = contact_handles::table
        .order((contact_handles::is_primary.desc(), contact_handles::id.asc()))
        .select(ContactHandleRow::as_select())
        .load(conn)
        .map_err(err)?;

    let message_rows = messages::table
        .order(messages::sent_at.desc())
        .limit(200)
        .select(MessageRow::as_select())
        .load(conn)
        .map_err(err)?;

    let mut handles_by_contact: HashMap<i32, Vec<ContactHandleDto>> = HashMap::new();
    for h in handle_rows {
        handles_by_contact
            .entry(h.contact_id)
            .or_default()
            .push(ContactHandleDto {
                id: h.id,
                channel_kind: h.channel_kind,
                handle: h.handle,
                is_primary: h.is_primary != 0,
            });
    }

    let channel_map: HashMap<i32, &ChannelRow> = channel_rows.iter().map(|c| (c.id, c)).collect();
    let contact_map: HashMap<i32, &ContactRow> = contact_rows.iter().map(|c| (c.id, c)).collect();

    let channel_dtos = channel_rows
        .iter()
        .map(|c| ChannelDto {
            id: c.id,
            kind: c.kind.clone(),
            label: c.label.clone(),
            account_handle: c.account_handle.clone(),
            status: c.status.clone(),
        })
        .collect();

    let contact_dtos = contact_rows
        .iter()
        .map(|c| ContactDto {
            id: c.id,
            display_name: c.display_name.clone(),
            notes: c.notes.clone(),
            starred: c.starred != 0,
            handles: handles_by_contact.remove(&c.id).unwrap_or_default(),
        })
        .collect();

    let message_dtos = message_rows
        .into_iter()
        .map(|m| {
            let (channel_kind, channel_label) = channel_map
                .get(&m.channel_id)
                .map(|c| (c.kind.clone(), c.label.clone()))
                .unwrap_or_else(|| ("unknown".to_string(), "Unknown".to_string()));
            let contact_name = m
                .contact_id
                .and_then(|cid| contact_map.get(&cid))
                .map(|c| c.display_name.clone())
                .unwrap_or_else(|| "Unknown".to_string());
            MessageDto {
                id: m.id,
                channel_id: m.channel_id,
                channel_kind,
                channel_label,
                contact_id: m.contact_id,
                contact_name,
                direction: m.direction,
                body: m.body,
                read: m.read != 0,
                sent_at: m.sent_at,
            }
        })
        .collect();

    Ok(OverviewDto {
        channels: channel_dtos,
        contacts: contact_dtos,
        messages: message_dtos,
    })
}

pub fn create_contact(
    conn: &mut SqliteConnection,
    input: &CreateContactInput,
) -> DbResult<OverviewDto> {
    let display_name = input.display_name.trim();
    if display_name.is_empty() {
        return Err("Contact display name cannot be empty.".into());
    }

    conn.transaction::<_, diesel::result::Error, _>(|tx| {
        let inserted: ContactRow = diesel::insert_into(contacts::table)
            .values(NewContactRow {
                display_name,
                notes: input.notes.trim(),
            })
            .returning(ContactRow::as_returning())
            .get_result(tx)?;

        let handle = input.handle.trim();
        if !handle.is_empty() {
            diesel::insert_into(contact_handles::table)
                .values(NewContactHandleRow {
                    contact_id: inserted.id,
                    channel_kind: input.channel_kind.trim(),
                    handle,
                    is_primary: 1,
                })
                .execute(tx)?;
        }

        Ok(())
    })
    .map_err(err)?;

    load_overview(conn)
}

pub fn toggle_contact_star(
    conn: &mut SqliteConnection,
    contact_id: i32,
) -> DbResult<OverviewDto> {
    let current: i32 = contacts::table
        .find(contact_id)
        .select(contacts::starred)
        .first(conn)
        .map_err(err)?;

    let next = if current == 0 { 1 } else { 0 };
    diesel::update(contacts::table.find(contact_id))
        .set(contacts::starred.eq(next))
        .execute(conn)
        .map_err(err)?;

    load_overview(conn)
}

pub fn create_channel(
    conn: &mut SqliteConnection,
    input: &CreateChannelInput,
) -> DbResult<OverviewDto> {
    let label = input.label.trim();
    let account_handle = input.account_handle.trim();
    if label.is_empty() || account_handle.is_empty() {
        return Err("Channel label and account handle are required.".into());
    }

    diesel::insert_into(channels::table)
        .values(NewChannelRow {
            kind: input.kind.trim(),
            label,
            account_handle,
            status: "ready",
        })
        .execute(conn)
        .map_err(err)?;

    load_overview(conn)
}

pub fn mark_message_read(conn: &mut SqliteConnection, message_id: i32) -> DbResult<OverviewDto> {
    diesel::update(messages::table.find(message_id))
        .set(messages::read.eq(1))
        .execute(conn)
        .map_err(err)?;

    load_overview(conn)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::NewMessageRow;

    #[test]
    fn migrations_and_crud_work() {
        let mut conn = open_in_memory().expect("open in-memory db");

        let overview = create_channel(
            &mut conn,
            &CreateChannelInput {
                kind: "email".into(),
                label: "Personal".into(),
                account_handle: "mads@example.dk".into(),
            },
        )
        .expect("create channel");
        assert_eq!(overview.channels.len(), 1);
        let channel_id = overview.channels[0].id;

        let overview = create_contact(
            &mut conn,
            &CreateContactInput {
                display_name: "Ada Lovelace".into(),
                notes: "Mathematician".into(),
                channel_kind: "email".into(),
                handle: "ada@example.org".into(),
            },
        )
        .expect("create contact");
        assert_eq!(overview.contacts.len(), 1);
        assert_eq!(overview.contacts[0].handles.len(), 1);
        assert!(!overview.contacts[0].starred);
        let contact_id = overview.contacts[0].id;

        let overview = toggle_contact_star(&mut conn, contact_id).expect("star contact");
        assert!(overview.contacts[0].starred);

        diesel::insert_into(messages::table)
            .values(NewMessageRow {
                channel_id,
                contact_id: Some(contact_id),
                direction: "inbound",
                body: "Hello from Relay",
                read: 0,
            })
            .execute(&mut conn)
            .expect("insert message");

        let overview = load_overview(&mut conn).expect("load overview");
        assert_eq!(overview.messages.len(), 1);
        assert!(!overview.messages[0].read);
        assert_eq!(overview.messages[0].contact_name, "Ada Lovelace");

        let overview = mark_message_read(&mut conn, overview.messages[0].id).expect("mark read");
        assert!(overview.messages[0].read);
    }
}
