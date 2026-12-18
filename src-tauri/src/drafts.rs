//! Mass texts: one message per person, written by the operator's model for a purpose the
//! user gives ("wish them a merry Christmas", "invite them to my birthday on the 10th").
//! The user reads each one, edits it if they like, and sends it themselves.
//!
//! What leaves the phone, per person: the purpose, the channel, and the person's name,
//! company, job title, tags, the note on their contact card, when and on which channel
//! the user was last in touch, and the notes of their latest logged touchpoints. Message
//! texts never do.

use std::sync::Mutex;

use diesel::prelude::*;
use diesel::sqlite::SqliteConnection;
use serde_json::{json, Value};

use crate::agent::{self, Backend, Clock};
use crate::db::{err, DbResult};
use crate::schema::{people, person_tags, tags, touchpoints};

/// The channels a mass text can go out on.
pub const CHANNELS: [&str; 5] = ["sms", "whatsapp", "signal", "messenger", "email"];

/// How many of a person's latest logged touchpoints the model sees.
const TOUCHPOINTS_SHOWN: i64 = 3;
/// The contact card's note is cut to this many characters.
const NOTE_CHARS: usize = 500;
/// The purpose is cut to this many characters.
const PURPOSE_CHARS: usize = 2000;
/// Enough for a long email; a text is far shorter.
const MAX_TOKENS: u32 = 1200;

fn channel_name(channel: &str) -> &'static str {
    match channel {
        "whatsapp" => "WhatsApp",
        "signal" => "Signal",
        "messenger" => "Messenger",
        "email" => "email",
        _ => "SMS",
    }
}

fn channel_style(channel: &str) -> &'static str {
    match channel {
        "email" => {
            "An email. Put the subject on the first line as \"Subject: …\", then an empty line, then \
the body: a greeting, a few short paragraphs at most, and a sign-off without a name."
        }
        "sms" => "A text message (SMS): one to three sentences, no subject, no sign-off.",
        _ => "A chat message: short and natural, as people write in chats. No subject, no sign-off.",
    }
}

fn cut(text: &str, chars: usize) -> String {
    let text = text.trim();
    match text.char_indices().nth(chars) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text.to_string(),
    }
}

fn system_prompt(clock: Clock, channel: &str) -> String {
    format!(
        "You write one message from the user to one person in their contacts. The user is sending a \
similar message to several people and wants each one written for its person. The user reads it, may \
change it, and sends it themselves on {channel}.

Today is {weekday} {date} where the user is.

How to write it:
- Do what the purpose says. It is the user's own words about what the message should do.
- Write in the language the purpose is written in.
- Write as the user, in the first person, to this one person. Greet them by first name, unless the \
purpose says otherwise.
- Make it fit the person from what you are told about them: how long since you were in touch, their \
tags (friend, family, colleague, client…), company and the notes. Use a detail only when it fits \
naturally; most messages need one at most, many none.
- Never make up facts, shared memories or plans that the purpose and the details don't give.
- No placeholders, brackets or blanks to fill in. No Markdown.
- {style}
- Answer with the message only: no quotes around it, nothing before or after it.",
        channel = channel_name(channel),
        weekday = agent::weekday(clock.today()),
        date = agent::iso_date(clock.today()),
        style = channel_style(channel),
    )
}

/// What the model is told about the person.
fn person_details(conn: &mut SqliteConnection, clock: Clock, lookup_key: &str) -> DbResult<Value> {
    let (name, given, company, job, note, last_at, last_channel) = people::table
        .find(lookup_key)
        .select((
            people::display_name,
            people::given_name,
            people::company,
            people::job_title,
            people::device_note,
            people::last_touch_at,
            people::last_touch_channel,
        ))
        .first::<(String, Option<String>, Option<String>, Option<String>, String, Option<i64>, Option<String>)>(conn)
        .optional()
        .map_err(err)?
        .ok_or("That person is no longer in Contacts.")?;
    let tag_names = person_tags::table
        .inner_join(tags::table)
        .filter(person_tags::lookup_key.eq(lookup_key))
        .select(tags::name)
        .order(tags::name.asc())
        .load::<String>(conn)
        .map_err(err)?;
    let logged = touchpoints::table
        .filter(touchpoints::lookup_key.eq(lookup_key))
        .order(touchpoints::at.desc())
        .limit(TOUCHPOINTS_SHOWN)
        .select((touchpoints::kind, touchpoints::body, touchpoints::at))
        .load::<(String, String, i64)>(conn)
        .map_err(err)?;

    let mut out = json!({ "name": name });
    let o = out.as_object_mut().expect("object");
    let mut put = |key: &str, value: Option<String>| {
        if let Some(v) = value.map(|v| v.trim().to_string()).filter(|v| !v.is_empty()) {
            o.insert(key.into(), json!(v));
        }
    };
    put("first_name", given);
    put("company", company);
    put("job_title", job);
    put("contact_note", Some(cut(&note, NOTE_CHARS)));
    if !tag_names.is_empty() {
        o.insert("tags".into(), json!(tag_names));
    }
    match last_at {
        Some(at) => {
            o.insert("last_in_touch".into(), json!(clock.date(at)));
            o.insert("days_since_in_touch".into(), json!((clock.today() - clock.day(at)).max(0)));
            if let Some(channel) = last_channel.filter(|c| !c.is_empty()) {
                o.insert("last_in_touch_on".into(), json!(channel));
            }
        }
        None => {
            o.insert("last_in_touch".into(), json!("never, as far as Relay knows"));
        }
    }
    if !logged.is_empty() {
        let notes: Vec<Value> = logged
            .into_iter()
            .map(|(kind, body, at)| json!({ "date": clock.date(at), "channel": kind, "note": cut(&body, NOTE_CHARS) }))
            .collect();
        o.insert("logged_touchpoints".into(), json!(notes));
    }
    Ok(out)
}

/// The message as the model wrote it, without the quotes or code fence some models add.
fn clean(text: &str) -> String {
    let mut t = text.trim();
    if let Some(inner) = t.strip_prefix("```").and_then(|s| s.strip_suffix("```")) {
        // A fence may name a language on its first line.
        t = inner.split_once('\n').map_or(inner, |(first, rest)| if first.contains(' ') { inner } else { rest }).trim();
    }
    for (open, close) in [('"', '"'), ('“', '”'), ('«', '»')] {
        if t.starts_with(open) && t.ends_with(close) && t.chars().count() > 1 {
            let inner = &t[open.len_utf8()..t.len() - close.len_utf8()];
            // Only when the quotes wrap the whole message, not two quoted bits.
            if !inner.contains(open) && !inner.contains(close) {
                t = inner.trim();
            }
        }
    }
    t.to_string()
}

/// Writes the message for one person. The request is counted in the operator's usage.
pub async fn draft(
    backend: &impl Backend,
    conn: &Mutex<SqliteConnection>,
    model: &str,
    clock: Clock,
    lookup_key: &str,
    purpose: &str,
    channel: &str,
) -> Result<String, String> {
    let purpose = purpose.trim();
    if purpose.is_empty() {
        return Err("Say what the message should do first.".into());
    }
    if !CHANNELS.contains(&channel) {
        return Err(format!("Relay can't send mass texts on \"{channel}\"."));
    }
    let lock = || conn.lock().map_err(|_| "Database lock poisoned".to_string());
    let person = person_details(&mut *lock()?, clock, lookup_key)?;
    let ask = json!({ "purpose": cut(purpose, PURPOSE_CHARS), "channel": channel_name(channel), "person": person });
    let body = json!({
        "model": model,
        "messages": [
            { "role": "system", "content": system_prompt(clock, channel) },
            { "role": "user", "content": ask.to_string() },
        ],
        "max_tokens": MAX_TOKENS,
        "usage": { "include": true },
    });
    let response = backend.chat(&body).await?;
    agent::record_usage(&mut *lock()?, model, &response, clock.now_ms)?;
    let text = response
        .pointer("/choices/0/message/content")
        .and_then(Value::as_str)
        .map(clean)
        .unwrap_or_default();
    if text.is_empty() {
        return Err("The model answered without a message. Try again.".into());
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::PhoneEvents;
    use crate::db;
    use crate::models::LogTouchpointInput;
    use tauri_plugin_relay_phone::models::DeviceContact;

    /// Answers every request with the same text, and keeps what it was sent.
    struct Fixed {
        reply: Result<Value, String>,
        sent: Mutex<Vec<Value>>,
    }

    impl Backend for Fixed {
        async fn chat(&self, body: &Value) -> Result<Value, String> {
            self.sent.lock().unwrap().push(body.clone());
            self.reply.clone()
        }

        async fn phone_events(&self, _phones: Vec<String>) -> PhoneEvents {
            PhoneEvents::default()
        }
    }

    fn answering(text: &str) -> Fixed {
        Fixed {
            reply: Ok(json!({
                "model": "test/model",
                "choices": [{ "message": { "role": "assistant", "content": text } }],
                "usage": { "prompt_tokens": 300, "completion_tokens": 40, "cost": 0.002 },
            })),
            sent: Mutex::new(vec![]),
        }
    }

    // Monday 14 December 2026, 10:00 in Copenhagen (UTC+1).
    fn clock() -> Clock {
        Clock { now_ms: agent::days_from_civil(2026, 12, 14) * 86_400_000 + 9 * 3_600_000, offset_minutes: 60 }
    }

    fn database() -> Mutex<SqliteConnection> {
        let mut conn = db::open_in_memory().expect("db");
        let contacts = vec![DeviceContact {
            lookup_key: "mona".into(),
            name: "Mona Jensen".into(),
            given_name: Some("Mona".into()),
            family_name: Some("Jensen".into()),
            phones: vec!["+45 11 11 11 11".into()],
            emails: vec![],
            company: Some("Acme".into()),
            job_title: None,
            note: Some("Met at the Aarhus meetup".into()),
        }];
        db::sync_device_data(&mut conn, &contacts, &[]).expect("sync");
        db::add_tag(&mut conn, "mona", "Friends").expect("tag");
        db::log_touchpoint(
            &mut conn,
            &LogTouchpointInput {
                lookup_key: "mona".into(),
                kind: "whatsapp".into(),
                body: "Talked about her new job".into(),
                at: Some(clock().now_ms - 3 * 86_400_000),
            },
        )
        .expect("touchpoint");
        Mutex::new(conn)
    }

    fn block_on<F: std::future::Future>(f: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(f)
    }

    #[test]
    fn writes_a_message_from_the_purpose_and_the_person() {
        let conn = database();
        let backend = answering("\"Hi Mona! Merry Christmas 🎄\"");
        let text = block_on(draft(&backend, &conn, "test/model", clock(), "mona", "Wish a merry Christmas", "sms"))
            .expect("draft");
        assert_eq!(text, "Hi Mona! Merry Christmas 🎄");

        let sent = backend.sent.lock().unwrap();
        let ask: Value = serde_json::from_str(sent[0]["messages"][1]["content"].as_str().unwrap()).unwrap();
        assert_eq!(ask["purpose"], "Wish a merry Christmas");
        assert_eq!(ask["channel"], "SMS");
        assert_eq!(ask["person"]["first_name"], "Mona");
        assert_eq!(ask["person"]["company"], "Acme");
        assert_eq!(ask["person"]["tags"], json!(["Friends"]));
        assert_eq!(ask["person"]["contact_note"], "Met at the Aarhus meetup");
        assert_eq!(ask["person"]["days_since_in_touch"], 3);
        assert_eq!(ask["person"]["logged_touchpoints"][0]["note"], "Talked about her new job");
        assert!(sent[0]["messages"][0]["content"].as_str().unwrap().contains("Monday 2026-12-14"));

        // Counted with the operator's cost.
        let usage = agent::usage(&mut conn.lock().unwrap(), clock().now_ms).unwrap();
        assert_eq!(usage.requests, 1);
        assert!((usage.total_cost - 0.002).abs() < 1e-9);
    }

    #[test]
    fn asks_for_a_subject_on_email_only() {
        let conn = database();
        let backend = answering("Subject: Merry Christmas\n\nHi Mona,");
        block_on(draft(&backend, &conn, "m", clock(), "mona", "Merry Christmas", "email")).unwrap();
        block_on(draft(&backend, &conn, "m", clock(), "mona", "Merry Christmas", "whatsapp")).unwrap();
        let sent = backend.sent.lock().unwrap();
        assert!(sent[0]["messages"][0]["content"].as_str().unwrap().contains("Subject:"));
        assert!(!sent[1]["messages"][0]["content"].as_str().unwrap().contains("Subject:"));
    }

    #[test]
    fn refuses_what_it_cannot_write() {
        let conn = database();
        let backend = answering("Hi");
        let run = |key: &str, purpose: &str, channel: &str| {
            block_on(draft(&backend, &conn, "m", clock(), key, purpose, channel))
        };
        assert!(run("mona", "  ", "sms").is_err());
        assert!(run("mona", "Hello", "pigeon").is_err());
        assert!(run("nobody", "Hello", "sms").is_err());
        assert!(backend.sent.lock().unwrap().is_empty());

        let silent = answering("   ");
        assert!(block_on(draft(&silent, &conn, "m", clock(), "mona", "Hello", "sms")).is_err());
    }

    #[test]
    fn cleans_what_models_wrap_messages_in() {
        assert_eq!(clean("  Hi Mona!  "), "Hi Mona!");
        assert_eq!(clean("“Hej Mona”"), "Hej Mona");
        assert_eq!(clean("```\nHi Mona\n```"), "Hi Mona");
        assert_eq!(clean("```text\nHi Mona\n```"), "Hi Mona");
        // Quotes inside the message stay.
        assert_eq!(clean("\"Hi\" she said, \"bye\""), "\"Hi\" she said, \"bye\"");
        assert_eq!(clean("Say \"hi\""), "Say \"hi\"");
    }

    #[test]
    fn cuts_long_text_on_a_character() {
        assert_eq!(cut("æøå", 2), "æø…");
        assert_eq!(cut("abc", 3), "abc");
    }
}
