//! Relay's own log of Messenger: every message (yours and theirs), chat names and the
//! names of the people in them, in relay.sqlite. The Messages tab, threads and touch
//! tracking read it; `messenger` fills it from the Facebook session.
//!
//! A chat is keyed by Messenger's thread id (decimal). A 1:1 chat's thread id is the
//! other person's Facebook id, for normal and encrypted chats alike. People are keyed by
//! their Facebook id.

use std::collections::HashMap;

use diesel::prelude::*;
use diesel::sql_types::{BigInt, Integer, Text};
use diesel::sqlite::SqliteConnection;

use crate::db::DbResult;
use crate::models::{ConversationDto, SmsMessageDto};
use crate::schema::{messenger_contacts, messenger_messages, messenger_threads, people};

fn err(e: impl std::fmt::Display) -> String {
    format!("Messenger index: {e}")
}

/// What a deleted message shows: that it was deleted, not what it said.
pub const DELETED: &str = "[Deleted]";

pub struct NewMessage<'a> {
    pub thread_key: &'a str,
    pub msg_id: &'a str,
    /// Who wrote it: their Facebook id ("" for you).
    pub sender_id: &'a str,
    pub outgoing: bool,
    /// Milliseconds since the epoch.
    pub sent_at: i64,
    pub body: &'a str,
}

/// Store a message once (Messenger names a message by thread and id). Returns whether
/// it was new.
pub fn insert_message(conn: &mut SqliteConnection, m: &NewMessage) -> DbResult<bool> {
    if m.thread_key.is_empty() || m.msg_id.is_empty() {
        return Ok(false);
    }
    let n = diesel::insert_into(messenger_messages::table)
        .values((
            messenger_messages::thread_key.eq(m.thread_key),
            messenger_messages::msg_id.eq(m.msg_id),
            messenger_messages::sender_id.eq(if m.outgoing { "" } else { m.sender_id }),
            messenger_messages::direction.eq(if m.outgoing { "outgoing" } else { "incoming" }),
            messenger_messages::sent_at.eq(m.sent_at),
            messenger_messages::body.eq(m.body),
            // Your own messages, from any of your devices, are read.
            messenger_messages::read.eq(if m.outgoing { 1 } else { 0 }),
        ))
        .on_conflict_do_nothing()
        .execute(conn)
        .map_err(err)?;
    if n > 0 {
        // Make sure the chat exists, so it lists even before its name is known.
        diesel::insert_into(messenger_threads::table)
            .values(messenger_threads::thread_key.eq(m.thread_key))
            .on_conflict_do_nothing()
            .execute(conn)
            .map_err(err)?;
    }
    Ok(n > 0)
}

/// The message was edited: its new text.
pub fn edit_message(conn: &mut SqliteConnection, msg_id: &str, body: &str) -> DbResult<bool> {
    let n = diesel::update(messenger_messages::table.filter(messenger_messages::msg_id.eq(msg_id)))
        .set(messenger_messages::body.eq(body))
        .execute(conn)
        .map_err(err)?;
    Ok(n > 0)
}

/// The message was unsent: it stays in the log as deleted, without its text.
pub fn delete_message(conn: &mut SqliteConnection, msg_id: &str) -> DbResult<bool> {
    edit_message(conn, msg_id, DELETED)
}

/// What's known about a chat. `None` keeps what's stored.
#[derive(Default, Debug, Clone, PartialEq)]
pub struct ThreadInfo {
    pub thread_key: String,
    pub title: Option<String>,
    pub is_group: Option<bool>,
    pub other_user_id: Option<String>,
    pub encrypted: Option<bool>,
}

/// Records a chat, updating only what `info` knows. An empty title doesn't erase a name.
pub fn upsert_thread(conn: &mut SqliteConnection, info: &ThreadInfo) -> DbResult<()> {
    let key = info.thread_key.as_str();
    if key.is_empty() {
        return Ok(());
    }
    diesel::insert_into(messenger_threads::table)
        .values(messenger_threads::thread_key.eq(key))
        .on_conflict_do_nothing()
        .execute(conn)
        .map_err(err)?;
    let target = messenger_threads::table.find(key);
    if let Some(title) = info.title.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
        diesel::update(target).set(messenger_threads::title.eq(title)).execute(conn).map_err(err)?;
    }
    if let Some(group) = info.is_group {
        diesel::update(target)
            .set(messenger_threads::is_group.eq(i32::from(group)))
            .execute(conn)
            .map_err(err)?;
    }
    if let Some(other) = info.other_user_id.as_deref().filter(|o| !o.is_empty()) {
        diesel::update(target).set(messenger_threads::other_user_id.eq(other)).execute(conn).map_err(err)?;
    }
    if let Some(encrypted) = info.encrypted {
        diesel::update(target)
            .set(messenger_threads::encrypted.eq(i32::from(encrypted)))
            .execute(conn)
            .map_err(err)?;
    }
    Ok(())
}

/// Remembers a person's name. An empty name doesn't erase a known one.
pub fn upsert_contact(conn: &mut SqliteConnection, user_id: &str, name: &str) -> DbResult<()> {
    let name = name.trim();
    if user_id.is_empty() || user_id == "0" {
        return Ok(());
    }
    diesel::insert_into(messenger_contacts::table)
        .values((messenger_contacts::user_id.eq(user_id), messenger_contacts::name.eq(name)))
        .on_conflict(messenger_contacts::user_id)
        .do_nothing()
        .execute(conn)
        .map_err(err)?;
    if !name.is_empty() {
        diesel::update(messenger_contacts::table.find(user_id))
            .set(messenger_contacts::name.eq(name))
            .execute(conn)
            .map_err(err)?;
    }
    Ok(())
}

pub fn contact_name(conn: &mut SqliteConnection, user_id: &str) -> DbResult<Option<String>> {
    let name: Option<String> = messenger_contacts::table
        .find(user_id)
        .select(messenger_contacts::name)
        .first(conn)
        .optional()
        .map_err(err)?;
    Ok(name.filter(|n| !n.trim().is_empty()))
}

pub fn mark_chat_read(conn: &mut SqliteConnection, key: &str) -> DbResult<bool> {
    let n = diesel::update(
        messenger_messages::table
            .filter(messenger_messages::thread_key.eq(key))
            .filter(messenger_messages::read.eq(0)),
    )
    .set(messenger_messages::read.eq(1))
    .execute(conn)
    .map_err(err)?;
    Ok(n > 0)
}

/// Messages up to `at` were read (in Messenger, on any of your devices).
pub fn mark_read_until(conn: &mut SqliteConnection, key: &str, at: i64) -> DbResult<bool> {
    let n = diesel::update(
        messenger_messages::table
            .filter(messenger_messages::thread_key.eq(key))
            .filter(messenger_messages::read.eq(0))
            .filter(messenger_messages::sent_at.le(at)),
    )
    .set(messenger_messages::read.eq(1))
    .execute(conn)
    .map_err(err)?;
    Ok(n > 0)
}

/// Forget everything Messenger (after logging out).
pub fn clear(conn: &mut SqliteConnection) -> DbResult<()> {
    conn.transaction::<_, diesel::result::Error, _>(|tx| {
        diesel::delete(messenger_messages::table).execute(tx)?;
        diesel::delete(messenger_threads::table).execute(tx)?;
        diesel::delete(messenger_contacts::table).execute(tx)?;
        Ok(())
    })
    .map_err(err)
}

/// Whether Relay holds any Messenger messages from the session (then they, not the
/// notification reader's copies, are what the Messages tab shows for Messenger).
pub fn has_messages(conn: &mut SqliteConnection) -> DbResult<bool> {
    let n: i64 = messenger_messages::table.count().get_result(conn).map_err(err)?;
    Ok(n > 0)
}

pub fn counts(conn: &mut SqliteConnection) -> DbResult<(i64, i64)> {
    let messages: i64 = messenger_messages::table.count().get_result(conn).map_err(err)?;
    let threads: i64 = messenger_messages::table
        .select(diesel::dsl::sql::<BigInt>("COUNT(DISTINCT thread_key)"))
        .first(conn)
        .map_err(err)?;
    Ok((threads, messages))
}

/// The other person's name in a 1:1 chat, as Messenger knows it.
fn name_sql() -> &'static str {
    "COALESCE(NULLIF((SELECT p.name FROM messenger_contacts p WHERE p.user_id =
        CASE WHEN t.other_user_id != '' THEN t.other_user_id ELSE t.thread_key END), ''), '')"
}

/// The latest message of each 1:1 chat, by the other person's name: (name, at). Relay
/// matches people by name, as Messenger knows nothing of phone numbers.
pub fn touches(conn: &mut SqliteConnection) -> DbResult<Vec<(String, i64)>> {
    #[derive(QueryableByName)]
    struct Row {
        #[diesel(sql_type = Text)]
        name: String,
        #[diesel(sql_type = BigInt)]
        at: i64,
    }
    let rows: Vec<Row> = diesel::sql_query(format!(
        "SELECT {} AS name, MAX(m.sent_at) AS at
           FROM messenger_threads t JOIN messenger_messages m ON m.thread_key = t.thread_key
          WHERE t.is_group = 0
          GROUP BY t.thread_key",
        name_sql()
    ))
    .load(conn)
    .map_err(err)?;
    Ok(rows.into_iter().filter(|r| !r.name.is_empty()).map(|r| (r.name, r.at)).collect())
}

/// Chats whose history Messenger keeps on its servers (not encrypted ones), the most
/// recently active first.
pub fn history_threads(conn: &mut SqliteConnection) -> DbResult<Vec<String>> {
    #[derive(QueryableByName)]
    struct Row {
        #[diesel(sql_type = Text)]
        key: String,
    }
    let rows: Vec<Row> = diesel::sql_query(
        "SELECT t.thread_key AS key
           FROM messenger_threads t LEFT JOIN messenger_messages m ON m.thread_key = t.thread_key
          WHERE t.encrypted = 0
          GROUP BY t.thread_key
          ORDER BY COALESCE(MAX(m.sent_at), 0) DESC",
    )
    .load(conn)
    .map_err(err)?;
    Ok(rows.into_iter().map(|r| r.key).collect())
}

/// When a chat's newest logged message was sent.
pub fn newest_at(conn: &mut SqliteConnection, key: &str) -> DbResult<Option<i64>> {
    messenger_messages::table
        .filter(messenger_messages::thread_key.eq(key))
        .select(diesel::dsl::max(messenger_messages::sent_at))
        .first::<Option<i64>>(conn)
        .map_err(err)
}

/// A chat's oldest logged message: (sent at, message id).
pub fn oldest_message(conn: &mut SqliteConnection, key: &str) -> DbResult<Option<(i64, String)>> {
    messenger_messages::table
        .filter(messenger_messages::thread_key.eq(key))
        .order((messenger_messages::sent_at.asc(), messenger_messages::id.asc()))
        .select((messenger_messages::sent_at, messenger_messages::msg_id))
        .first(conn)
        .optional()
        .map_err(err)
}

/// Relay's people by lower-cased name, when only one person has that name.
fn people_by_name(conn: &mut SqliteConnection) -> DbResult<HashMap<String, String>> {
    let mut seen: HashMap<String, Option<String>> = HashMap::new();
    for name in people::table.select(people::display_name).load::<String>(conn).map_err(err)? {
        let key = name.trim().to_lowercase();
        if key.is_empty() {
            continue;
        }
        seen.entry(key).and_modify(|v| *v = None).or_insert(Some(name));
    }
    Ok(seen.into_iter().filter_map(|(k, v)| v.map(|v| (k, v))).collect())
}

/// Latest message and unread count of every Messenger chat, newest first.
pub fn conversations(conn: &mut SqliteConnection, limit: i64) -> DbResult<Vec<ConversationDto>> {
    #[derive(QueryableByName)]
    struct Row {
        #[diesel(sql_type = Text)]
        thread_key: String,
        #[diesel(sql_type = Text)]
        title: String,
        #[diesel(sql_type = Text)]
        other_name: String,
        #[diesel(sql_type = Integer)]
        is_group: i32,
        #[diesel(sql_type = Text)]
        direction: String,
        #[diesel(sql_type = Text)]
        sender_name: String,
        #[diesel(sql_type = BigInt)]
        sent_at: i64,
        #[diesel(sql_type = Text)]
        body: String,
        #[diesel(sql_type = BigInt)]
        unread: i64,
    }
    let rows: Vec<Row> = diesel::sql_query(format!(
        "SELECT m.thread_key, COALESCE(t.title, '') AS title, {} AS other_name,
                COALESCE(t.is_group, 0) AS is_group, m.direction,
                COALESCE((SELECT c.name FROM messenger_contacts c WHERE c.user_id = m.sender_id), '') AS sender_name,
                m.sent_at, m.body,
                (SELECT COUNT(*) FROM messenger_messages u
                  WHERE u.thread_key = m.thread_key AND u.read = 0 AND u.direction = 'incoming') AS unread
           FROM messenger_messages m
           LEFT JOIN messenger_threads t ON t.thread_key = m.thread_key
          WHERE m.id = (SELECT x.id FROM messenger_messages x WHERE x.thread_key = m.thread_key
                         ORDER BY x.sent_at DESC, x.id DESC LIMIT 1)
          ORDER BY m.sent_at DESC
          LIMIT ?",
        name_sql()
    ))
    .bind::<BigInt, _>(limit)
    .load(conn)
    .map_err(err)?;
    let people = people_by_name(conn)?;
    Ok(rows
        .into_iter()
        .map(|r| {
            let is_group = r.is_group != 0;
            let snippet = if is_group && r.direction == "incoming" && !r.sender_name.is_empty() {
                format!("{}: {}", first_name(&r.sender_name), r.body)
            } else {
                r.body
            };
            ConversationDto {
                channel: "messenger".into(),
                thread_id: 0,
                category_key: format!("messenger:{}", r.thread_key),
                title: title_for(is_group, &r.title, &r.other_name, &people),
                thread_key: r.thread_key,
                address: String::new(),
                at: r.sent_at,
                status: if r.direction == "outgoing" { "sent" } else { "received" }.into(),
                direction: r.direction,
                snippet,
                unread: r.unread,
                category: crate::categories::PEOPLE.into(),
                is_group,
                reply_due_at: None,
            }
        })
        .collect())
}

fn first_name(name: &str) -> &str {
    name.split_whitespace().next().unwrap_or(name)
}

/// What to call a chat: a group's name; for a 1:1 chat the person in your contacts with
/// that name (as you wrote it), else Messenger's name for them.
fn title_for(is_group: bool, title: &str, other_name: &str, people: &HashMap<String, String>) -> String {
    let name = if !other_name.trim().is_empty() && !is_group { other_name } else { title };
    if !is_group {
        if let Some(person) = people.get(&name.trim().to_lowercase()) {
            return person.clone();
        }
    }
    if !name.trim().is_empty() {
        return name.to_string();
    }
    if is_group { "Messenger group" } else { "Messenger contact" }.into()
}

/// A page of a chat, oldest first, shaped like an SMS thread (in groups, `address` is
/// who wrote each message). `before`: only messages older than this.
pub fn thread(
    conn: &mut SqliteConnection,
    key: &str,
    before: Option<i64>,
    limit: i64,
) -> DbResult<(Vec<SmsMessageDto>, bool)> {
    let is_group: bool = messenger_threads::table
        .find(key)
        .select(messenger_threads::is_group)
        .first::<i32>(conn)
        .optional()
        .map_err(err)?
        .is_some_and(|g| g != 0);
    let mut query = messenger_messages::table
        .left_join(messenger_contacts::table.on(messenger_contacts::user_id.eq(messenger_messages::sender_id)))
        .filter(messenger_messages::thread_key.eq(key))
        .into_boxed();
    if let Some(before) = before {
        query = query.filter(messenger_messages::sent_at.lt(before));
    }
    let rows: Vec<(i32, Option<String>, String, i64, String, i32)> = query
        .order((messenger_messages::sent_at.desc(), messenger_messages::id.desc()))
        .limit(limit + 1)
        .select((
            messenger_messages::id,
            messenger_contacts::name.nullable(),
            messenger_messages::direction,
            messenger_messages::sent_at,
            messenger_messages::body,
            messenger_messages::read,
        ))
        .load(conn)
        .map_err(err)?;
    let has_more = rows.len() as i64 > limit;
    let mut messages: Vec<SmsMessageDto> = rows
        .into_iter()
        .take(limit as usize)
        .map(|(id, sender_name, direction, at, body, read)| SmsMessageDto {
            id: id as i64,
            address: if is_group { sender_name.unwrap_or_default() } else { String::new() },
            status: if direction == "outgoing" { "sent" } else { "received" }.into(),
            direction,
            at,
            body,
            read: read != 0,
            images: vec![],
        })
        .collect();
    messages.reverse();
    Ok((messages, has_more))
}

/// The other person's Facebook id in a 1:1 chat ("" for groups), to open the chat in
/// Messenger.
pub fn other_user_for(conn: &mut SqliteConnection, key: &str) -> DbResult<String> {
    let row: Option<(i32, String)> = messenger_threads::table
        .find(key)
        .select((messenger_threads::is_group, messenger_threads::other_user_id))
        .first(conn)
        .optional()
        .map_err(err)?;
    Ok(match row {
        Some((0, other)) if !other.is_empty() => other,
        Some((0, _)) => key.to_string(),
        _ => String::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db;
    use tauri_plugin_relay_phone::models::DeviceContact;

    fn msg<'a>(thread: &'a str, id: &'a str, sender: &'a str, outgoing: bool, at: i64, body: &'a str) -> NewMessage<'a> {
        NewMessage { thread_key: thread, msg_id: id, sender_id: sender, outgoing, sent_at: at, body }
    }

    #[test]
    fn history_walks_unencrypted_chats_newest_first() {
        let mut conn = db::open_in_memory().unwrap();
        for (key, encrypted) in [("1", Some(false)), ("2", Some(false)), ("3", Some(true)), ("4", None)] {
            upsert_thread(&mut conn, &ThreadInfo { thread_key: key.into(), is_group: Some(false), encrypted, ..Default::default() }).unwrap();
        }
        insert_message(&mut conn, &msg("1", "a", "1", false, 1_000, "old")).unwrap();
        insert_message(&mut conn, &msg("1", "b", "1", false, 3_000, "new")).unwrap();
        insert_message(&mut conn, &msg("2", "c", "2", false, 2_000, "mid")).unwrap();
        insert_message(&mut conn, &msg("3", "d", "3", false, 9_000, "secret")).unwrap();
        assert_eq!(history_threads(&mut conn).unwrap(), vec!["1", "2", "4"]);
        assert_eq!(oldest_message(&mut conn, "1").unwrap(), Some((1_000, "a".to_string())));
        assert_eq!(oldest_message(&mut conn, "4").unwrap(), None);
        assert_eq!(newest_at(&mut conn, "1").unwrap(), Some(3_000));
        assert_eq!(newest_at(&mut conn, "4").unwrap(), None);
    }

    #[test]
    fn logs_both_sides_names_chats_and_counts_touches() {
        let mut conn = db::open_in_memory().unwrap();
        let freja: DeviceContact = serde_json::from_value(serde_json::json!({
            "lookupKey": "freja", "name": "Freja Lund", "phones": [], "emails": []
        }))
        .unwrap();
        db::sync_device_data(&mut conn, &[freja], &[]).unwrap();

        // A 1:1 chat's thread id is the other person's id.
        upsert_contact(&mut conn, "100001", "freja lund").unwrap();
        upsert_thread(&mut conn, &ThreadInfo { thread_key: "100001".into(), is_group: Some(false), ..Default::default() }).unwrap();
        assert!(insert_message(&mut conn, &msg("100001", "mid.1", "100001", false, 1_000, "Coffee?")).unwrap());
        assert!(!insert_message(&mut conn, &msg("100001", "mid.1", "100001", false, 1_000, "Coffee?")).unwrap());
        assert!(insert_message(&mut conn, &msg("100001", "mid.2", "", true, 2_000, "Yes!")).unwrap());

        upsert_contact(&mut conn, "100002", "Otto Berg").unwrap();
        upsert_thread(&mut conn, &ThreadInfo {
            thread_key: "555".into(),
            title: Some("Climbing".into()),
            is_group: Some(true),
            ..Default::default()
        })
        .unwrap();
        assert!(insert_message(&mut conn, &msg("555", "mid.3", "100002", false, 3_000, "Saturday?")).unwrap());

        let list = conversations(&mut conn, 10).unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!((list[0].title.as_str(), list[0].snippet.as_str(), list[0].unread), ("Climbing", "Otto: Saturday?", 1));
        // Named as the person is in your contacts.
        assert_eq!((list[1].title.as_str(), list[1].snippet.as_str()), ("Freja Lund", "Yes!"));
        assert_eq!(list[1].category_key, "messenger:100001");

        let (page, more) = thread(&mut conn, "555", None, 10).unwrap();
        assert!(!more);
        assert_eq!((page[0].address.as_str(), page[0].body.as_str()), ("Otto Berg", "Saturday?"));
        let (page, _) = thread(&mut conn, "100001", None, 10).unwrap();
        assert_eq!(page.iter().map(|m| (m.direction.as_str(), m.body.as_str())).collect::<Vec<_>>(), vec![("incoming", "Coffee?"), ("outgoing", "Yes!")]);
        let (_, more) = thread(&mut conn, "100001", None, 1).unwrap();
        assert!(more);

        assert_eq!(touches(&mut conn).unwrap(), vec![("freja lund".to_string(), 2_000)]);
        assert_eq!(counts(&mut conn).unwrap(), (2, 3));

        assert!(mark_read_until(&mut conn, "555", 3_000).unwrap());
        assert_eq!(conversations(&mut conn, 10).unwrap()[0].unread, 0);

        assert!(edit_message(&mut conn, "mid.1", "Coffee at 9?").unwrap());
        assert!(delete_message(&mut conn, "mid.3").unwrap());
        assert_eq!(conversations(&mut conn, 10).unwrap()[0].snippet, format!("Otto: {DELETED}"));

        assert!(has_messages(&mut conn).unwrap());
        clear(&mut conn).unwrap();
        assert!(conversations(&mut conn, 10).unwrap().is_empty());
        assert!(!has_messages(&mut conn).unwrap());
    }

    #[test]
    fn names_fill_in_but_are_never_erased() {
        let mut conn = db::open_in_memory().unwrap();
        upsert_contact(&mut conn, "7", "Ada").unwrap();
        upsert_contact(&mut conn, "7", "").unwrap();
        assert_eq!(contact_name(&mut conn, "7").unwrap().as_deref(), Some("Ada"));
        upsert_thread(&mut conn, &ThreadInfo { thread_key: "9".into(), title: Some("Old".into()), ..Default::default() }).unwrap();
        upsert_thread(&mut conn, &ThreadInfo { thread_key: "9".into(), title: Some(" ".into()), encrypted: Some(true), ..Default::default() }).unwrap();
        insert_message(&mut conn, &msg("9", "a", "", true, 1, "x")).unwrap();
        assert_eq!(conversations(&mut conn, 1).unwrap()[0].title, "Old");
        // A chat whose name isn't known yet still lists.
        insert_message(&mut conn, &msg("10", "b", "8", false, 2, "hi")).unwrap();
        assert_eq!(conversations(&mut conn, 1).unwrap()[0].title, "Messenger contact");
    }
}
