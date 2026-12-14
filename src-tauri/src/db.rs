use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use diesel::connection::SimpleConnection;
use diesel::prelude::*;
use diesel::sqlite::SqliteConnection;
use diesel_migrations::{embed_migrations, EmbeddedMigrations, MigrationHarness};
use tauri_plugin_relay_phone::models::{ChannelEvent, DeviceContact, PermissionStatus, PhoneTouch};

use crate::models::{
    AppSnapshotDto, CreateReminderInput, LogTouchpointInput, NewPersonRow, NewReminderRow,
    NewTagRow, NewTouchpointRow, PersonRow, PersonSummaryDto, PersonTagRow, ReminderDto,
    ReminderRow, TagRow, TimelineEventDto, TouchpointRow, UpdateReminderInput,
};
use crate::schema::{
    cadence_presets, people, person_tags, reminders, settings, sms_read_marks, tags, touchpoints,
};

pub const MIGRATIONS: EmbeddedMigrations = embed_migrations!("migrations");
pub const FILE_NAME: &str = "relay.sqlite";
#[cfg(test)]
const DAY_MS: i64 = 24 * 60 * 60 * 1000;
/// Longest cadence a preset may have: ten years.
pub const MAX_CADENCE_DAYS: i32 = 3650;

pub type DbResult<T> = Result<T, String>;

pub(crate) fn err(e: impl std::fmt::Display) -> String {
    format!("Database: {e}")
}

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

pub fn phone_suffix(raw: &str) -> Option<String> {
    let digits: String = raw.chars().filter(|c| c.is_ascii_digit()).collect();
    if digits.len() < 5 {
        return None;
    }
    let start = digits.len().saturating_sub(7);
    Some(digits[start..].to_string())
}

/// Key for a conversation's read mark: the number's last 7 digits, or the sender's
/// name for senders without a number.
pub fn sms_address_key(address: &str) -> String {
    phone_suffix(address).unwrap_or_else(|| format!("@{}", address.trim().to_lowercase()))
}

/// Remember that the conversations with these addresses were read up to `at`.
pub fn mark_sms_read(conn: &mut SqliteConnection, addresses: &[String], at: i64) -> DbResult<()> {
    conn.transaction::<_, diesel::result::Error, _>(|tx| {
        for address in addresses {
            let key = sms_address_key(address);
            diesel::insert_into(sms_read_marks::table)
                .values((sms_read_marks::address_key.eq(&key), sms_read_marks::read_at.eq(at)))
                .on_conflict(sms_read_marks::address_key)
                .do_update()
                .set(sms_read_marks::read_at.eq(at))
                .execute(tx)?;
        }
        Ok(())
    })
    .map_err(err)
}

pub fn sms_read_marks(conn: &mut SqliteConnection) -> DbResult<HashMap<String, i64>> {
    Ok(sms_read_marks::table
        .select((sms_read_marks::address_key, sms_read_marks::read_at))
        .load::<(String, i64)>(conn)
        .map_err(err)?
        .into_iter()
        .collect())
}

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

/// Touches known only by the name a chat app shows (Messenger): they count for the one
/// person with exactly that name, if there is just one.
pub fn record_named_touches(conn: &mut SqliteConnection, touches: &[(String, i64, String)]) -> DbResult<()> {
    if touches.is_empty() {
        return Ok(());
    }
    let rows = people::table
        .select((people::lookup_key, people::display_name, people::last_touch_at))
        .load::<(String, String, Option<i64>)>(conn)
        .map_err(err)?;
    let mut by_name: HashMap<String, Vec<(String, Option<i64>)>> = HashMap::new();
    for (key, name, last) in rows {
        by_name.entry(name.trim().to_lowercase()).or_default().push((key, last));
    }
    for (name, at, channel) in touches {
        let Some(people) = by_name.get_mut(&name.trim().to_lowercase()) else { continue };
        if people.len() != 1 {
            continue;
        }
        let (key, last) = &mut people[0];
        if last.is_some_and(|l| l >= *at) {
            continue;
        }
        diesel::update(people::table.find(key.as_str()))
            .set((people::last_touch_at.eq(Some(*at)), people::last_touch_channel.eq(Some(channel.as_str()))))
            .execute(conn)
            .map_err(err)?;
        *last = Some(*at);
    }
    Ok(())
}

/// Mirror device contacts and latest phone channel touches into SQLite without overwriting
/// user-managed Relay fields (check-in cadence, personal notes, tags, reminders).
pub fn sync_device_data(
    conn: &mut SqliteConnection,
    contacts: &[DeviceContact],
    touches: &[PhoneTouch],
) -> DbResult<()> {
    let mut touch_by_suffix: HashMap<&str, (i64, &str)> = HashMap::new();
    for t in touches {
        let entry = touch_by_suffix
            .entry(t.phone_suffix.as_str())
            .or_insert((t.at, t.channel.as_str()));
        if t.at > entry.0 {
            *entry = (t.at, t.channel.as_str());
        }
    }

    let existing_rows = people::table
        .select(PersonRow::as_select())
        .load(conn)
        .map_err(err)?;
    let existing_map: HashMap<String, PersonRow> = existing_rows
        .into_iter()
        .map(|r| (r.lookup_key.clone(), r))
        .collect();

    conn.transaction::<_, diesel::result::Error, _>(|tx| {
        for c in contacts {
            let mut best_touch: Option<(i64, String)> = existing_map
                .get(&c.lookup_key)
                .and_then(|r| r.last_touch_at.map(|at| (at, r.last_touch_channel.clone().unwrap_or_default())));

            for phone in &c.phones {
                if let Some(sfx) = phone_suffix(phone) {
                    if let Some(&(at, ch)) = touch_by_suffix.get(sfx.as_str()) {
                        if best_touch.as_ref().map(|(prev, _)| at > *prev).unwrap_or(true) {
                            best_touch = Some((at, ch.to_string()));
                        }
                    }
                }
            }

            let phones_json = serde_json::to_string(&c.phones).unwrap_or_else(|_| "[]".into());
            let emails_json = serde_json::to_string(&c.emails).unwrap_or_else(|_| "[]".into());
            let device_note = c.note.as_deref().unwrap_or("");
            let last_at = best_touch.as_ref().map(|(at, _)| *at);
            let last_ch = best_touch.as_ref().map(|(_, ch)| ch.as_str());

            if existing_map.contains_key(&c.lookup_key) {
                diesel::update(people::table.find(&c.lookup_key))
                    .set((
                        people::display_name.eq(&c.name),
                        people::given_name.eq(c.given_name.as_deref()),
                        people::family_name.eq(c.family_name.as_deref()),
                        people::company.eq(c.company.as_deref()),
                        people::job_title.eq(c.job_title.as_deref()),
                        people::phones_json.eq(&phones_json),
                        people::emails_json.eq(&emails_json),
                        people::device_note.eq(device_note),
                        people::last_touch_at.eq(last_at),
                        people::last_touch_channel.eq(last_ch),
                    ))
                    .execute(tx)?;
            } else {
                diesel::insert_into(people::table)
                    .values(NewPersonRow {
                        lookup_key: &c.lookup_key,
                        display_name: &c.name,
                        given_name: c.given_name.as_deref(),
                        family_name: c.family_name.as_deref(),
                        company: c.company.as_deref(),
                        job_title: c.job_title.as_deref(),
                        phones_json: &phones_json,
                        emails_json: &emails_json,
                        device_note,
                        last_touch_at: last_at,
                        last_touch_channel: last_ch,
                    })
                    .execute(tx)?;
            }
        }
        adopt_orphans(tx, contacts)
    })
    .map_err(err)?;

    Ok(())
}

/// Android can give a contact a new lookup key (after a merge or an account sync), which
/// leaves the row under the old key behind: no longer on the phone, so never touched again.
/// Such a row's Relay fields (check-in cadence, note, tags, reminders, touchpoints) move to
/// the contact that now has its number, or its email, and the row goes. A leftover row with
/// nothing of the user's on it goes too; one with Relay fields and no clear successor stays.
fn adopt_orphans(tx: &mut SqliteConnection, contacts: &[DeviceContact]) -> QueryResult<()> {
    let on_device: HashSet<&str> = contacts.iter().map(|c| c.lookup_key.as_str()).collect();
    let mut by_phone: HashMap<String, Vec<&DeviceContact>> = HashMap::new();
    let mut by_email: HashMap<String, Vec<&DeviceContact>> = HashMap::new();
    for c in contacts {
        for sfx in c.phones.iter().filter_map(|p| phone_suffix(p)) {
            by_phone.entry(sfx).or_default().push(c);
        }
        for email in &c.emails {
            by_email.entry(email.trim().to_lowercase()).or_default().push(c);
        }
    }

    let rows = people::table.select(PersonRow::as_select()).load(tx)?;
    for orphan in rows.iter().filter(|r| !on_device.contains(r.lookup_key.as_str())) {
        let phones: Vec<String> = serde_json::from_str(&orphan.phones_json).unwrap_or_default();
        let emails: Vec<String> = serde_json::from_str(&orphan.emails_json).unwrap_or_default();
        let mut candidates: Vec<&DeviceContact> = phones
            .iter()
            .filter_map(|p| phone_suffix(p))
            .filter_map(|sfx| by_phone.get(&sfx))
            .flatten()
            .copied()
            .collect();
        if candidates.is_empty() {
            candidates = emails
                .iter()
                .filter_map(|e| by_email.get(&e.trim().to_lowercase()))
                .flatten()
                .copied()
                .collect();
        }
        candidates.sort_by(|a, b| a.lookup_key.cmp(&b.lookup_key));
        candidates.dedup_by(|a, b| a.lookup_key == b.lookup_key);
        if candidates.len() > 1 {
            // A shared number (a household, a switchboard): the name decides.
            let name = orphan.display_name.trim().to_lowercase();
            candidates.retain(|c| c.name.trim().to_lowercase() == name);
        }

        let old = orphan.lookup_key.as_str();
        if let [successor] = candidates[..] {
            let new = successor.lookup_key.as_str();
            let (days, note, last_at, last_ch) = people::table
                .find(new)
                .select((
                    people::checkin_days,
                    people::personal_note,
                    people::last_touch_at,
                    people::last_touch_channel,
                ))
                .first::<(Option<i32>, String, Option<i64>, Option<String>)>(tx)?;
            let theirs = orphan.personal_note.trim();
            let note = if note.trim().is_empty() {
                orphan.personal_note.clone()
            } else if theirs.is_empty() || note.contains(theirs) {
                note
            } else {
                format!("{note}\n\n{theirs}")
            };
            let (last_at, last_ch) = if orphan.last_touch_at > last_at {
                (orphan.last_touch_at, orphan.last_touch_channel.clone())
            } else {
                (last_at, last_ch)
            };
            diesel::update(people::table.find(new))
                .set((
                    people::checkin_days.eq(days.or(orphan.checkin_days)),
                    people::personal_note.eq(note),
                    people::last_touch_at.eq(last_at),
                    people::last_touch_channel.eq(last_ch),
                ))
                .execute(tx)?;
            let tag_ids = person_tags::table
                .filter(person_tags::lookup_key.eq(old))
                .select(person_tags::tag_id)
                .load::<i32>(tx)?;
            for tag_id in tag_ids {
                diesel::insert_or_ignore_into(person_tags::table)
                    .values((person_tags::lookup_key.eq(new), person_tags::tag_id.eq(tag_id)))
                    .execute(tx)?;
            }
            diesel::update(reminders::table.filter(reminders::lookup_key.eq(old)))
                .set(reminders::lookup_key.eq(new))
                .execute(tx)?;
            diesel::update(touchpoints::table.filter(touchpoints::lookup_key.eq(old)))
                .set(touchpoints::lookup_key.eq(new))
                .execute(tx)?;
        } else {
            let tagged: i64 = person_tags::table.filter(person_tags::lookup_key.eq(old)).count().get_result(tx)?;
            let reminded: i64 = reminders::table.filter(reminders::lookup_key.eq(old)).count().get_result(tx)?;
            let logged: i64 = touchpoints::table.filter(touchpoints::lookup_key.eq(old)).count().get_result(tx)?;
            let kept = orphan.checkin_days.is_some() || !orphan.personal_note.trim().is_empty();
            if kept || tagged + reminded + logged > 0 {
                continue;
            }
        }
        diesel::delete(person_tags::table.filter(person_tags::lookup_key.eq(old))).execute(tx)?;
        diesel::delete(people::table.find(old)).execute(tx)?;
    }
    Ok(())
}

pub fn load_snapshot(
    conn: &mut SqliteConnection,
    permissions: PermissionStatus,
) -> DbResult<AppSnapshotDto> {

    let person_rows = people::table
        .order(people::display_name.asc())
        .select(PersonRow::as_select())
        .load(conn)
        .map_err(err)?;

    let tag_rows = tags::table
        .order(tags::name.asc())
        .select(TagRow::as_select())
        .load(conn)
        .map_err(err)?;

    let person_tag_rows = person_tags::table
        .select(PersonTagRow::as_select())
        .load(conn)
        .map_err(err)?;

    let reminder_rows = reminders::table
        .order((reminders::completed.asc(), reminders::id.desc()))
        .select(ReminderRow::as_select())
        .load(conn)
        .map_err(err)?;

    let tag_name_by_id: HashMap<i32, String> = tag_rows
        .iter()
        .map(|t| (t.id, t.name.clone()))
        .collect();

    let mut tags_by_person: HashMap<String, Vec<String>> = HashMap::new();
    for pt in person_tag_rows {
        if let Some(name) = tag_name_by_id.get(&pt.tag_id) {
            tags_by_person
                .entry(pt.lookup_key)
                .or_default()
                .push(name.clone());
        }
    }
    for list in tags_by_person.values_mut() {
        list.sort();
    }

    let name_by_key: HashMap<&str, &str> = person_rows
        .iter()
        .map(|p| (p.lookup_key.as_str(), p.display_name.as_str()))
        .collect();

    let mut signal_threads = crate::signal_index::person_threads(conn)?;

    let people_dtos = person_rows
        .iter()
        .map(|p| {
            let phones: Vec<String> = serde_json::from_str(&p.phones_json).unwrap_or_default();
            let emails: Vec<String> = serde_json::from_str(&p.emails_json).unwrap_or_default();
            // "Days since" and "check-in due" are worked out in the UI, in calendar days of
            // the phone's own time zone, from last_touch_at.
            PersonSummaryDto {
                lookup_key: p.lookup_key.clone(),
                display_name: p.display_name.clone(),
                company: p.company.clone().unwrap_or_default(),
                job_title: p.job_title.clone().unwrap_or_default(),
                phones,
                emails,
                device_note: p.device_note.clone(),
                personal_note: p.personal_note.clone(),
                checkin_days: p.checkin_days,
                last_touch_at: p.last_touch_at,
                last_touch_channel: p.last_touch_channel.clone().unwrap_or_default(),
                tags: tags_by_person.remove(&p.lookup_key).unwrap_or_default(),
                signal_thread: signal_threads.remove(&p.lookup_key),
            }
        })
        .collect();

    let reminder_dtos = reminder_rows
        .into_iter()
        .map(|r| {
            let person_name = r
                .lookup_key
                .as_deref()
                .and_then(|k| name_by_key.get(k).copied())
                .unwrap_or("")
                .to_string();
            ReminderDto {
                id: r.id,
                lookup_key: r.lookup_key,
                person_name,
                title: r.title,
                due_at: r.due_at,
                completed: r.completed != 0,
            }
        })
        .collect();

    let presets = cadence_presets::table
        .order(cadence_presets::days.asc())
        .select(cadence_presets::days)
        .load::<i32>(conn)
        .map_err(err)?;

    Ok(AppSnapshotDto {
        permissions,
        people: people_dtos,
        tags: tag_rows.into_iter().map(|t| t.name).collect(),
        reminders: reminder_dtos,
        cadence_presets: presets,
    })
}

pub fn phones_for_person(conn: &mut SqliteConnection, lookup_key: &str) -> DbResult<Vec<String>> {
    let raw: String = people::table
        .find(lookup_key)
        .select(people::phones_json)
        .first(conn)
        .map_err(err)?;
    Ok(serde_json::from_str(&raw).unwrap_or_default())
}

pub fn load_merged_timeline(
    conn: &mut SqliteConnection,
    lookup_key: &str,
    phone_events: Vec<ChannelEvent>,
) -> DbResult<Vec<TimelineEventDto>> {
    let logged = touchpoints::table
        .filter(touchpoints::lookup_key.eq(lookup_key))
        .order(touchpoints::at.desc())
        .select(TouchpointRow::as_select())
        .load(conn)
        .map_err(err)?;

    let mut events: Vec<TimelineEventDto> = Vec::with_capacity(phone_events.len() + logged.len());

    for (idx, ev) in phone_events.into_iter().enumerate() {
        events.push(TimelineEventDto {
            id: format!("phone:{}:{}:{}", ev.channel, ev.at, idx),
            channel: ev.channel,
            kind: ev.kind,
            direction: ev.direction,
            at: ev.at,
            body: ev.body,
            duration_seconds: ev.duration_seconds,
        });
    }

    for row in logged {
        events.push(TimelineEventDto {
            id: format!("logged:{}", row.id),
            channel: "log".into(),
            kind: row.kind,
            direction: "logged".into(),
            at: row.at,
            body: row.body,
            duration_seconds: 0,
        });
    }

    events.sort_by(|a, b| b.at.cmp(&a.at));
    Ok(events)
}

pub fn set_checkin(
    conn: &mut SqliteConnection,
    lookup_key: &str,
    days: Option<i32>,
) -> DbResult<()> {
    let normalized = days.filter(|&d| d > 0);
    diesel::update(people::table.find(lookup_key))
        .set(people::checkin_days.eq(normalized))
        .execute(conn)
        .map_err(err)?;
    Ok(())
}

pub fn add_cadence_preset(conn: &mut SqliteConnection, days: i32) -> DbResult<()> {
    if !(1..=MAX_CADENCE_DAYS).contains(&days) {
        return Err(format!("A check-in preset must be between 1 and {MAX_CADENCE_DAYS} days"));
    }
    diesel::insert_or_ignore_into(cadence_presets::table)
        .values(cadence_presets::days.eq(days))
        .execute(conn)
        .map_err(err)?;
    Ok(())
}

/// Removes a preset. People already on that cadence keep it.
pub fn remove_cadence_preset(conn: &mut SqliteConnection, days: i32) -> DbResult<()> {
    diesel::delete(cadence_presets::table.find(days))
        .execute(conn)
        .map_err(err)?;
    Ok(())
}

/// The person page no longer edits notes (the log is used instead); the column stays,
/// and moves along with the person when Android renames a contact's key.
#[cfg(test)]
pub fn save_note(conn: &mut SqliteConnection, lookup_key: &str, note: &str) -> DbResult<()> {
    diesel::update(people::table.find(lookup_key))
        .set(people::personal_note.eq(note.trim()))
        .execute(conn)
        .map_err(err)?;
    Ok(())
}

pub fn add_tag(conn: &mut SqliteConnection, lookup_key: &str, raw_tag: &str) -> DbResult<()> {
    let tag_name = raw_tag.trim();
    if tag_name.is_empty() {
        return Err("Tag name cannot be empty.".into());
    }
    conn.transaction::<_, diesel::result::Error, _>(|tx| {
        // Reuse an existing tag whatever its letter case, so "family" joins "Family".
        let wanted = tag_name.to_lowercase();
        let existing: Option<TagRow> = tags::table
            .select(TagRow::as_select())
            .load(tx)?
            .into_iter()
            .find(|t| t.name.to_lowercase() == wanted);
        let tag_id = match existing {
            Some(t) => t.id,
            None => {
                let inserted: TagRow = diesel::insert_into(tags::table)
                    .values(NewTagRow { name: tag_name })
                    .returning(TagRow::as_returning())
                    .get_result(tx)?;
                inserted.id
            }
        };
        diesel::insert_or_ignore_into(person_tags::table)
            .values(PersonTagRow {
                lookup_key: lookup_key.to_string(),
                tag_id,
            })
            .execute(tx)?;
        Ok(())
    })
    .map_err(err)?;
    Ok(())
}

pub fn remove_tag(conn: &mut SqliteConnection, lookup_key: &str, tag_name: &str) -> DbResult<()> {
    if let Some(tag) = tags::table
        .filter(tags::name.eq(tag_name.trim()))
        .select(TagRow::as_select())
        .first(conn)
        .optional()
        .map_err(err)?
    {
        diesel::delete(
            person_tags::table
                .filter(person_tags::lookup_key.eq(lookup_key))
                .filter(person_tags::tag_id.eq(tag.id)),
        )
        .execute(conn)
        .map_err(err)?;
    }
    Ok(())
}

/// What logging a touchpoint did, so it can be taken back (see `undo_touchpoint`).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct LoggedTouch {
    pub id: i32,
    pub at: i64,
    /// The person's latest touch before this one, when this one replaced it.
    pub replaced: Option<(Option<i64>, Option<String>)>,
}

pub fn log_touchpoint(conn: &mut SqliteConnection, input: &LogTouchpointInput) -> DbResult<LoggedTouch> {
    let body = input.body.trim();
    if body.is_empty() {
        return Err("Touchpoint note cannot be empty.".into());
    }
    let kind = if input.kind.trim().is_empty() {
        "logged"
    } else {
        input.kind.trim()
    };
    let now = now_ms();
    let at = input.at.map_or(now, |at| at.min(now));

    conn.transaction::<_, diesel::result::Error, _>(|tx| {
        let before = people::table
            .find(&input.lookup_key)
            .select((people::last_touch_at, people::last_touch_channel))
            .first::<(Option<i64>, Option<String>)>(tx)?;
        let id = diesel::insert_into(touchpoints::table)
            .values(NewTouchpointRow {
                lookup_key: &input.lookup_key,
                kind,
                body,
                at,
            })
            .returning(touchpoints::id)
            .get_result::<i32>(tx)?;

        // Logged after the fact: it's the latest touch only if nothing came since.
        let moved = diesel::update(
            people::table
                .find(&input.lookup_key)
                .filter(people::last_touch_at.is_null().or(people::last_touch_at.lt(at))),
        )
        .set((
            people::last_touch_at.eq(Some(at)),
            people::last_touch_channel.eq(Some(kind)),
        ))
        .execute(tx)?;
        Ok(LoggedTouch { id, at, replaced: (moved > 0).then_some(before) })
    })
    .map_err(|e| match e {
        diesel::result::Error::NotFound => "That person isn't in Relay.".to_string(),
        other => err(other),
    })
}

/// Takes a logged touchpoint back: removes it, and puts the person's latest touch back
/// to what it was if this touchpoint is still the latest.
pub fn undo_touchpoint(conn: &mut SqliteConnection, lookup_key: &str, logged: &LoggedTouch) -> DbResult<()> {
    conn.transaction::<_, diesel::result::Error, _>(|tx| {
        diesel::delete(touchpoints::table.find(logged.id)).execute(tx)?;
        if let Some((at, channel)) = &logged.replaced {
            diesel::update(people::table.find(lookup_key).filter(people::last_touch_at.eq(logged.at)))
                .set((people::last_touch_at.eq(at), people::last_touch_channel.eq(channel)))
                .execute(tx)?;
        }
        Ok(())
    })
    .map_err(err)
}

pub fn get_setting(conn: &mut SqliteConnection, key: &str) -> DbResult<Option<String>> {
    settings::table
        .find(key)
        .select(settings::value)
        .first::<String>(conn)
        .optional()
        .map_err(err)
}

/// Stores a setting; an empty value removes it.
pub fn set_setting(conn: &mut SqliteConnection, key: &str, value: &str) -> DbResult<()> {
    if value.is_empty() {
        diesel::delete(settings::table.find(key)).execute(conn).map_err(err)?;
    } else {
        diesel::replace_into(settings::table)
            .values((settings::key.eq(key), settings::value.eq(value)))
            .execute(conn)
            .map_err(err)?;
    }
    Ok(())
}

pub fn create_reminder(conn: &mut SqliteConnection, input: &CreateReminderInput) -> DbResult<i32> {
    let title = input.title.trim();
    if title.is_empty() {
        return Err("Reminder text cannot be empty.".into());
    }
    // Every reminder is about someone, and falls due on a day.
    let lookup_key = input
        .lookup_key
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or("A reminder needs a person.")?;
    let known: i64 = people::table
        .filter(people::lookup_key.eq(lookup_key))
        .count()
        .get_result(conn)
        .map_err(err)?;
    if known == 0 {
        return Err("That person isn't in Relay.".into());
    }
    let due_at = input.due_at.trim();
    if !is_due_at(due_at) {
        return Err("A reminder needs a due date.".into());
    }
    diesel::insert_into(reminders::table)
        .values(NewReminderRow {
            lookup_key: Some(lookup_key),
            title,
            due_at,
        })
        .returning(reminders::id)
        .get_result::<i32>(conn)
        .map_err(err)
}

/// When a reminder falls due: a day (`YYYY-MM-DD`), or a time on a day (`YYYY-MM-DDTHH:MM`).
pub fn is_due_at(s: &str) -> bool {
    match s.split_once('T') {
        None => is_iso_date(s),
        Some((date, time)) => {
            let clock = match time.split_once(':') {
                Some((h, m)) if h.len() == 2 && m.len() == 2 => h.parse::<u32>().ok().zip(m.parse::<u32>().ok()),
                _ => None,
            };
            is_iso_date(date) && clock.is_some_and(|(h, m)| h < 24 && m < 60)
        }
    }
}

/// A calendar date as `YYYY-MM-DD` (what a date input gives).
fn is_iso_date(s: &str) -> bool {
    let parts: Vec<&str> = s.split('-').collect();
    let num = |p: &str, len: usize| p.len() == len && p.bytes().all(|b| b.is_ascii_digit());
    if parts.len() != 3 || !num(parts[0], 4) || !num(parts[1], 2) || !num(parts[2], 2) {
        return false;
    }
    let (month, day): (u32, u32) = (parts[1].parse().unwrap_or(0), parts[2].parse().unwrap_or(0));
    (1..=12).contains(&month) && (1..=31).contains(&day)
}

pub fn update_reminder(conn: &mut SqliteConnection, input: &UpdateReminderInput) -> DbResult<()> {
    let title = input.title.trim();
    if title.is_empty() {
        return Err("Reminder text cannot be empty.".into());
    }
    let due_at = input.due_at.trim();
    if !is_due_at(due_at) {
        return Err("A reminder needs a due date.".into());
    }
    let current: Option<String> = reminders::table
        .find(input.id)
        .select(reminders::due_at)
        .first(conn)
        .optional()
        .map_err(err)?;
    let Some(current) = current else {
        return Err("That reminder no longer exists.".into());
    };
    // The reminder page only moves the day; a time of day the reminder already has stays.
    let due_at = match (due_at.contains('T'), current.split_once('T')) {
        (false, Some((_, time))) => format!("{due_at}T{time}"),
        _ => due_at.to_string(),
    };
    diesel::update(reminders::table.find(input.id))
        .set((reminders::title.eq(title), reminders::due_at.eq(due_at)))
        .execute(conn)
        .map_err(err)?;
    Ok(())
}

pub fn delete_reminder(conn: &mut SqliteConnection, id: i32) -> DbResult<()> {
    diesel::delete(reminders::table.find(id))
        .execute(conn)
        .map_err(err)?;
    Ok(())
}

pub fn toggle_reminder(conn: &mut SqliteConnection, id: i32) -> DbResult<()> {
    let current: i32 = reminders::table
        .find(id)
        .select(reminders::completed)
        .first(conn)
        .map_err(err)?;
    let next = if current == 0 { 1 } else { 0 };
    diesel::update(reminders::table.find(id))
        .set(reminders::completed.eq(next))
        .execute(conn)
        .map_err(err)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chat_touches_by_name_need_a_unique_match() {
        let mut conn = open_in_memory().expect("open in-memory db");
        let now = now_ms();
        let contact = |key: &str, name: &str| DeviceContact {
            lookup_key: key.into(),
            name: name.into(),
            given_name: None,
            family_name: None,
            phones: vec![],
            emails: vec![],
            company: None,
            job_title: None,
            note: None,
        };
        let contacts = vec![contact("a", "Kristine Gye"), contact("b", "Sam"), contact("c", "sam")];
        sync_device_data(&mut conn, &contacts, &[]).expect("sync");
        record_named_touches(
            &mut conn,
            &[
                ("kristine gye ".into(), now - DAY_MS, "messenger".into()),
                ("Sam".into(), now, "messenger".into()),
            ],
        )
        .expect("touches");
        let touched: Vec<(String, Option<i64>, Option<String>)> = people::table
            .select((people::lookup_key, people::last_touch_at, people::last_touch_channel))
            .order(people::lookup_key)
            .load(&mut conn)
            .expect("load");
        assert_eq!(touched[0], ("a".into(), Some(now - DAY_MS), Some("messenger".into())));
        // Two people called Sam: neither is assumed.
        assert_eq!(touched[1].1, None);
        assert_eq!(touched[2].1, None);

        // A later contacts sync keeps the touch.
        sync_device_data(&mut conn, &contacts, &[]).expect("sync again");
        let kept: Option<i64> = people::table.find("a").select(people::last_touch_at).first(&mut conn).expect("a");
        assert_eq!(kept, Some(now - DAY_MS));
    }

    #[test]
    fn a_contact_with_a_new_lookup_key_adopts_its_old_rows() {
        let mut conn = open_in_memory().expect("open in-memory db");
        let now = now_ms();
        let contact = |key: &str, name: &str, phone: &str| DeviceContact {
            lookup_key: key.into(),
            name: name.into(),
            given_name: None,
            family_name: None,
            phones: vec![phone.into()],
            emails: vec![],
            company: None,
            job_title: None,
            note: None,
        };
        let touch = |at: i64| PhoneTouch { phone_suffix: "1620004".into(), at, channel: "sms".into() };

        // Thomas under his first key, last heard from long ago; and two people Relay knows
        // who then leave the phone: one with a note, one with nothing.
        let before = vec![
            contact("old", "thomas", "31 62 00 04"),
            contact("noted", "Gone", "+45 11 11 11 11"),
            contact("bare", "Gone too", "+45 22 22 22 22"),
        ];
        sync_device_data(&mut conn, &before, &[touch(now - 100 * DAY_MS)]).expect("sync");
        set_checkin(&mut conn, "old", Some(30)).expect("checkin");
        add_tag(&mut conn, "old", "Friends").expect("tag");
        save_note(&mut conn, "old", "New job").expect("note");
        save_note(&mut conn, "noted", "Keep me").expect("note");
        create_reminder(
            &mut conn,
            &CreateReminderInput { lookup_key: Some("old".into()), title: "Call".into(), due_at: "2026-12-20".into() },
        )
        .expect("reminder");

        // Android renames his key; a text goes out today.
        let after = vec![contact("new", "thomas", "+4531620004")];
        sync_device_data(&mut conn, &after, &[touch(now)]).expect("sync after the key changed");

        let snap = load_snapshot(&mut conn, PermissionStatus::default()).expect("snapshot");
        let keys: Vec<&str> = snap.people.iter().map(|p| p.lookup_key.as_str()).collect();
        assert_eq!(keys, vec!["noted", "new"]);
        let thomas = &snap.people[1];
        assert_eq!(thomas.checkin_days, Some(30));
        assert_eq!(thomas.last_touch_at, Some(now));
        assert_eq!(thomas.personal_note, "New job");
        assert_eq!(thomas.tags, vec!["Friends".to_string()]);
        assert_eq!(snap.reminders[0].lookup_key.as_deref(), Some("new"));
    }

    #[test]
    fn sync_checkins_tags_touchpoints_and_reminders() {
        let mut conn = open_in_memory().expect("open in-memory db");
        let now = now_ms();

        let contacts = vec![DeviceContact {
            lookup_key: "k1".into(),
            name: "Freja Lindholm".into(),
            given_name: Some("Freja".into()),
            family_name: Some("Lindholm".into()),
            phones: vec!["+45 20 41 88 12".into()],
            emails: vec!["freja@nordic.dk".into()],
            company: Some("Nordic Studio".into()),
            job_title: Some("Partner".into()),
            note: None,
        }];
        let touches = vec![PhoneTouch {
            phone_suffix: "0418812".into(),
            at: now - 10 * DAY_MS,
            channel: "sms".into(),
        }];

        sync_device_data(&mut conn, &contacts, &touches).expect("sync");
        set_checkin(&mut conn, "k1", Some(7)).expect("set checkin");
        add_tag(&mut conn, "k1", "Design").expect("add tag");
        add_tag(&mut conn, "k1", " design ").expect("same tag, other case");
        save_note(&mut conn, "k1", "Prefers morning coffee").expect("save note");
        create_reminder(
            &mut conn,
            &CreateReminderInput {
                lookup_key: Some("k1".into()),
                title: "Send prototype link".into(),
                due_at: "2026-12-11".into(),
            },
        )
        .expect("create reminder");
        for (key, due, why) in [
            (None, "2026-12-11", "no person"),
            (Some("nobody"), "2026-12-11", "unknown person"),
            (Some("k1"), "", "no date"),
            (Some("k1"), "Friday", "not a date"),
            (Some("k1"), "2026-13-01", "no such month"),
        ] {
            let made = create_reminder(
                &mut conn,
                &CreateReminderInput {
                    lookup_key: key.map(Into::into),
                    title: "Milk".into(),
                    due_at: due.into(),
                },
            );
            assert!(made.is_err(), "accepted a reminder with {why}");
        }

        let snap = load_snapshot(&mut conn, PermissionStatus::default()).expect("load");
        assert_eq!(snap.people.len(), 1);
        assert_eq!(snap.people[0].checkin_days, Some(7));
        assert_eq!(snap.people[0].last_touch_at, Some(now - 10 * DAY_MS));
        assert_eq!(snap.people[0].tags, vec!["Design"]);
        assert_eq!(snap.people[0].personal_note, "Prefers morning coffee");
        assert_eq!(snap.reminders.len(), 1);
        assert_eq!(snap.reminders[0].person_name, "Freja Lindholm");

        // A reminder can be reworded and moved to another day, but not emptied or undated.
        let id = snap.reminders[0].id;
        for (title, due_at) in [("", "2026-12-24"), ("Ask about the trip", "soon")] {
            let changed = update_reminder(
                &mut conn,
                &UpdateReminderInput { id, title: title.into(), due_at: due_at.into() },
            );
            assert!(changed.is_err(), "accepted {title:?} due {due_at:?}");
        }
        update_reminder(
            &mut conn,
            &UpdateReminderInput { id, title: " Ask about the trip ".into(), due_at: "2026-12-24".into() },
        )
        .expect("update reminder");
        assert!(update_reminder(
            &mut conn,
            &UpdateReminderInput { id: id + 1000, title: "Gone".into(), due_at: "2026-12-24".into() },
        )
        .is_err());
        let snap = load_snapshot(&mut conn, PermissionStatus::default()).expect("reload");
        assert_eq!(snap.reminders[0].title, "Ask about the trip");
        assert_eq!(snap.reminders[0].due_at, "2026-12-24");

        create_reminder(
            &mut conn,
            &CreateReminderInput { lookup_key: Some("k1".into()), title: "Scratch".into(), due_at: "2026-12-30".into() },
        )
        .expect("second reminder");
        let snap = load_snapshot(&mut conn, PermissionStatus::default()).expect("reload");
        let scratch = snap.reminders.iter().find(|r| r.title == "Scratch").expect("scratch").id;
        update_reminder(
            &mut conn,
            &UpdateReminderInput { id: scratch, title: "Scratch".into(), due_at: "2026-12-30T15:00".into() },
        )
        .expect("set a time");
        update_reminder(
            &mut conn,
            &UpdateReminderInput { id: scratch, title: "Scratch".into(), due_at: "2026-12-31".into() },
        )
        .expect("move the day");
        let moved: String = reminders::table.find(scratch).select(reminders::due_at).first(&mut conn).unwrap();
        assert_eq!(moved, "2026-12-31T15:00");
        delete_reminder(&mut conn, scratch).expect("delete reminder");
        let snap = load_snapshot(&mut conn, PermissionStatus::default()).expect("reload");
        assert_eq!(snap.reminders.len(), 1);
        assert_eq!(snap.reminders[0].id, id);

        log_touchpoint(
            &mut conn,
            &LogTouchpointInput {
                lookup_key: "k1".into(),
                kind: "logged".into(),
                body: "Caught up at Prolog".into(),
                at: None,
            },
        )
        .expect("log touchpoint");

        let snap = load_snapshot(&mut conn, PermissionStatus::default()).expect("reload");
        assert!(snap.people[0].last_touch_at.unwrap() >= now);
        assert_eq!(snap.people[0].last_touch_channel, "logged");

        // Logged after the fact: recorded, but the newer touch stays the latest.
        log_touchpoint(
            &mut conn,
            &LogTouchpointInput {
                lookup_key: "k1".into(),
                kind: "logged".into(),
                body: "Lunch last week".into(),
                at: Some(now - 7 * DAY_MS),
            },
        )
        .expect("log earlier touchpoint");
        let snap = load_snapshot(&mut conn, PermissionStatus::default()).expect("reload");
        assert!(snap.people[0].last_touch_at.unwrap() >= now);
        let timeline = load_merged_timeline(&mut conn, "k1", vec![]).expect("timeline");
        assert!(timeline.iter().any(|e| e.body == "Lunch last week" && e.at == now - 7 * DAY_MS));

        assert_eq!(snap.cadence_presets, vec![7, 14, 30, 90]);
        add_cadence_preset(&mut conn, 21).expect("add preset");
        add_cadence_preset(&mut conn, 21).expect("adding twice is a no-op");
        remove_cadence_preset(&mut conn, 7).expect("remove preset");
        assert!(add_cadence_preset(&mut conn, 0).is_err());
        let snap = load_snapshot(&mut conn, PermissionStatus::default()).expect("presets");
        assert_eq!(snap.cadence_presets, vec![14, 21, 30, 90]);
        // Removing the 7-day preset leaves the person's 7-day cadence alone.
        assert_eq!(snap.people[0].checkin_days, Some(7));

        let timeline = load_merged_timeline(&mut conn, "k1", vec![]).expect("timeline");
        assert_eq!(timeline.len(), 2);
        // Newest first: the backdated lunch comes after.
        assert_eq!(timeline[0].body, "Caught up at Prolog");
        assert_eq!(timeline[1].body, "Lunch last week");
    }
}
