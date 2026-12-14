//! Relay's own index of WhatsApp: every message (yours and theirs), chat names and the
//! numbers behind WhatsApp's hidden ids, in relay.sqlite. The Messages tab, threads and
//! touch tracking read it. whatsapp-rust keeps the protocol state in whatsapp.sqlite.
//!
//! A chat's key is its WhatsApp id without device: "<number>@s.whatsapp.net" for a 1:1
//! chat, "<id>@g.us" for a group. WhatsApp sometimes names a person by a hidden id
//! ("<lid>@lid") instead of their number; such a chat is keyed by that id until the
//! number is known, then merged into the chat with the number ([`learn_lid`]).

use std::collections::HashMap;

use diesel::prelude::*;
use diesel::sql_types::{BigInt, Integer, Text};
use diesel::sqlite::SqliteConnection;

use crate::db::{phone_suffix, DbResult};
use crate::models::{ConversationDto, SmsMessageDto};
use crate::schema::{people, whatsapp_chats, whatsapp_lids, whatsapp_messages};

fn err(e: impl std::fmt::Display) -> String {
    format!("WhatsApp index: {e}")
}

pub const PN_SERVER: &str = "s.whatsapp.net";
pub const LID_SERVER: &str = "lid";
pub const GROUP_SERVER: &str = "g.us";

/// What a deleted message shows: that it was deleted, not what it said.
pub const DELETED: &str = "[Deleted]";

/// The key of a 1:1 chat with this number (digits, with or without "+").
pub fn number_key(number: &str) -> String {
    let digits: String = number.chars().filter(|c| c.is_ascii_digit()).collect();
    format!("{digits}@{PN_SERVER}")
}

/// The number of a 1:1 chat keyed by number, as "+digits".
pub fn number_of_key(key: &str) -> Option<String> {
    let digits = key.strip_suffix(&format!("@{PN_SERVER}"))?;
    (!digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit())).then(|| format!("+{digits}"))
}

pub fn is_group_key(key: &str) -> bool {
    key.ends_with(&format!("@{GROUP_SERVER}"))
}

pub struct NewMessage<'a> {
    pub chat_key: &'a str,
    pub msg_id: &'a str,
    /// Who wrote it: their WhatsApp id ("" for you).
    pub sender_key: &'a str,
    pub sender_name: &'a str,
    pub outgoing: bool,
    pub sent_at: i64,
    pub body: &'a str,
}

/// Store a message once (WhatsApp names a message by chat and id). Returns whether it
/// was new.
pub fn insert_message(conn: &mut SqliteConnection, m: &NewMessage) -> DbResult<bool> {
    let n = diesel::insert_into(whatsapp_messages::table)
        .values((
            whatsapp_messages::chat_key.eq(m.chat_key),
            whatsapp_messages::msg_id.eq(m.msg_id),
            whatsapp_messages::sender_key.eq(if m.outgoing { "" } else { m.sender_key }),
            whatsapp_messages::sender_name.eq(if m.outgoing { "" } else { m.sender_name }),
            whatsapp_messages::direction.eq(if m.outgoing { "outgoing" } else { "incoming" }),
            whatsapp_messages::sent_at.eq(m.sent_at),
            whatsapp_messages::body.eq(m.body),
            // Your own messages, from any of your devices, are read.
            whatsapp_messages::read.eq(if m.outgoing { 1 } else { 0 }),
        ))
        .on_conflict_do_nothing()
        .execute(conn)
        .map_err(err)?;
    Ok(n > 0)
}

/// The message was edited: its new text. Message ids are unique enough that the chat
/// isn't needed (it may have been keyed differently when the message arrived).
pub fn edit_message(conn: &mut SqliteConnection, msg_id: &str, body: &str) -> DbResult<bool> {
    let n = diesel::update(whatsapp_messages::table.filter(whatsapp_messages::msg_id.eq(msg_id)))
        .set(whatsapp_messages::body.eq(body))
        .execute(conn)
        .map_err(err)?;
    Ok(n > 0)
}

/// The message was deleted for everyone: it stays in the log as deleted, without its text.
pub fn delete_message(conn: &mut SqliteConnection, msg_id: &str) -> DbResult<bool> {
    edit_message(conn, msg_id, DELETED)
}

/// Records a chat, keeping what's known: `title` replaces the name only when `strong`
/// (a group's subject, a contact's name) or when the chat has none yet (a push name).
pub fn upsert_chat(
    conn: &mut SqliteConnection,
    key: &str,
    title: &str,
    strong: bool,
    phone: Option<&str>,
) -> DbResult<()> {
    let title = title.trim();
    diesel::insert_into(whatsapp_chats::table)
        .values((
            whatsapp_chats::chat_key.eq(key),
            whatsapp_chats::title.eq(title),
            whatsapp_chats::phone.eq(phone.unwrap_or("")),
            whatsapp_chats::is_group.eq(if is_group_key(key) { 1 } else { 0 }),
        ))
        .on_conflict_do_nothing()
        .execute(conn)
        .map_err(err)?;
    if !title.is_empty() {
        let target = whatsapp_chats::table.find(key);
        let renamed = if strong {
            diesel::update(target).set(whatsapp_chats::title.eq(title)).execute(conn)
        } else {
            diesel::update(target.filter(whatsapp_chats::title.eq("")))
                .set(whatsapp_chats::title.eq(title))
                .execute(conn)
        };
        renamed.map_err(err)?;
    }
    if let Some(phone) = phone.filter(|p| !p.is_empty()) {
        diesel::update(whatsapp_chats::table.find(key))
            .set(whatsapp_chats::phone.eq(phone))
            .execute(conn)
            .map_err(err)?;
    }
    Ok(())
}

pub fn has_chat_title(conn: &mut SqliteConnection, key: &str) -> DbResult<bool> {
    let title: Option<String> = whatsapp_chats::table
        .find(key)
        .select(whatsapp_chats::title)
        .first(conn)
        .optional()
        .map_err(err)?;
    Ok(title.is_some_and(|t| !t.trim().is_empty()))
}

/// The number (digits) behind a hidden id, if WhatsApp has revealed it.
pub fn number_for_lid(conn: &mut SqliteConnection, lid: &str) -> DbResult<Option<String>> {
    whatsapp_lids::table
        .find(lid)
        .select(whatsapp_lids::phone)
        .first(conn)
        .optional()
        .map_err(err)
}

/// WhatsApp revealed the number (digits) behind a hidden id: remember it, and move the
/// chat kept under the hidden id into the chat with the number. Returns whether a chat
/// moved.
pub fn learn_lid(conn: &mut SqliteConnection, lid: &str, number: &str) -> DbResult<bool> {
    let number: String = number.chars().filter(|c| c.is_ascii_digit()).collect();
    if lid.is_empty() || number.is_empty() {
        return Ok(false);
    }
    let from = format!("{lid}@{LID_SERVER}");
    let to = number_key(&number);
    conn.transaction::<_, diesel::result::Error, _>(|tx| {
        diesel::replace_into(whatsapp_lids::table)
            .values((whatsapp_lids::lid.eq(lid), whatsapp_lids::phone.eq(&number)))
            .execute(tx)?;
        let old: Option<(String, i32)> = whatsapp_chats::table
            .find(&from)
            .select((whatsapp_chats::title, whatsapp_chats::is_group))
            .first(tx)
            .optional()?;
        let Some((title, _)) = old else { return Ok(false) };
        // Messages already under the number win; the rest move.
        diesel::sql_query("UPDATE OR IGNORE whatsapp_messages SET chat_key = ? WHERE chat_key = ?")
            .bind::<Text, _>(&to)
            .bind::<Text, _>(&from)
            .execute(tx)?;
        diesel::delete(whatsapp_messages::table.filter(whatsapp_messages::chat_key.eq(&from))).execute(tx)?;
        diesel::delete(whatsapp_chats::table.find(&from)).execute(tx)?;
        diesel::insert_into(whatsapp_chats::table)
            .values((
                whatsapp_chats::chat_key.eq(&to),
                whatsapp_chats::title.eq(&title),
                whatsapp_chats::phone.eq(format!("+{number}")),
                whatsapp_chats::is_group.eq(0),
            ))
            .on_conflict(whatsapp_chats::chat_key)
            .do_update()
            .set(whatsapp_chats::phone.eq(format!("+{number}")))
            .execute(tx)?;
        if !title.trim().is_empty() {
            diesel::update(whatsapp_chats::table.find(&to).filter(whatsapp_chats::title.eq("")))
                .set(whatsapp_chats::title.eq(&title))
                .execute(tx)?;
        }
        Ok(true)
    })
    .map_err(err)
}

pub fn mark_chat_read(conn: &mut SqliteConnection, key: &str) -> DbResult<bool> {
    let n = diesel::update(
        whatsapp_messages::table
            .filter(whatsapp_messages::chat_key.eq(key))
            .filter(whatsapp_messages::read.eq(0)),
    )
    .set(whatsapp_messages::read.eq(1))
    .execute(conn)
    .map_err(err)?;
    Ok(n > 0)
}

/// You read the chat on another of your devices, up to these messages: they and every
/// earlier message are read. When Relay holds none of them (yet), everything sent up to
/// `read_at`, when you read them, is.
pub fn mark_read_through(conn: &mut SqliteConnection, key: &str, msg_ids: &[&str], read_at: i64) -> DbResult<bool> {
    let newest: Option<i64> = whatsapp_messages::table
        .filter(whatsapp_messages::chat_key.eq(key))
        .filter(whatsapp_messages::msg_id.eq_any(msg_ids))
        .select(diesel::dsl::max(whatsapp_messages::sent_at))
        .first(conn)
        .map_err(err)?;
    let n = diesel::update(
        whatsapp_messages::table
            .filter(whatsapp_messages::chat_key.eq(key))
            .filter(whatsapp_messages::read.eq(0))
            .filter(whatsapp_messages::sent_at.le(newest.unwrap_or(read_at))),
    )
    .set(whatsapp_messages::read.eq(1))
    .execute(conn)
    .map_err(err)?;
    Ok(n > 0)
}

/// Forget everything WhatsApp (after unlinking).
pub fn clear(conn: &mut SqliteConnection) -> DbResult<()> {
    conn.transaction::<_, diesel::result::Error, _>(|tx| {
        diesel::delete(whatsapp_messages::table).execute(tx)?;
        diesel::delete(whatsapp_chats::table).execute(tx)?;
        diesel::delete(whatsapp_lids::table).execute(tx)?;
        Ok(())
    })
    .map_err(err)
}

/// Whether Relay holds any WhatsApp messages from the link (then they, not the
/// notification reader's copies, are what the Messages tab shows for WhatsApp).
pub fn has_messages(conn: &mut SqliteConnection) -> DbResult<bool> {
    let n: i64 = whatsapp_messages::table.count().get_result(conn).map_err(err)?;
    Ok(n > 0)
}

/// A message in a 1:1 chat with `number` at `at` counts as a touch with the people who
/// have that number. Returns whether anyone's last touch moved.
pub fn record_touch(conn: &mut SqliteConnection, number: &str, at: i64) -> DbResult<bool> {
    let Some(key) = phone_suffix(number) else { return Ok(false) };
    let rows = people::table
        .select((people::lookup_key, people::phones_json, people::last_touch_at))
        .load::<(String, String, Option<i64>)>(conn)
        .map_err(err)?;
    let mut touched = false;
    for (lookup_key, phones_json, last) in rows {
        if last.is_some_and(|l| l >= at) {
            continue;
        }
        let phones: Vec<String> = serde_json::from_str(&phones_json).unwrap_or_default();
        if phones.iter().filter_map(|p| phone_suffix(p)).any(|s| s == key) {
            diesel::update(people::table.find(&lookup_key))
                .set((people::last_touch_at.eq(Some(at)), people::last_touch_channel.eq(Some("whatsapp"))))
                .execute(conn)
                .map_err(err)?;
            touched = true;
        }
    }
    Ok(touched)
}

/// The latest message of each 1:1 chat whose number is known: (number, at).
pub fn touches(conn: &mut SqliteConnection) -> DbResult<Vec<(String, i64)>> {
    #[derive(QueryableByName)]
    struct Row {
        #[diesel(sql_type = Text)]
        phone: String,
        #[diesel(sql_type = BigInt)]
        at: i64,
    }
    let rows: Vec<Row> = diesel::sql_query(
        "SELECT c.phone AS phone, MAX(m.sent_at) AS at
           FROM whatsapp_chats c JOIN whatsapp_messages m ON m.chat_key = c.chat_key
          WHERE c.is_group = 0 AND c.phone != ''
          GROUP BY c.chat_key",
    )
    .load(conn)
    .map_err(err)?;
    Ok(rows.into_iter().map(|r| (r.phone, r.at)).collect())
}

/// Relay's people by the last 7 digits of each of their numbers.
fn people_by_number(conn: &mut SqliteConnection) -> DbResult<HashMap<String, String>> {
    let mut out = HashMap::new();
    for (name, phones_json) in people::table
        .select((people::display_name, people::phones_json))
        .load::<(String, String)>(conn)
        .map_err(err)?
    {
        for phone in serde_json::from_str::<Vec<String>>(&phones_json).unwrap_or_default() {
            if let Some(key) = phone_suffix(&phone) {
                out.entry(key).or_insert_with(|| name.clone());
            }
        }
    }
    Ok(out)
}

/// What to call a chat: a group's subject; for a 1:1 chat the person in your contacts
/// with that number, else WhatsApp's name for them, else the number.
fn title_for(is_group: bool, title: &str, phone: &str, people: &HashMap<String, String>) -> String {
    if is_group {
        return if title.trim().is_empty() { "WhatsApp group".into() } else { title.to_string() };
    }
    if let Some(name) = phone_suffix(phone).and_then(|k| people.get(&k)) {
        return name.clone();
    }
    if !title.trim().is_empty() {
        return title.to_string();
    }
    if !phone.is_empty() {
        return phone.to_string();
    }
    "WhatsApp contact".into()
}

/// Latest message and unread count of every WhatsApp chat, newest first.
pub fn conversations(conn: &mut SqliteConnection, limit: i64) -> DbResult<Vec<ConversationDto>> {
    #[derive(QueryableByName)]
    struct Row {
        #[diesel(sql_type = Text)]
        chat_key: String,
        #[diesel(sql_type = Text)]
        title: String,
        #[diesel(sql_type = Text)]
        phone: String,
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
    let rows: Vec<Row> = diesel::sql_query(
        "SELECT m.chat_key, COALESCE(c.title, '') AS title, COALESCE(c.phone, '') AS phone,
                COALESCE(c.is_group, 0) AS is_group, m.direction, m.sender_name, m.sent_at, m.body,
                (SELECT COUNT(*) FROM whatsapp_messages u
                  WHERE u.chat_key = m.chat_key AND u.read = 0 AND u.direction = 'incoming') AS unread
           FROM whatsapp_messages m
           LEFT JOIN whatsapp_chats c ON c.chat_key = m.chat_key
          WHERE m.id = (SELECT x.id FROM whatsapp_messages x WHERE x.chat_key = m.chat_key
                         ORDER BY x.sent_at DESC, x.id DESC LIMIT 1)
          ORDER BY m.sent_at DESC
          LIMIT ?",
    )
    .bind::<BigInt, _>(limit)
    .load(conn)
    .map_err(err)?;
    let people = people_by_number(conn)?;
    Ok(rows
        .into_iter()
        .map(|r| {
            let is_group = r.is_group != 0;
            let snippet = if is_group && r.direction == "incoming" && !r.sender_name.is_empty() {
                format!("{}: {}", r.sender_name, r.body)
            } else {
                r.body
            };
            ConversationDto {
                channel: "whatsapp".into(),
                thread_id: 0,
                category_key: format!("whatsapp:{}", r.chat_key),
                title: title_for(is_group, &r.title, &r.phone, &people),
                thread_key: r.chat_key,
                address: r.phone,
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

/// A page of a chat, oldest first, shaped like an SMS thread (in groups, `address` is
/// who wrote each message). `before`: only messages older than this.
pub fn thread(
    conn: &mut SqliteConnection,
    key: &str,
    before: Option<i64>,
    limit: i64,
) -> DbResult<(Vec<SmsMessageDto>, bool)> {
    let mut query = whatsapp_messages::table
        .filter(whatsapp_messages::chat_key.eq(key))
        .into_boxed();
    if let Some(before) = before {
        query = query.filter(whatsapp_messages::sent_at.lt(before));
    }
    let rows: Vec<(i32, String, String, i64, String, i32)> = query
        .order((whatsapp_messages::sent_at.desc(), whatsapp_messages::id.desc()))
        .limit(limit + 1)
        .select((
            whatsapp_messages::id,
            whatsapp_messages::sender_name,
            whatsapp_messages::direction,
            whatsapp_messages::sent_at,
            whatsapp_messages::body,
            whatsapp_messages::read,
        ))
        .load(conn)
        .map_err(err)?;
    let has_more = rows.len() as i64 > limit;
    let is_group = is_group_key(key);
    let mut messages: Vec<SmsMessageDto> = rows
        .into_iter()
        .take(limit as usize)
        .map(|(id, sender_name, direction, at, body, read)| SmsMessageDto {
            id: id as i64,
            address: if is_group { sender_name } else { String::new() },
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

/// The number of a 1:1 chat ("" for groups and chats whose number isn't known).
pub fn phone_for_chat(conn: &mut SqliteConnection, key: &str) -> DbResult<String> {
    if let Some(number) = number_of_key(key) {
        return Ok(number);
    }
    let phone: Option<String> = whatsapp_chats::table
        .find(key)
        .select(whatsapp_chats::phone)
        .first(conn)
        .optional()
        .map_err(err)?;
    Ok(phone.unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db;
    use tauri_plugin_relay_phone::models::DeviceContact;

    fn msg<'a>(chat: &'a str, id: &'a str, sender: &'a str, outgoing: bool, at: i64, body: &'a str) -> NewMessage<'a> {
        NewMessage { chat_key: chat, msg_id: id, sender_key: sender, sender_name: sender, outgoing, sent_at: at, body }
    }

    #[test]
    fn keys_and_numbers() {
        assert_eq!(number_key("+45 20 41 88 12"), "4520418812@s.whatsapp.net");
        assert_eq!(number_of_key("4520418812@s.whatsapp.net").as_deref(), Some("+4520418812"));
        assert_eq!(number_of_key("1203630@g.us"), None);
        assert_eq!(number_of_key("8812@lid"), None);
        assert!(is_group_key("1203630@g.us"));
    }

    #[test]
    fn logs_both_sides_names_chats_and_counts_touches() {
        let mut conn = db::open_in_memory().unwrap();
        let freja: DeviceContact = serde_json::from_value(serde_json::json!({
            "lookupKey": "freja", "name": "Freja", "phones": ["+45 20 41 88 12"], "emails": []
        }))
        .unwrap();
        db::sync_device_data(&mut conn, &[freja], &[]).unwrap();

        let chat = number_key("4520418812");
        upsert_chat(&mut conn, &chat, "Freja L", false, Some("+4520418812")).unwrap();
        assert!(insert_message(&mut conn, &msg(&chat, "A1", "4520418812@s.whatsapp.net", false, 1_000, "Coffee?")).unwrap());
        // WhatsApp names a message by chat and id: a repeat (history, then live) is ignored.
        assert!(!insert_message(&mut conn, &msg(&chat, "A1", "4520418812@s.whatsapp.net", false, 1_000, "Coffee?")).unwrap());
        assert!(insert_message(&mut conn, &msg(&chat, "B1", "", true, 2_000, "Yes!")).unwrap());

        let group = "1203630@g.us";
        upsert_chat(&mut conn, group, "Climbing", true, None).unwrap();
        assert!(insert_message(&mut conn, &msg(group, "C1", "4520418812@s.whatsapp.net", false, 3_000, "Saturday?")).unwrap());

        let list = conversations(&mut conn, 10).unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!((list[0].title.as_str(), list[0].snippet.as_str(), list[0].unread), ("Climbing", "4520418812@s.whatsapp.net: Saturday?", 1));
        // Named after the person in your contacts with that number.
        assert_eq!((list[1].title.as_str(), list[1].snippet.as_str(), list[1].address.as_str()), ("Freja", "Yes!", "+4520418812"));
        assert_eq!(list[1].category_key, format!("whatsapp:{chat}"));

        let (page, more) = thread(&mut conn, &chat, None, 10).unwrap();
        assert!(!more);
        assert_eq!(page.iter().map(|m| (m.direction.as_str(), m.body.as_str())).collect::<Vec<_>>(), vec![("incoming", "Coffee?"), ("outgoing", "Yes!")]);
        let (older, more) = thread(&mut conn, &chat, Some(2_000), 10).unwrap();
        assert_eq!((older.len(), more), (1, false));
        let (_, more) = thread(&mut conn, &chat, None, 1).unwrap();
        assert!(more);

        assert!(record_touch(&mut conn, "+4520418812", 2_000).unwrap());
        assert!(!record_touch(&mut conn, "+4520418812", 1_500).unwrap(), "older messages don't move the touch back");
        let person = &db::load_snapshot(&mut conn, Default::default()).unwrap().people[0];
        assert_eq!((person.last_touch_at, person.last_touch_channel.as_str()), (Some(2_000), "whatsapp"));
        assert_eq!(touches(&mut conn).unwrap(), vec![("+4520418812".to_string(), 2_000)]);

        assert!(mark_chat_read(&mut conn, group).unwrap());
        assert_eq!(conversations(&mut conn, 10).unwrap()[0].unread, 0);

        assert!(edit_message(&mut conn, "A1", "Coffee at 9?").unwrap());
        assert!(delete_message(&mut conn, "C1").unwrap());
        assert_eq!(conversations(&mut conn, 10).unwrap()[0].snippet, format!("4520418812@s.whatsapp.net: {DELETED}"));

        assert!(has_messages(&mut conn).unwrap());
        clear(&mut conn).unwrap();
        assert!(conversations(&mut conn, 10).unwrap().is_empty());
        assert!(!has_messages(&mut conn).unwrap());
    }

    #[test]
    fn a_hidden_id_chat_joins_the_numbered_chat_once_the_number_is_known() {
        let mut conn = db::open_in_memory().unwrap();
        let lid_chat = "998877@lid";
        upsert_chat(&mut conn, lid_chat, "Otto", false, None).unwrap();
        insert_message(&mut conn, &msg(lid_chat, "L1", "998877@lid", false, 1_000, "Hi")).unwrap();
        insert_message(&mut conn, &msg(lid_chat, "L2", "", true, 2_000, "Hey")).unwrap();
        // The same message already arrived under the number: it isn't doubled.
        let numbered = number_key("4540000002");
        insert_message(&mut conn, &msg(&numbered, "L2", "", true, 2_000, "Hey")).unwrap();
        assert_eq!(phone_for_chat(&mut conn, lid_chat).unwrap(), "");

        assert!(learn_lid(&mut conn, "998877", "4540000002").unwrap());
        assert_eq!(number_for_lid(&mut conn, "998877").unwrap().as_deref(), Some("4540000002"));
        let list = conversations(&mut conn, 10).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!((list[0].thread_key.as_str(), list[0].title.as_str(), list[0].address.as_str()), (numbered.as_str(), "Otto", "+4540000002"));
        assert_eq!(thread(&mut conn, &numbered, None, 10).unwrap().0.len(), 2);
        assert_eq!(phone_for_chat(&mut conn, &numbered).unwrap(), "+4540000002");
        // Learning it again moves nothing.
        assert!(!learn_lid(&mut conn, "998877", "4540000002").unwrap());
    }

    #[test]
    fn reads_on_your_phone_mark_the_chat_read_up_to_where_you_read() {
        let mut conn = db::open_in_memory().unwrap();
        let chat = number_key("4520418812");
        let other = number_key("4511111111");
        let them = "4520418812@s.whatsapp.net";
        for (id, at) in [("M1", 1_000), ("M2", 2_000), ("M3", 3_000), ("M4", 4_000)] {
            insert_message(&mut conn, &msg(&chat, id, them, false, at, "hi")).unwrap();
        }
        insert_message(&mut conn, &msg(&other, "O1", "4511111111@s.whatsapp.net", false, 1_000, "yo")).unwrap();
        let unread = |conn: &mut SqliteConnection, key: &str| {
            conversations(conn, 10).unwrap().into_iter().find(|c| c.thread_key == key).unwrap().unread
        };

        // Read up to M2 (the receipt names the newest you saw): M1 and M2 are read.
        assert!(mark_read_through(&mut conn, &chat, &["M2", "M1"], 9_000).unwrap());
        assert_eq!(unread(&mut conn, &chat), 2);
        // Other chats are untouched.
        assert_eq!(unread(&mut conn, &other), 1);
        // Ids Relay doesn't hold: everything sent before the read is read.
        assert!(mark_read_through(&mut conn, &chat, &["UNKNOWN"], 3_500).unwrap());
        assert_eq!(unread(&mut conn, &chat), 1);
        assert!(!mark_read_through(&mut conn, &chat, &["M3"], 9_000).unwrap(), "already read");
        assert!(mark_read_through(&mut conn, &chat, &["M4"], 9_000).unwrap());
        assert_eq!(unread(&mut conn, &chat), 0);
    }

    #[test]
    fn weak_names_fill_in_but_dont_replace() {
        let mut conn = db::open_in_memory().unwrap();
        let chat = number_key("4512345678");
        upsert_chat(&mut conn, &chat, "", false, None).unwrap();
        assert!(!has_chat_title(&mut conn, &chat).unwrap());
        upsert_chat(&mut conn, &chat, "pushname", false, None).unwrap();
        upsert_chat(&mut conn, &chat, "other pushname", false, None).unwrap();
        insert_message(&mut conn, &msg(&chat, "X", "", true, 1, "x")).unwrap();
        assert_eq!(conversations(&mut conn, 1).unwrap()[0].title, "pushname");
        upsert_chat(&mut conn, &chat, "Contact Name", true, None).unwrap();
        assert_eq!(conversations(&mut conn, 1).unwrap()[0].title, "Contact Name");
    }
}
