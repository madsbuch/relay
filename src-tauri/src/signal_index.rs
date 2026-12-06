//! Relay's own index of Signal: messages, contacts and group names in relay.sqlite,
//! which the Messages tab, person pages and touch tracking query. presage keeps the
//! protocol state (and its own copy of the messages) separately in signal.sqlite.

use std::collections::HashMap;

use diesel::prelude::*;
use diesel::sql_types::{BigInt, Text};
use diesel::sqlite::SqliteConnection;

use crate::db::{phone_suffix, DbResult};
use crate::models::{ConversationDto, SmsMessageDto, SmsThreadDto};
use crate::schema::{people, signal_contacts, signal_discovery, signal_groups, signal_messages};

fn err(e: impl std::fmt::Display) -> String {
    format!("Signal index: {e}")
}

/// Thread key of a 1:1 chat.
pub fn contact_key(uuid: &str) -> String {
    format!("c:{uuid}")
}

/// Thread key of a group chat, from its master key.
pub fn group_key(master_key: &[u8]) -> String {
    let hex: String = master_key.iter().map(|b| format!("{b:02x}")).collect();
    format!("g:{hex}")
}

pub struct NewMessage<'a> {
    pub thread_key: &'a str,
    pub sender_uuid: &'a str,
    pub outgoing: bool,
    pub status: &'a str,
    pub sent_at: i64,
    pub body: &'a str,
}

/// Store a message once (Signal identifies a message by sender and timestamp).
/// Returns whether it was new.
pub fn insert_message(conn: &mut SqliteConnection, m: &NewMessage) -> DbResult<bool> {
    let inserted = diesel::insert_into(signal_messages::table)
        .values((
            signal_messages::thread_key.eq(m.thread_key),
            signal_messages::sender_uuid.eq(m.sender_uuid),
            signal_messages::direction.eq(if m.outgoing { "outgoing" } else { "incoming" }),
            signal_messages::status.eq(m.status),
            signal_messages::sent_at.eq(m.sent_at),
            signal_messages::body.eq(m.body),
            // Your own messages, from any of your devices, are read.
            signal_messages::read.eq(if m.outgoing { 1 } else { 0 }),
        ))
        .on_conflict_do_nothing()
        .execute(conn)
        .map_err(err)?;
    Ok(inserted > 0)
}

fn message_filter<'a>(
    thread_key: &'a str,
    sender_uuid: &'a str,
    sent_at: i64,
) -> diesel::dsl::Filter<
    diesel::dsl::Filter<
        diesel::dsl::Filter<signal_messages::table, diesel::dsl::Eq<signal_messages::thread_key, &'a str>>,
        diesel::dsl::Eq<signal_messages::sender_uuid, &'a str>,
    >,
    diesel::dsl::Eq<signal_messages::sent_at, i64>,
> {
    signal_messages::table
        .filter(signal_messages::thread_key.eq(thread_key))
        .filter(signal_messages::sender_uuid.eq(sender_uuid))
        .filter(signal_messages::sent_at.eq(sent_at))
}

pub fn edit_message(
    conn: &mut SqliteConnection,
    thread_key: &str,
    sender_uuid: &str,
    sent_at: i64,
    body: &str,
) -> DbResult<bool> {
    let n = diesel::update(message_filter(thread_key, sender_uuid, sent_at))
        .set(signal_messages::body.eq(body))
        .execute(conn)
        .map_err(err)?;
    Ok(n > 0)
}

pub fn delete_message(
    conn: &mut SqliteConnection,
    thread_key: &str,
    sender_uuid: &str,
    sent_at: i64,
) -> DbResult<bool> {
    let n = diesel::delete(message_filter(thread_key, sender_uuid, sent_at))
        .execute(conn)
        .map_err(err)?;
    Ok(n > 0)
}

pub fn set_status(
    conn: &mut SqliteConnection,
    thread_key: &str,
    sender_uuid: &str,
    sent_at: i64,
    status: &str,
) -> DbResult<()> {
    diesel::update(message_filter(thread_key, sender_uuid, sent_at))
        .set(signal_messages::status.eq(status))
        .execute(conn)
        .map_err(err)?;
    Ok(())
}

/// Another of your devices read this message.
pub fn mark_read_by_sender(conn: &mut SqliteConnection, sender_uuid: &str, sent_at: i64) -> DbResult<bool> {
    let n = diesel::update(
        signal_messages::table
            .filter(signal_messages::sender_uuid.eq(sender_uuid))
            .filter(signal_messages::sent_at.le(sent_at))
            .filter(signal_messages::read.eq(0)),
    )
    .set(signal_messages::read.eq(1))
    .execute(conn)
    .map_err(err)?;
    Ok(n > 0)
}

pub fn mark_thread_read(conn: &mut SqliteConnection, thread_key: &str) -> DbResult<()> {
    diesel::update(
        signal_messages::table
            .filter(signal_messages::thread_key.eq(thread_key))
            .filter(signal_messages::read.eq(0)),
    )
    .set(signal_messages::read.eq(1))
    .execute(conn)
    .map_err(err)?;
    Ok(())
}

pub struct ContactEntry {
    pub uuid: String,
    pub name: String,
    pub phone: Option<String>,
}

/// Replace the contact list with the one Signal synced.
pub fn replace_contacts(conn: &mut SqliteConnection, contacts: &[ContactEntry]) -> DbResult<()> {
    conn.transaction::<_, diesel::result::Error, _>(|tx| {
        diesel::delete(signal_contacts::table).execute(tx)?;
        for c in contacts {
            diesel::insert_into(signal_contacts::table)
                .values((
                    signal_contacts::uuid.eq(&c.uuid),
                    signal_contacts::name.eq(&c.name),
                    signal_contacts::phone.eq(c.phone.as_deref()),
                    signal_contacts::phone_key.eq(c.phone.as_deref().and_then(phone_suffix)),
                ))
                .on_conflict_do_nothing()
                .execute(tx)?;
        }
        Ok(())
    })
    .map_err(err)
}

pub fn upsert_group(conn: &mut SqliteConnection, thread_key: &str, title: &str) -> DbResult<()> {
    diesel::insert_into(signal_groups::table)
        .values((signal_groups::thread_key.eq(thread_key), signal_groups::title.eq(title)))
        .on_conflict(signal_groups::thread_key)
        .do_update()
        .set(signal_groups::title.eq(title))
        .execute(conn)
        .map_err(err)?;
    Ok(())
}

pub fn has_group(conn: &mut SqliteConnection, thread_key: &str) -> DbResult<bool> {
    let n: i64 = signal_groups::table
        .filter(signal_groups::thread_key.eq(thread_key))
        .count()
        .get_result(conn)
        .map_err(err)?;
    Ok(n > 0)
}

/// Forget everything Signal (after unlinking).
pub fn clear(conn: &mut SqliteConnection) -> DbResult<()> {
    conn.transaction::<_, diesel::result::Error, _>(|tx| {
        diesel::delete(signal_messages::table).execute(tx)?;
        diesel::delete(signal_contacts::table).execute(tx)?;
        diesel::delete(signal_discovery::table).execute(tx)?;
        diesel::delete(signal_groups::table).execute(tx)?;
        Ok(())
    })
    .map_err(err)
}

/// Signal contacts by the last 7 digits of their number.
fn uuid_by_phone_key(conn: &mut SqliteConnection) -> DbResult<HashMap<String, String>> {
    // Numbers found by contact discovery, then Signal's own contacts over them.
    let mut out: HashMap<String, String> = signal_discovery::table
        .filter(signal_discovery::uuid.is_not_null())
        .select((signal_discovery::phone_key, signal_discovery::uuid.assume_not_null()))
        .load::<(String, String)>(conn)
        .map_err(err)?
        .into_iter()
        .collect();
    out.extend(
        signal_contacts::table
            .filter(signal_contacts::phone_key.is_not_null())
            .select((signal_contacts::phone_key.assume_not_null(), signal_contacts::uuid))
            .load::<(String, String)>(conn)
            .map_err(err)?,
    );
    Ok(out)
}

/// How long a "not on Signal" answer is trusted before the number is asked about again.
pub const DISCOVERY_RECHECK_MS: i64 = 7 * 24 * 60 * 60 * 1000;

/// People's numbers that Relay doesn't yet know to be on Signal or not (or hasn't asked
/// about lately), for contact discovery. Only the people named, if any.
pub fn undiscovered_phones(
    conn: &mut SqliteConnection,
    lookup_keys: Option<&[String]>,
    now: i64,
) -> DbResult<Vec<String>> {
    let known: std::collections::HashSet<String> = uuid_by_phone_key(conn)?.into_keys().collect();
    let recent: std::collections::HashSet<String> = signal_discovery::table
        .filter(signal_discovery::checked_at.gt(now - DISCOVERY_RECHECK_MS))
        .select(signal_discovery::phone_key)
        .load::<String>(conn)
        .map_err(err)?
        .into_iter()
        .collect();
    let mut query = people::table.select((people::lookup_key, people::phones_json)).into_boxed();
    if let Some(keys) = lookup_keys {
        query = query.filter(people::lookup_key.eq_any(keys.to_vec()));
    }
    let rows = query.load::<(String, String)>(conn).map_err(err)?;
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for (_, phones_json) in rows {
        for phone in serde_json::from_str::<Vec<String>>(&phones_json).unwrap_or_default() {
            let Some(key) = phone_suffix(&phone) else { continue };
            if known.contains(&key) || recent.contains(&key) || !seen.insert(key) {
                continue;
            }
            out.push(phone);
        }
    }
    Ok(out)
}

/// Records contact discovery's answers: (number as asked, its account if on Signal).
pub fn record_discovery(conn: &mut SqliteConnection, answers: &[(String, Option<String>)], now: i64) -> DbResult<()> {
    conn.transaction::<_, diesel::result::Error, _>(|tx| {
        for (phone, uuid) in answers {
            let Some(key) = phone_suffix(phone) else { continue };
            diesel::replace_into(signal_discovery::table)
                .values((
                    signal_discovery::phone_key.eq(&key),
                    signal_discovery::phone.eq(phone),
                    signal_discovery::uuid.eq(uuid.as_deref()),
                    signal_discovery::checked_at.eq(now),
                ))
                .execute(tx)?;
        }
        Ok(())
    })
    .map_err(err)
}

/// The number key of a Signal account: from Signal's contacts, else from discovery.
fn phone_key_of(conn: &mut SqliteConnection, uuid: &str) -> DbResult<Option<String>> {
    let synced: Option<String> = signal_contacts::table
        .find(uuid)
        .select(signal_contacts::phone_key)
        .first::<Option<String>>(conn)
        .optional()
        .map_err(err)?
        .flatten();
    if synced.is_some() {
        return Ok(synced);
    }
    signal_discovery::table
        .filter(signal_discovery::uuid.eq(uuid))
        .select(signal_discovery::phone_key)
        .first::<String>(conn)
        .optional()
        .map_err(err)
}

/// The 1:1 Signal chat of each person whose number is on Signal, by lookup key.
pub fn person_threads(conn: &mut SqliteConnection) -> DbResult<HashMap<String, String>> {
    let by_phone = uuid_by_phone_key(conn)?;
    if by_phone.is_empty() {
        return Ok(HashMap::new());
    }
    let rows = people::table
        .select((people::lookup_key, people::phones_json))
        .load::<(String, String)>(conn)
        .map_err(err)?;
    let mut out = HashMap::new();
    for (key, phones_json) in rows {
        let phones: Vec<String> = serde_json::from_str(&phones_json).unwrap_or_default();
        if let Some(uuid) = phones
            .iter()
            .filter_map(|p| phone_suffix(p))
            .find_map(|sfx| by_phone.get(&sfx))
        {
            out.insert(key, contact_key(uuid));
        }
    }
    Ok(out)
}

/// A 1:1 Signal message with `uuid` at `at` counts as a touch with the people who
/// have that contact's number.
pub fn record_touch(conn: &mut SqliteConnection, uuid: &str, at: i64) -> DbResult<bool> {
    let Some(phone_key) = phone_key_of(conn, uuid)? else {
        return Ok(false);
    };
    let rows = people::table
        .select((people::lookup_key, people::phones_json, people::last_touch_at))
        .load::<(String, String, Option<i64>)>(conn)
        .map_err(err)?;
    let mut touched = false;
    for (key, phones_json, last) in rows {
        if last.is_some_and(|l| l >= at) {
            continue;
        }
        let phones: Vec<String> = serde_json::from_str(&phones_json).unwrap_or_default();
        if phones.iter().filter_map(|p| phone_suffix(p)).any(|s| s == phone_key) {
            diesel::update(people::table.find(&key))
                .set((
                    people::last_touch_at.eq(Some(at)),
                    people::last_touch_channel.eq(Some("signal")),
                ))
                .execute(conn)
                .map_err(err)?;
            touched = true;
        }
    }
    Ok(touched)
}

#[derive(QueryableByName)]
struct LatestRow {
    #[diesel(sql_type = Text)]
    thread_key: String,
    #[diesel(sql_type = Text)]
    direction: String,
    #[diesel(sql_type = Text)]
    status: String,
    #[diesel(sql_type = BigInt)]
    sent_at: i64,
    #[diesel(sql_type = Text)]
    body: String,
    #[diesel(sql_type = BigInt)]
    unread: i64,
}

/// What to call a thread, and the number of a 1:1 chat when known.
fn thread_titles(conn: &mut SqliteConnection) -> DbResult<(HashMap<String, (String, String)>, HashMap<String, String>)> {
    // Accounts found by number: named after the person with that number, if any.
    let mut names_by_key: HashMap<String, String> = HashMap::new();
    for (name, phones_json) in people::table
        .select((people::display_name, people::phones_json))
        .load::<(String, String)>(conn)
        .map_err(err)?
    {
        for phone in serde_json::from_str::<Vec<String>>(&phones_json).unwrap_or_default() {
            if let Some(key) = phone_suffix(&phone) {
                names_by_key.entry(key).or_insert_with(|| name.clone());
            }
        }
    }
    let mut contacts: HashMap<String, (String, String)> = signal_discovery::table
        .filter(signal_discovery::uuid.is_not_null())
        .select((signal_discovery::uuid.assume_not_null(), signal_discovery::phone_key, signal_discovery::phone))
        .load::<(String, String, String)>(conn)
        .map_err(err)?
        .into_iter()
        .map(|(uuid, key, phone)| (contact_key(&uuid), (names_by_key.get(&key).cloned().unwrap_or_default(), phone)))
        .collect();
    let synced: Vec<(String, (String, String))> = signal_contacts::table
        .select((signal_contacts::uuid, signal_contacts::name, signal_contacts::phone))
        .load::<(String, String, Option<String>)>(conn)
        .map_err(err)?
        .into_iter()
        .map(|(uuid, name, phone)| (contact_key(&uuid), (name, phone.unwrap_or_default())))
        .collect();
    for (key, (name, phone)) in synced {
        let entry = contacts.entry(key).or_default();
        if !name.trim().is_empty() {
            entry.0 = name;
        }
        if !phone.is_empty() {
            entry.1 = phone;
        }
    }
    let groups = signal_groups::table
        .select((signal_groups::thread_key, signal_groups::title))
        .load::<(String, String)>(conn)
        .map_err(err)?
        .into_iter()
        .collect();
    Ok((contacts, groups))
}

fn title_for(
    thread_key: &str,
    contacts: &HashMap<String, (String, String)>,
    groups: &HashMap<String, String>,
) -> (String, String) {
    if thread_key.starts_with("g:") {
        let title = groups.get(thread_key).cloned().unwrap_or_default();
        let title = if title.trim().is_empty() { "Signal group".to_string() } else { title };
        return (title, String::new());
    }
    match contacts.get(thread_key) {
        Some((name, phone)) if !name.trim().is_empty() => (name.clone(), phone.clone()),
        Some((_, phone)) if !phone.is_empty() => (phone.clone(), phone.clone()),
        _ => ("Signal contact".to_string(), String::new()),
    }
}

/// Latest message and unread count of every Signal chat, newest first.
pub fn conversations(conn: &mut SqliteConnection, limit: i64) -> DbResult<Vec<ConversationDto>> {
    let rows: Vec<LatestRow> = diesel::sql_query(
        "SELECT m.thread_key, m.direction, m.status, m.sent_at, m.body,
                (SELECT COUNT(*) FROM signal_messages u
                  WHERE u.thread_key = m.thread_key AND u.read = 0 AND u.direction = 'incoming') AS unread
           FROM signal_messages m
          WHERE m.id = (SELECT x.id FROM signal_messages x WHERE x.thread_key = m.thread_key
                         ORDER BY x.sent_at DESC, x.id DESC LIMIT 1)
          ORDER BY m.sent_at DESC
          LIMIT ?",
    )
    .bind::<BigInt, _>(limit)
    .load(conn)
    .map_err(err)?;
    let (contacts, groups) = thread_titles(conn)?;
    Ok(rows
        .into_iter()
        .map(|r| {
            let (title, phone) = title_for(&r.thread_key, &contacts, &groups);
            let category_key = crate::categories::signal_key(&r.thread_key);
            ConversationDto {
                channel: "signal".into(),
                thread_id: 0,
                thread_key: r.thread_key,
                title,
                address: phone,
                at: r.sent_at,
                direction: r.direction,
                status: r.status,
                snippet: r.body,
                unread: r.unread,
                category: crate::categories::PEOPLE.into(),
                category_key,
            }
        })
        .collect())
}

/// A page of a Signal chat, oldest first. In groups, `address` names the sender.
pub fn thread(
    conn: &mut SqliteConnection,
    thread_key: &str,
    before: Option<i64>,
    limit: i64,
) -> DbResult<SmsThreadDto> {
    let mut query = signal_messages::table
        .filter(signal_messages::thread_key.eq(thread_key))
        .into_boxed();
    if let Some(b) = before {
        query = query.filter(signal_messages::sent_at.lt(b));
    }
    let mut rows = query
        .order((signal_messages::sent_at.desc(), signal_messages::id.desc()))
        .limit(limit + 1)
        .select((
            signal_messages::id,
            signal_messages::sender_uuid,
            signal_messages::direction,
            signal_messages::status,
            signal_messages::sent_at,
            signal_messages::body,
            signal_messages::read,
        ))
        .load::<(i32, String, String, String, i64, String, i32)>(conn)
        .map_err(err)?;
    let has_more = rows.len() as i64 > limit;
    rows.truncate(limit as usize);
    rows.reverse();
    let (contacts, groups) = thread_titles(conn)?;
    let is_group = thread_key.starts_with("g:");
    Ok(SmsThreadDto {
        before,
        has_more,
        can_reply: true,
        messages: rows
            .into_iter()
            .map(|(id, sender, direction, status, at, body, read)| SmsMessageDto {
                id: id as i64,
                address: if is_group && direction == "incoming" {
                    title_for(&contact_key(&sender), &contacts, &groups).0
                } else {
                    String::new()
                },
                direction,
                status,
                at,
                body,
                read: read != 0,
                images: Vec::new(),
            })
            .collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db;
    use tauri_plugin_relay_phone::models::DeviceContact;

    fn msg<'a>(thread_key: &'a str, sender: &'a str, outgoing: bool, at: i64, body: &'a str) -> NewMessage<'a> {
        NewMessage { thread_key, sender_uuid: sender, outgoing, status: "received", sent_at: at, body }
    }

    #[test]
    fn people_found_by_number_get_a_chat() {
        let mut conn = db::open_in_memory().unwrap();
        let people: Vec<DeviceContact> = serde_json::from_value(serde_json::json!([
            { "lookupKey": "luna", "name": "Luna", "phones": ["20 41 88 12", "+45 31 00 00 01"], "emails": [] },
            { "lookupKey": "otto", "name": "Otto", "phones": ["+45 40 00 00 02"], "emails": [] }
        ]))
        .unwrap();
        db::sync_device_data(&mut conn, &people, &[]).unwrap();

        let all = undiscovered_phones(&mut conn, None, 10_000).unwrap();
        assert_eq!(all.len(), 3);
        let luna = undiscovered_phones(&mut conn, Some(&["luna".to_string()]), 10_000).unwrap();
        assert_eq!(luna, vec!["20 41 88 12".to_string(), "+45 31 00 00 01".to_string()]);

        record_discovery(
            &mut conn,
            &[("20 41 88 12".into(), Some("u-luna".into())), ("+45 40 00 00 02".into(), None)],
            10_000,
        )
        .unwrap();
        // Asked about: not again (Otto's "no" until a week has passed).
        assert_eq!(undiscovered_phones(&mut conn, None, 20_000).unwrap(), vec!["+45 31 00 00 01".to_string()]);
        assert_eq!(undiscovered_phones(&mut conn, None, 10_000 + DISCOVERY_RECHECK_MS + 1).unwrap().len(), 2);

        let threads = person_threads(&mut conn).unwrap();
        assert_eq!(threads.get("luna").map(String::as_str), Some("c:u-luna"));
        assert!(!threads.contains_key("otto"));

        // A message with an account found by number counts as a touch, and the chat is
        // named after the person.
        assert!(record_touch(&mut conn, "u-luna", 5_000).unwrap());
        assert!(insert_message(&mut conn, &msg("c:u-luna", "me", true, 5_000, "Hi")).unwrap());
        assert_eq!(conversations(&mut conn, 10).unwrap()[0].title, "Luna");

        // Signal's own contact sync doesn't drop what discovery found.
        replace_contacts(&mut conn, &[]).unwrap();
        assert_eq!(person_threads(&mut conn).unwrap().get("luna").map(String::as_str), Some("c:u-luna"));
    }

    #[test]
    fn indexes_chats_touches_and_read_state() {
        let mut conn = db::open_in_memory().unwrap();
        let freja: DeviceContact = serde_json::from_value(serde_json::json!({
            "lookupKey": "freja", "name": "Freja", "phones": ["+45 20 41 88 12"], "emails": []
        }))
        .unwrap();
        db::sync_device_data(&mut conn, &[freja], &[]).unwrap();
        replace_contacts(
            &mut conn,
            &[ContactEntry { uuid: "u-freja".into(), name: "Freja L".into(), phone: Some("+4520418812".into()) }],
        )
        .unwrap();
        upsert_group(&mut conn, "g:ab", "Climbing").unwrap();

        let chat = contact_key("u-freja");
        assert!(insert_message(&mut conn, &msg(&chat, "u-freja", false, 1_000, "Coffee?")).unwrap());
        // Signal identifies a message by sender and timestamp: a repeat is ignored.
        assert!(!insert_message(&mut conn, &msg(&chat, "u-freja", false, 1_000, "Coffee?")).unwrap());
        assert!(insert_message(&mut conn, &msg(&chat, "me", true, 2_000, "Yes!")).unwrap());
        assert!(insert_message(&mut conn, &msg("g:ab", "u-freja", false, 3_000, "Saturday?")).unwrap());

        assert!(record_touch(&mut conn, "u-freja", 2_000).unwrap());
        assert!(!record_touch(&mut conn, "u-freja", 1_500).unwrap(), "older messages don't move the touch back");
        let snapshot = db::load_snapshot(&mut conn, Default::default()).unwrap();
        let person = &snapshot.people[0];
        assert_eq!(person.last_touch_at, Some(2_000));
        assert_eq!(person.last_touch_channel, "signal");
        assert_eq!(person.signal_thread.as_deref(), Some(chat.as_str()));

        let list = conversations(&mut conn, 10).unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!((list[0].title.as_str(), list[0].unread), ("Climbing", 1));
        assert_eq!((list[1].title.as_str(), list[1].snippet.as_str(), list[1].unread), ("Freja L", "Yes!", 1));

        // Read on the phone: messages from that sender up to the timestamp.
        assert!(mark_read_by_sender(&mut conn, "u-freja", 1_000).unwrap());
        assert_eq!(conversations(&mut conn, 10).unwrap()[1].unread, 0);
        mark_thread_read(&mut conn, "g:ab").unwrap();
        assert_eq!(conversations(&mut conn, 10).unwrap()[0].unread, 0);

        assert!(edit_message(&mut conn, &chat, "u-freja", 1_000, "Coffee at 9?").unwrap());
        let page = thread(&mut conn, &chat, None, 1).unwrap();
        assert!(page.has_more);
        assert_eq!(page.messages[0].body, "Yes!");
        let page = thread(&mut conn, &chat, Some(2_000), 10).unwrap();
        assert_eq!(page.messages[0].body, "Coffee at 9?");
        let group = thread(&mut conn, "g:ab", None, 10).unwrap();
        assert_eq!(group.messages[0].address, "Freja L", "group messages name their sender");

        assert!(delete_message(&mut conn, &chat, "u-freja", 1_000).unwrap());

        clear(&mut conn).unwrap();
        assert!(conversations(&mut conn, 10).unwrap().is_empty());
    }
}
