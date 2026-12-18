//! The operator: an assistant you write to in plain words. It logs touchpoints, answers
//! questions about your relations and sets reminders, by calling tools that run here,
//! against Relay's own database. The model is reached through OpenRouter with the user's
//! own API key.
//!
//! What leaves the phone: what you write, and what the tools return: names, companies,
//! tags, cadences, dates, counts and the notes of logged touchpoints. Message texts never
//! do; the history tools count messages and drop their bodies here.

use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;

use diesel::prelude::*;
use diesel::sqlite::SqliteConnection;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::db::{self, err, DbResult, LoggedTouch};
use crate::models::{CreateReminderInput, LogTouchpointInput};
use crate::schema::{
    operator_actions, operator_conversations, operator_messages, operator_usage, people, person_tags, reminders, signal_messages, tags,
    touchpoints,
};

pub const DEFAULT_MODEL: &str = "anthropic/claude-opus-5.5";
pub const KEY_SETTING: &str = "openrouter_key";
pub const MODEL_SETTING: &str = "operator_model";
const ENDPOINT: &str = "https://openrouter.ai/api/v1/chat/completions";
const MODELS_ENDPOINT: &str = "https://openrouter.ai/api/v1/models";

const DAY_MS: i64 = 24 * 60 * 60 * 1000;
/// Tool rounds in one turn before the operator must answer.
const MAX_ROUNDS: usize = 12;
/// Messages of a conversation the model is sent; older turns are left out whole.
const MAX_HISTORY: usize = 60;

/// The phone's clock when the user wrote: the moment, and its offset from UTC.
#[derive(Debug, Clone, Copy)]
pub struct Clock {
    pub now_ms: i64,
    pub offset_minutes: i64,
}

impl Clock {
    fn local(&self, ms: i64) -> i64 {
        ms + self.offset_minutes * 60_000
    }

    pub(crate) fn day(&self, ms: i64) -> i64 {
        self.local(ms).div_euclid(DAY_MS)
    }

    pub(crate) fn today(&self) -> i64 {
        self.day(self.now_ms)
    }

    pub(crate) fn date(&self, ms: i64) -> String {
        iso_date(self.day(ms))
    }

    /// The moment of a local date and time of day.
    fn at(&self, day: i64, minutes: i64) -> i64 {
        day * DAY_MS + minutes * 60_000 - self.offset_minutes * 60_000
    }
}

/// Days since 1970-01-01 of a civil date (Howard Hinnant's days_from_civil).
pub(crate) fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

pub(crate) fn iso_date(days: i64) -> String {
    let (y, m, d) = civil_from_days(days);
    format!("{y:04}-{m:02}-{d:02}")
}

fn parse_date(s: &str) -> Result<i64, String> {
    let parts: Vec<i64> = s.trim().split('-').filter_map(|p| p.parse().ok()).collect();
    match parts[..] {
        [y, m, d] if s.trim().len() == 10 && (1..=12).contains(&m) && (1..=31).contains(&d) => {
            Ok(days_from_civil(y, m, d))
        }
        _ => Err(format!("\"{s}\" is not a date; write it as YYYY-MM-DD.")),
    }
}

/// Minutes into the day of `HH:MM`.
fn parse_time(s: &str) -> Result<i64, String> {
    let clock = s.trim().split_once(':').and_then(|(h, m)| h.parse::<i64>().ok().zip(m.parse::<i64>().ok()));
    match clock {
        Some((h, m)) if (0..24).contains(&h) && (0..60).contains(&m) => Ok(h * 60 + m),
        _ => Err(format!("\"{s}\" is not a time of day; write it as HH:MM.")),
    }
}

const WEEKDAYS: [&str; 7] = ["Thursday", "Friday", "Saturday", "Sunday", "Monday", "Tuesday", "Wednesday"];

pub(crate) fn weekday(day: i64) -> &'static str {
    WEEKDAYS[day.rem_euclid(7) as usize]
}

// --- Conversations, kept in the database ---

/// How to take back something the operator did.
#[derive(Debug, Clone, Serialize, Deserialize)]
enum Undo {
    Touchpoint { lookup_key: String, logged: LoggedTouch },
    Reminder { id: i32 },
    ReminderToggle { id: i32 },
    Checkin { lookup_key: String, before: Option<i32> },
}

#[derive(Debug, Clone, Serialize)]
pub struct ActionDto {
    pub id: i32,
    pub label: String,
    pub undone: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Reply {
    /// The conversation the line went to: a new one when none was named.
    pub conversation_id: i32,
    pub text: String,
    /// What this turn changed in Relay, each of which can be undone.
    pub actions: Vec<ActionDto>,
}

/// A conversation in the list of them.
#[derive(Debug, Clone, Serialize)]
pub struct ConversationSummary {
    pub id: i32,
    pub title: String,
    pub updated_at: i64,
}

/// A line of a conversation as the user sees it.
#[derive(Debug, Clone, Serialize)]
pub struct Entry {
    /// "you" or "operator".
    pub who: &'static str,
    pub text: String,
    pub actions: Vec<ActionDto>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ConversationDto {
    pub id: i32,
    pub title: String,
    pub entries: Vec<Entry>,
}

/// All conversations, the one last written in first.
pub fn conversations(conn: &mut SqliteConnection) -> DbResult<Vec<ConversationSummary>> {
    let rows = operator_conversations::table
        .order(operator_conversations::updated_at.desc())
        .select((operator_conversations::id, operator_conversations::title, operator_conversations::updated_at))
        .load::<(i32, String, i64)>(conn)
        .map_err(err)?;
    Ok(rows.into_iter().map(|(id, title, updated_at)| ConversationSummary { id, title, updated_at }).collect())
}

/// One conversation as it reads: what the user wrote, what the operator answered and did.
/// The tool calls in between, and notes to the model, are left out.
pub fn conversation(conn: &mut SqliteConnection, id: i32) -> DbResult<ConversationDto> {
    let title = operator_conversations::table
        .find(id)
        .select(operator_conversations::title)
        .first::<String>(conn)
        .optional()
        .map_err(err)?
        .ok_or("That conversation is gone.")?;
    let mut actions: HashMap<i32, Vec<ActionDto>> = HashMap::new();
    let done = operator_actions::table
        .filter(operator_actions::conversation_id.eq(id))
        .order(operator_actions::id.asc())
        .select((operator_actions::id, operator_actions::message_id, operator_actions::label, operator_actions::undone))
        .load::<(i32, i32, String, i32)>(conn)
        .map_err(err)?;
    for (action_id, message_id, label, undone) in done {
        actions.entry(message_id).or_default().push(ActionDto { id: action_id, label, undone: undone != 0 });
    }
    let rows = operator_messages::table
        .filter(operator_messages::conversation_id.eq(id))
        .order(operator_messages::id.asc())
        .select((operator_messages::id, operator_messages::kind, operator_messages::payload))
        .load::<(i32, String, String)>(conn)
        .map_err(err)?;
    let mut entries = Vec::new();
    for (message_id, kind, payload) in rows {
        let message: Value = serde_json::from_str(&payload).unwrap_or(Value::Null);
        let text = message.get("content").and_then(Value::as_str).unwrap_or("").trim().to_string();
        let done = actions.remove(&message_id).unwrap_or_default();
        match kind.as_str() {
            "user" => entries.push(Entry { who: "you", text, actions: vec![] }),
            "assistant" if message.get("tool_calls").and_then(Value::as_array).is_none_or(Vec::is_empty) => {
                entries.push(Entry { who: "operator", text, actions: done })
            }
            _ => {}
        }
    }
    Ok(ConversationDto { id, title, entries })
}

/// The messages of a conversation as the model gets them: the newest, from a user's line on.
fn history(conn: &mut SqliteConnection, id: i32) -> DbResult<Vec<Value>> {
    let payloads = operator_messages::table
        .filter(operator_messages::conversation_id.eq(id))
        .order(operator_messages::id.asc())
        .select(operator_messages::payload)
        .load::<String>(conn)
        .map_err(err)?;
    let mut messages: Vec<Value> = payloads.iter().filter_map(|p| serde_json::from_str(p).ok()).collect();
    if messages.len() > MAX_HISTORY {
        let from = messages.len() - MAX_HISTORY;
        let start = (from..messages.len()).find(|i| messages[*i]["role"] == "user").unwrap_or(messages.len());
        messages.drain(..start);
    }
    Ok(messages)
}

fn kind_of(message: &Value) -> &'static str {
    match message["role"].as_str() {
        Some("user") => "user",
        Some("tool") => "tool",
        _ => "assistant",
    }
}

/// A conversation is named by its first line.
fn title_of(text: &str) -> String {
    let line = text.lines().next().unwrap_or("").trim();
    if line.chars().count() <= 60 {
        line.to_string()
    } else {
        format!("{}…", line.chars().take(59).collect::<String>().trim_end())
    }
}

/// Saves a turn: its messages, and under the last of them what the operator did.
fn save_turn(
    conn: &mut SqliteConnection,
    conversation_id: Option<i32>,
    first_line: &str,
    messages: &[Value],
    done: Vec<(String, Undo)>,
    now: i64,
) -> DbResult<(i32, Vec<ActionDto>)> {
    conn.transaction::<_, diesel::result::Error, _>(|tx| {
        let conversation_id = match conversation_id {
            Some(id) => {
                diesel::update(operator_conversations::table.find(id))
                    .set(operator_conversations::updated_at.eq(now))
                    .execute(tx)?;
                id
            }
            None => diesel::insert_into(operator_conversations::table)
                .values((
                    operator_conversations::title.eq(title_of(first_line)),
                    operator_conversations::created_at.eq(now),
                    operator_conversations::updated_at.eq(now),
                ))
                .returning(operator_conversations::id)
                .get_result::<i32>(tx)?,
        };
        let mut last = 0;
        for message in messages {
            last = diesel::insert_into(operator_messages::table)
                .values((
                    operator_messages::conversation_id.eq(conversation_id),
                    operator_messages::kind.eq(kind_of(message)),
                    operator_messages::payload.eq(message.to_string()),
                    operator_messages::at.eq(now),
                ))
                .returning(operator_messages::id)
                .get_result::<i32>(tx)?;
        }
        let mut actions = Vec::with_capacity(done.len());
        for (label, undo) in done {
            let id = diesel::insert_into(operator_actions::table)
                .values((
                    operator_actions::conversation_id.eq(conversation_id),
                    operator_actions::message_id.eq(last),
                    operator_actions::label.eq(&label),
                    operator_actions::undo.eq(serde_json::to_string(&undo).unwrap_or_default()),
                ))
                .returning(operator_actions::id)
                .get_result::<i32>(tx)?;
            actions.push(ActionDto { id, label, undone: false });
        }
        Ok((conversation_id, actions))
    })
    .map_err(err)
}

/// Takes back one thing the operator did, whichever conversation it was in, and leaves
/// a note there for the model.
pub fn undo(conn: &mut SqliteConnection, action_id: i32) -> DbResult<()> {
    let (conversation_id, label, how, undone) = operator_actions::table
        .find(action_id)
        .select((operator_actions::conversation_id, operator_actions::label, operator_actions::undo, operator_actions::undone))
        .first::<(i32, String, String, i32)>(conn)
        .optional()
        .map_err(err)?
        .ok_or("Nothing to undo.")?;
    if undone != 0 {
        return Ok(());
    }
    match serde_json::from_str::<Undo>(&how).map_err(err)? {
        Undo::Touchpoint { lookup_key, logged } => db::undo_touchpoint(conn, &lookup_key, &logged)?,
        Undo::Reminder { id } => db::delete_reminder(conn, id)?,
        Undo::ReminderToggle { id } => db::toggle_reminder(conn, id)?,
        Undo::Checkin { lookup_key, before } => db::set_checkin(conn, &lookup_key, before)?,
    }
    diesel::update(operator_actions::table.find(action_id))
        .set(operator_actions::undone.eq(1))
        .execute(conn)
        .map_err(err)?;
    let note = json!({ "role": "user", "content": format!("(The user undid this: {label}.)") });
    diesel::insert_into(operator_messages::table)
        .values((
            operator_messages::conversation_id.eq(conversation_id),
            operator_messages::kind.eq("note"),
            operator_messages::payload.eq(note.to_string()),
            operator_messages::at.eq(db::now_ms()),
        ))
        .execute(conn)
        .map_err(err)?;
    Ok(())
}

/// Lets one line be answered at a time.
#[derive(Default)]
pub struct Operator {
    turn: tokio::sync::Mutex<()>,
}

// --- Reaching the model and the phone ---

/// A person's calls and texts as the phone knows them, without any message text.
#[derive(Debug, Clone, Default)]
pub struct PhoneEvents {
    pub events: Vec<Event>,
    /// Channels whose history was cut off at the newest N.
    pub truncated: Vec<&'static str>,
}

#[derive(Debug, Clone)]
pub struct Event {
    pub channel: String,
    /// "incoming", "outgoing" or "missed".
    pub direction: String,
    pub at: i64,
    pub duration_seconds: i64,
}

pub trait Backend {
    /// One chat completion: the request body in, the response body out.
    fn chat(&self, body: &Value) -> impl Future<Output = Result<Value, String>> + Send;
    fn phone_events(&self, phones: Vec<String>) -> impl Future<Output = PhoneEvents> + Send;
}

/// An HTTPS client for OpenRouter. Certificates are checked against Mozilla's roots,
/// compiled in, as Android's own store can't be read from here.
fn https_client() -> Result<reqwest::Client, String> {
    let roots = webpki_root_certs::TLS_SERVER_ROOT_CERTS
        .iter()
        .filter_map(|der| reqwest::Certificate::from_der(der.as_ref()).ok());
    reqwest::Client::builder()
        .tls_certs_only(roots)
        .connect_timeout(std::time::Duration::from_secs(20))
        .timeout(std::time::Duration::from_secs(180))
        .build()
        .map_err(err)
}

/// OpenRouter, over HTTPS.
pub struct OpenRouter {
    client: reqwest::Client,
    key: String,
}

impl OpenRouter {
    pub fn new(key: String) -> Result<Self, String> {
        Ok(Self { client: https_client()?, key })
    }

    pub async fn complete(&self, body: &Value) -> Result<Value, String> {
        let response = self
            .client
            .post(ENDPOINT)
            .bearer_auth(&self.key)
            .json(body)
            .send()
            .await
            .map_err(|e| {
                if e.is_timeout() {
                    "The operator took too long to answer. Try again.".to_string()
                } else {
                    format!("Couldn't reach OpenRouter: {e}")
                }
            })?;
        let status = response.status();
        let text = response.text().await.map_err(err)?;
        let parsed: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        // OpenRouter reports some failures with status 200 and an `error` object.
        if let Some(message) = parsed.pointer("/error/message").and_then(Value::as_str) {
            return Err(match status.as_u16() {
                401 => "OpenRouter didn't accept the API key. Check it in Settings.".to_string(),
                402 => "The OpenRouter account is out of credit.".to_string(),
                _ => format!("OpenRouter: {message}"),
            });
        }
        if !status.is_success() {
            return Err(format!("OpenRouter answered with an error ({status})."));
        }
        Ok(parsed)
    }
}

/// A model the operator can use, with OpenRouter's price in US dollars per million tokens.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ModelInfo {
    pub id: String,
    pub name: String,
    /// Per million tokens sent (the prompt).
    pub input_price: f64,
    /// Per million tokens written back.
    pub output_price: f64,
    pub context_length: i64,
}

/// OpenRouter's models that can call tools (the operator needs them), cheapest first
/// within each provider, providers by name. No API key is needed for the list.
pub async fn fetch_models() -> Result<Vec<ModelInfo>, String> {
    let response = https_client()?
        .get(MODELS_ENDPOINT)
        .send()
        .await
        .map_err(|e| format!("Couldn't reach OpenRouter for its models: {e}"))?;
    if !response.status().is_success() {
        return Err(format!("OpenRouter didn't list its models ({}).", response.status()));
    }
    let body: Value = response.json().await.map_err(err)?;
    Ok(parse_models(&body))
}

fn parse_models(body: &Value) -> Vec<ModelInfo> {
    // Prices are strings of dollars per token; "-1" marks routers with no fixed price.
    let price = |m: &Value, key: &str| -> Option<f64> {
        let p = m.pointer(&format!("/pricing/{key}"))?;
        let per_token = p.as_str().and_then(|s| s.parse::<f64>().ok()).or_else(|| p.as_f64())?;
        (per_token >= 0.0).then_some(per_token * 1_000_000.0)
    };
    let mut models: Vec<ModelInfo> = body["data"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter(|m| {
            m["supported_parameters"]
                .as_array()
                .is_some_and(|params| params.iter().any(|p| p.as_str() == Some("tools")))
        })
        .filter_map(|m| {
            let id = m["id"].as_str()?.to_string();
            Some(ModelInfo {
                name: m["name"].as_str().unwrap_or(&id).to_string(),
                input_price: price(m, "prompt")?,
                output_price: price(m, "completion")?,
                context_length: m["context_length"].as_i64().unwrap_or(0),
                id,
            })
        })
        .collect();
    models.sort_by(|a, b| {
        let provider = |m: &ModelInfo| m.id.split('/').next().unwrap_or("").to_string();
        provider(a)
            .cmp(&provider(b))
            .then(a.input_price.total_cmp(&b.input_price))
            .then(a.id.cmp(&b.id))
    });
    models
}

/// What the operator has cost, from what OpenRouter reported for each request.
#[derive(Debug, Clone, Serialize, Default, PartialEq)]
pub struct Usage {
    /// US dollars, all time.
    pub total_cost: f64,
    /// US dollars in the last 30 days.
    pub recent_cost: f64,
    pub requests: i64,
    pub prompt_tokens: i64,
    pub completion_tokens: i64,
    /// When the first counted request was made (ms), if any.
    pub since: Option<i64>,
    /// The cost per model, the most expensive first.
    pub by_model: Vec<ModelUsage>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ModelUsage {
    pub model: String,
    pub cost: f64,
    pub requests: i64,
}

/// Counts one request: its tokens and cost as OpenRouter reported them in `usage`.
pub(crate) fn record_usage(conn: &mut SqliteConnection, model: &str, response: &Value, now: i64) -> DbResult<()> {
    let Some(usage) = response.get("usage").filter(|u| u.is_object()) else {
        return Ok(());
    };
    let tokens = |key: &str| usage[key].as_i64().unwrap_or(0);
    // The model that answered, which OpenRouter names when a router picked it.
    let answered = response["model"].as_str().filter(|m| !m.is_empty()).unwrap_or(model);
    diesel::insert_into(operator_usage::table)
        .values((
            operator_usage::at.eq(now),
            operator_usage::model.eq(answered),
            operator_usage::prompt_tokens.eq(tokens("prompt_tokens")),
            operator_usage::completion_tokens.eq(tokens("completion_tokens")),
            operator_usage::cost.eq(usage["cost"].as_f64().unwrap_or(0.0)),
        ))
        .execute(conn)
        .map_err(err)?;
    Ok(())
}

pub fn usage(conn: &mut SqliteConnection, now: i64) -> DbResult<Usage> {
    let rows = operator_usage::table
        .select((
            operator_usage::at,
            operator_usage::model,
            operator_usage::prompt_tokens,
            operator_usage::completion_tokens,
            operator_usage::cost,
        ))
        .load::<(i64, String, i64, i64, f64)>(conn)
        .map_err(err)?;
    let mut out = Usage::default();
    let mut by_model: BTreeMap<String, (f64, i64)> = BTreeMap::new();
    for (at, model, prompt, completion, cost) in rows {
        out.total_cost += cost;
        if at >= now - 30 * DAY_MS {
            out.recent_cost += cost;
        }
        out.requests += 1;
        out.prompt_tokens += prompt;
        out.completion_tokens += completion;
        out.since = Some(out.since.map_or(at, |s| s.min(at)));
        let entry = by_model.entry(model).or_default();
        entry.0 += cost;
        entry.1 += 1;
    }
    out.by_model = by_model
        .into_iter()
        .map(|(model, (cost, requests))| ModelUsage { model, cost, requests })
        .collect();
    out.by_model.sort_by(|a, b| b.cost.total_cmp(&a.cost).then(b.requests.cmp(&a.requests)));
    Ok(out)
}

/// Forgets what the operator has cost so far: the count starts again from zero.
pub fn reset_usage(conn: &mut SqliteConnection) -> DbResult<()> {
    diesel::delete(operator_usage::table).execute(conn).map_err(err)?;
    Ok(())
}

// --- The tools ---

fn tool(name: &str, description: &str, properties: Value, required: &[&str]) -> Value {
    json!({
        "type": "function",
        "function": {
            "name": name,
            "description": description,
            "parameters": {
                "type": "object",
                "properties": properties,
                "required": required,
                "additionalProperties": false,
            },
        },
    })
}

fn tools() -> Value {
    let person = json!({ "type": "string", "description": "A person_id from find_people or list_people." });
    let date = |what: &str| json!({ "type": "string", "description": format!("{what}, as YYYY-MM-DD.") });
    let time = |what: &str| json!({ "type": "string", "description": format!("{what}, as HH:MM (24 hours). Leave out if not said.") });
    json!([
        tool(
            "find_people",
            "Find people in the user's contacts by name, company or tag. Call this before anything about a named person.",
            json!({ "query": { "type": "string", "description": "A name or part of one, a company, or a tag." } }),
            &["query"],
        ),
        tool(
            "list_people",
            "List people by how the relation stands. Returns the total that match and the first `limit`.",
            json!({
                "filter": {
                    "type": "string",
                    "enum": ["checkins_due", "with_checkin", "not_contacted_since", "contacted_within", "never_contacted", "everyone"],
                    "description": "checkins_due: past their check-in cadence. with_checkin: everyone who has a cadence. not_contacted_since / contacted_within: by the last contact, `days` ago. never_contacted: no contact known. everyone: all.",
                },
                "days": { "type": "integer", "description": "For not_contacted_since and contacted_within." },
                "tag": { "type": "string", "description": "Only people with this tag." },
                "limit": { "type": "integer", "description": "How many to return (default 30, at most 100)." },
            }),
            &["filter"],
        ),
        tool(
            "overview",
            "Numbers across all relations: how many people, how many with a check-in cadence, how many due, how many contacted in the last week, month, quarter and year, by which channel, and the people contacted most recently.",
            json!({}),
            &[],
        ),
        tool(
            "relationship_stats",
            "The history with one person: calls, texts (SMS), Signal messages and logged touchpoints, counted by channel, direction and month. No message text. WhatsApp and Messenger appear only as logged touchpoints.",
            json!({
                "person_id": person,
                "since_days": { "type": "integer", "description": "How far back to count (default 365)." },
            }),
            &["person_id"],
        ),
        tool(
            "list_reminders",
            "The user's open reminders, soonest first.",
            json!({}),
            &[],
        ),
        tool(
            "log_touchpoint",
            "Record that the user was in touch with someone (a chat, a call, a meeting). Counts as their latest contact if nothing came after.",
            json!({
                "person_id": person,
                "channel": { "type": "string", "description": "How: sms, calls, signal, whatsapp, messenger, email, met, or another short word." },
                "date": date("The day it happened (today or earlier)"),
                "time": time("When that day"),
                "note": { "type": "string", "description": "What it was, in the user's words and language, short. E.g. \"Chatted\"." },
            }),
            &["person_id", "channel", "date", "note"],
        ),
        tool(
            "set_reminder",
            "Set a reminder (an alarm) about a person, on a day or at a time on a day. It shows in Relay and in its notification when due.",
            json!({
                "person_id": person,
                "title": { "type": "string", "description": "What to be reminded of, in the user's words and language." },
                "date": date("The day it falls due"),
                "time": time("The time of day it falls due"),
            }),
            &["person_id", "title", "date"],
        ),
        tool(
            "complete_reminder",
            "Mark an open reminder as done.",
            json!({ "reminder_id": { "type": "integer", "description": "From list_reminders." } }),
            &["reminder_id"],
        ),
        tool(
            "set_checkin",
            "Set how often the user wants to be in touch with someone, in days; 0 turns it off.",
            json!({ "person_id": person, "days": { "type": "integer" } }),
            &["person_id", "days"],
        ),
    ])
}

fn system_prompt(clock: Clock) -> String {
    let today = clock.today();
    let minutes = clock.local(clock.now_ms).rem_euclid(DAY_MS) / 60_000;
    format!(
        "You are the operator in Relay, the user's personal switchboard for staying in touch with \
the people in their phone's contacts. The user writes short lines to you: to log that they were in \
touch with someone, to ask about their relations, or to be reminded of something.

It is {weekday} {date}, {hour:02}:{minute:02} where the user is.

How to work:
- People are known by person_id. Look a named person up with find_people before acting; never guess an id.
- When a name matches one person, or one is clearly meant (the only match the user has been in touch \
with, or an exact name), go ahead. When it is open which of several people is meant, ask, naming them.
- Act on what the user wrote without asking for confirmation: log_touchpoint, set_reminder, \
complete_reminder and set_checkin take effect at once, and the user can undo each with one tap.
- Work dates out from today: \"yesterday\", \"i fredags\", \"next Tuesday\". A touchpoint is today or \
earlier; a reminder is today or later.
- For questions, use list_people, overview and relationship_stats, and answer from what they return. \
Say so when the data can't answer: message texts are not available to you, and WhatsApp and Messenger \
are known only where the user logged them.
- Answer in the user's language, in a line or two; a short list when listing people. Plain text, no \
Markdown. After acting, say what you did in one line.",
        weekday = weekday(today),
        date = iso_date(today),
        hour = minutes / 60,
        minute = minutes % 60,
    )
}

#[derive(Debug, Clone)]
struct Person {
    key: String,
    name: String,
    company: String,
    phones: Vec<String>,
    checkin_days: Option<i32>,
    last_at: Option<i64>,
    last_channel: String,
    tags: Vec<String>,
}

impl Person {
    fn days_since(&self, clock: Clock) -> Option<i64> {
        self.last_at.map(|at| (clock.today() - clock.day(at)).max(0))
    }

    /// As Relay shows it: past the cadence in calendar days, or never in touch.
    fn due(&self, clock: Clock) -> bool {
        match self.checkin_days {
            Some(cadence) if cadence > 0 => self.days_since(clock).is_none_or(|days| days >= i64::from(cadence)),
            _ => false,
        }
    }

    fn json(&self, clock: Clock) -> Value {
        let mut out = json!({ "person_id": self.key, "name": self.name });
        let o = out.as_object_mut().expect("object");
        if !self.company.is_empty() {
            o.insert("company".into(), json!(self.company));
        }
        if !self.tags.is_empty() {
            o.insert("tags".into(), json!(self.tags));
        }
        if let Some(days) = self.checkin_days.filter(|d| *d > 0) {
            o.insert("checkin_every_days".into(), json!(days));
            o.insert("checkin_due".into(), json!(self.due(clock)));
        }
        match self.last_at {
            Some(at) => {
                o.insert("last_contact".into(), json!(clock.date(at)));
                o.insert("days_since_contact".into(), json!(self.days_since(clock)));
                if !self.last_channel.is_empty() {
                    o.insert("last_contact_channel".into(), json!(self.last_channel));
                }
            }
            None => {
                o.insert("last_contact".into(), Value::Null);
            }
        }
        out
    }
}

fn load_people(conn: &mut SqliteConnection) -> DbResult<Vec<Person>> {
    let mut tags_by_person: HashMap<String, Vec<String>> = HashMap::new();
    let tagged = person_tags::table
        .inner_join(tags::table)
        .select((person_tags::lookup_key, tags::name))
        .order(tags::name.asc())
        .load::<(String, String)>(conn)
        .map_err(err)?;
    for (key, name) in tagged {
        tags_by_person.entry(key).or_default().push(name);
    }
    let rows = people::table
        .order(people::display_name.asc())
        .select((
            people::lookup_key,
            people::display_name,
            people::company,
            people::phones_json,
            people::checkin_days,
            people::last_touch_at,
            people::last_touch_channel,
        ))
        .load::<(String, String, Option<String>, String, Option<i32>, Option<i64>, Option<String>)>(conn)
        .map_err(err)?;
    Ok(rows
        .into_iter()
        .map(|(key, name, company, phones, checkin_days, last_at, last_channel)| Person {
            tags: tags_by_person.remove(&key).unwrap_or_default(),
            key,
            name,
            company: company.unwrap_or_default(),
            phones: serde_json::from_str(&phones).unwrap_or_default(),
            checkin_days,
            last_at,
            last_channel: last_channel.unwrap_or_default(),
        })
        .collect())
}

fn person(conn: &mut SqliteConnection, key: &str) -> DbResult<Person> {
    load_people(conn)?
        .into_iter()
        .find(|p| p.key == key)
        .ok_or_else(|| "No such person_id. Look the person up with find_people.".to_string())
}

fn arg_str<'a>(args: &'a Value, name: &str) -> Result<&'a str, String> {
    args.get(name)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("Missing \"{name}\"."))
}

fn opt_str<'a>(args: &'a Value, name: &str) -> Option<&'a str> {
    args.get(name).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
}

fn opt_int(args: &Value, name: &str) -> Option<i64> {
    args.get(name).and_then(Value::as_i64)
}

fn find_people(conn: &mut SqliteConnection, clock: Clock, args: &Value) -> DbResult<Value> {
    let query = arg_str(args, "query")?.to_lowercase();
    let words: Vec<&str> = query.split_whitespace().collect();
    let mut matches: Vec<(u8, Person)> = load_people(conn)?
        .into_iter()
        .filter_map(|p| {
            let name = p.name.to_lowercase();
            let haystack = format!("{name} {} {}", p.company.to_lowercase(), p.tags.join(" ").to_lowercase());
            if !words.iter().all(|w| haystack.contains(w)) {
                return None;
            }
            let rank = if name == query {
                0
            } else if name.split_whitespace().any(|part| part == query) {
                1
            } else if name.contains(&query) {
                2
            } else {
                3
            };
            Some((rank, p))
        })
        .collect();
    // Best name match first; among equals, whoever the user was last in touch with.
    matches.sort_by(|(ra, a), (rb, b)| ra.cmp(rb).then(b.last_at.cmp(&a.last_at)).then(a.name.cmp(&b.name)));
    let total = matches.len();
    let shown: Vec<Value> = matches.iter().take(12).map(|(_, p)| p.json(clock)).collect();
    Ok(json!({ "matches": total, "people": shown }))
}

fn list_people(conn: &mut SqliteConnection, clock: Clock, args: &Value) -> DbResult<Value> {
    let filter = arg_str(args, "filter")?;
    let days = opt_int(args, "days");
    let need_days = || days.filter(|d| *d >= 0).ok_or_else(|| format!("\"{filter}\" needs \"days\"."));
    let tag = opt_str(args, "tag").map(str::to_lowercase);
    let limit = opt_int(args, "limit").unwrap_or(30).clamp(1, 100) as usize;

    let mut list: Vec<Person> = load_people(conn)?
        .into_iter()
        .filter(|p| tag.as_ref().is_none_or(|t| p.tags.iter().any(|have| have.to_lowercase() == *t)))
        .collect();
    match filter {
        "checkins_due" => {
            list.retain(|p| p.due(clock));
            // Longest overdue first; never in touch before all.
            list.sort_by_key(|p| std::cmp::Reverse(p.days_since(clock).unwrap_or(i64::MAX)));
        }
        "with_checkin" => {
            list.retain(|p| p.checkin_days.is_some_and(|d| d > 0));
            list.sort_by_key(|p| std::cmp::Reverse(p.days_since(clock).unwrap_or(i64::MAX)));
        }
        "not_contacted_since" => {
            let days = need_days()?;
            list.retain(|p| p.days_since(clock).is_some_and(|since| since >= days));
            // The ones that lapsed most recently first: they were live relations lately.
            list.sort_by_key(|p| p.days_since(clock));
        }
        "contacted_within" => {
            let days = need_days()?;
            list.retain(|p| p.days_since(clock).is_some_and(|since| since <= days));
            list.sort_by_key(|p| p.days_since(clock));
        }
        "never_contacted" => list.retain(|p| p.last_at.is_none()),
        "everyone" => list.sort_by_key(|p| p.days_since(clock).unwrap_or(i64::MAX)),
        other => return Err(format!("Unknown filter \"{other}\".")),
    }
    let total = list.len();
    let shown: Vec<Value> = list.iter().take(limit).map(|p| p.json(clock)).collect();
    Ok(json!({ "total": total, "shown": shown.len(), "people": shown }))
}

fn overview(conn: &mut SqliteConnection, clock: Clock) -> DbResult<Value> {
    let all = load_people(conn)?;
    let within = |days: i64| all.iter().filter(|p| p.days_since(clock).is_some_and(|d| d <= days)).count();
    let mut channels: BTreeMap<String, usize> = BTreeMap::new();
    for p in all.iter().filter(|p| p.days_since(clock).is_some_and(|d| d <= 90)) {
        let channel = if p.last_channel.is_empty() { "unknown" } else { p.last_channel.as_str() };
        *channels.entry(channel.to_string()).or_default() += 1;
    }
    let mut recent: Vec<&Person> = all.iter().filter(|p| p.last_at.is_some()).collect();
    recent.sort_by_key(|p| std::cmp::Reverse(p.last_at));
    let open: Vec<String> = reminders::table
        .filter(reminders::completed.eq(0))
        .select(reminders::due_at)
        .load(conn)
        .map_err(err)?;
    let today = iso_date(clock.today());
    Ok(json!({
        "people": all.len(),
        "ever_in_contact": all.iter().filter(|p| p.last_at.is_some()).count(),
        "with_checkin_cadence": all.iter().filter(|p| p.checkin_days.is_some_and(|d| d > 0)).count(),
        "checkins_due": all.iter().filter(|p| p.due(clock)).count(),
        "contacted_within_days": { "7": within(7), "30": within(30), "90": within(90), "365": within(365) },
        "last_contact_channel_of_people_contacted_within_90_days": channels,
        "most_recent": recent.iter().take(8).map(|p| p.json(clock)).collect::<Vec<_>>(),
        "open_reminders": open.len(),
        "overdue_reminders": open.iter().filter(|due| due.get(..10).is_some_and(|day| day < today.as_str())).count(),
    }))
}

fn list_reminders(conn: &mut SqliteConnection) -> DbResult<Value> {
    let rows = reminders::table
        .left_join(people::table)
        .filter(reminders::completed.eq(0))
        .order(reminders::due_at.asc())
        .select((reminders::id, reminders::title, reminders::due_at, people::display_name.nullable()))
        .load::<(i32, String, String, Option<String>)>(conn)
        .map_err(err)?;
    let list: Vec<Value> = rows
        .into_iter()
        .map(|(id, title, due, name)| json!({ "reminder_id": id, "title": title, "due": due, "person": name }))
        .collect();
    Ok(json!({ "reminders": list }))
}

/// A person's 1:1 Signal messages, from Relay's own index.
fn signal_events(conn: &mut SqliteConnection, lookup_key: &str) -> DbResult<Vec<Event>> {
    let Some(thread) = crate::signal_index::person_threads(conn)?.remove(lookup_key) else {
        return Ok(vec![]);
    };
    let rows = signal_messages::table
        .filter(signal_messages::thread_key.eq(thread))
        .select((signal_messages::direction, signal_messages::sent_at))
        .load::<(String, i64)>(conn)
        .map_err(err)?;
    Ok(rows
        .into_iter()
        .map(|(direction, at)| Event { channel: "signal".into(), direction, at, duration_seconds: 0 })
        .collect())
}

fn relationship_stats(
    conn: &mut SqliteConnection,
    clock: Clock,
    who: &Person,
    since_days: i64,
    phone: PhoneEvents,
) -> DbResult<Value> {
    let from = clock.at(clock.today() - since_days, 0);
    let mut events = phone.events;
    events.extend(signal_events(conn, &who.key)?);
    events.retain(|e| e.at >= from);

    #[derive(Default, Serialize)]
    struct Channel {
        incoming: usize,
        outgoing: usize,
        #[serde(skip_serializing_if = "is_zero")]
        missed: usize,
        #[serde(skip_serializing_if = "is_zero")]
        call_minutes: i64,
    }
    fn is_zero<T: PartialEq + Default>(v: &T) -> bool {
        *v == T::default()
    }

    let mut by_channel: BTreeMap<String, Channel> = BTreeMap::new();
    let mut by_month: BTreeMap<String, usize> = BTreeMap::new();
    let mut seconds: BTreeMap<String, i64> = BTreeMap::new();
    for e in &events {
        let channel = by_channel.entry(e.channel.clone()).or_default();
        match e.direction.as_str() {
            "incoming" => channel.incoming += 1,
            "outgoing" => channel.outgoing += 1,
            _ => channel.missed += 1,
        }
        *seconds.entry(e.channel.clone()).or_default() += e.duration_seconds;
        *by_month.entry(clock.date(e.at)[..7].to_string()).or_default() += 1;
    }
    for (channel, total) in seconds {
        if let Some(c) = by_channel.get_mut(&channel) {
            c.call_minutes = (total + 30) / 60;
        }
    }

    let logged = touchpoints::table
        .filter(touchpoints::lookup_key.eq(&who.key))
        .filter(touchpoints::at.ge(from))
        .order(touchpoints::at.desc())
        .select((touchpoints::kind, touchpoints::body, touchpoints::at))
        .load::<(String, String, i64)>(conn)
        .map_err(err)?;
    for (_, _, at) in &logged {
        *by_month.entry(clock.date(*at)[..7].to_string()).or_default() += 1;
    }
    let logged_json: Vec<Value> = logged
        .iter()
        .take(25)
        .map(|(kind, body, at)| json!({ "date": clock.date(*at), "channel": kind, "note": body }))
        .collect();

    let first = events.iter().map(|e| e.at).chain(logged.iter().map(|l| l.2)).min();
    let mut out = json!({
        "person": who.json(clock),
        "counted_from": iso_date(clock.today() - since_days),
        "by_channel": by_channel,
        "contacts_by_month": by_month,
        "logged_touchpoints": logged.len(),
        "latest_logged": logged_json,
        "earliest_in_period": first.map(|at| clock.date(at)),
    });
    if !phone.truncated.is_empty() {
        out["note"] = json!(format!(
            "Only the newest entries were counted for: {}. Earlier months may be undercounted.",
            phone.truncated.join(", ")
        ));
    }
    Ok(out)
}

/// The channel as Relay names it, from however it was said.
fn channel_key(raw: &str) -> String {
    let said = raw.trim().to_lowercase();
    match said.as_str() {
        "sms" | "text" | "texted" | "texts" => "sms".into(),
        "call" | "calls" | "called" | "phone" | "phone call" => "calls".into(),
        "whatsapp" | "whats app" | "wa" => "whatsapp".into(),
        "messenger" | "facebook messenger" | "fb messenger" => "messenger".into(),
        "signal" => "signal".into(),
        "in person" | "in-person" | "meeting" | "met" | "coffee" | "lunch" | "dinner" => "met".into(),
        "" => "logged".into(),
        _ => said,
    }
}

fn short_date(day: i64) -> String {
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let (_, m, d) = civil_from_days(day);
    format!("{d} {}", MONTHS[(m - 1) as usize])
}

/// What a write tool did: what to tell the model, what to show the user, how to undo it.
struct Done {
    result: Value,
    label: String,
    undo: Undo,
}

fn log_touchpoint(conn: &mut SqliteConnection, clock: Clock, args: &Value) -> DbResult<Done> {
    let who = person(conn, arg_str(args, "person_id")?)?;
    let channel = channel_key(arg_str(args, "channel")?);
    let day = parse_date(arg_str(args, "date")?)?;
    if day > clock.today() {
        return Err("That date is in the future. A touchpoint is today or earlier; for something ahead, set a reminder.".into());
    }
    let at = match opt_str(args, "time") {
        Some(time) => clock.at(day, parse_time(time)?),
        None if day == clock.today() => clock.now_ms,
        // No time said: midday, so the day is right whatever the season's clock.
        None => clock.at(day, 12 * 60),
    };
    let note = arg_str(args, "note")?;
    let logged = db::log_touchpoint(
        conn,
        &LogTouchpointInput { lookup_key: who.key.clone(), kind: channel.clone(), body: note.to_string(), at: Some(at) },
    )?;
    let latest = logged.replaced.is_some();
    Ok(Done {
        result: json!({
            "logged": true,
            "person": who.name,
            "date": iso_date(day),
            "is_now_their_latest_contact": latest,
        }),
        label: format!("Logged · {} · {} · {}", who.name, channel, short_date(day)),
        undo: Undo::Touchpoint { lookup_key: who.key, logged },
    })
}

fn set_reminder(conn: &mut SqliteConnection, clock: Clock, args: &Value) -> DbResult<Done> {
    let who = person(conn, arg_str(args, "person_id")?)?;
    let title = arg_str(args, "title")?;
    let day = parse_date(arg_str(args, "date")?)?;
    if day < clock.today() {
        return Err("That date has passed. A reminder is today or later.".into());
    }
    let time = opt_str(args, "time").map(parse_time).transpose()?;
    let (due_at, when) = match time {
        Some(minutes) => {
            let clock_time = format!("{:02}:{:02}", minutes / 60, minutes % 60);
            (format!("{}T{clock_time}", iso_date(day)), format!("{} {clock_time}", short_date(day)))
        }
        None => (iso_date(day), short_date(day)),
    };
    let id = db::create_reminder(
        conn,
        &CreateReminderInput { lookup_key: Some(who.key.clone()), title: title.to_string(), due_at: due_at.clone() },
    )?;
    Ok(Done {
        result: json!({ "reminder_id": id, "person": who.name, "due": due_at }),
        label: format!("Reminder · {} · {when} · {title}", who.name),
        undo: Undo::Reminder { id },
    })
}

fn complete_reminder(conn: &mut SqliteConnection, args: &Value) -> DbResult<Done> {
    let id = opt_int(args, "reminder_id").ok_or("Missing \"reminder_id\".")? as i32;
    let (title, completed) = reminders::table
        .find(id)
        .select((reminders::title, reminders::completed))
        .first::<(String, i32)>(conn)
        .optional()
        .map_err(err)?
        .ok_or("No such reminder.")?;
    if completed != 0 {
        return Err("That reminder is already done.".into());
    }
    db::toggle_reminder(conn, id)?;
    Ok(Done {
        result: json!({ "done": true, "title": title }),
        label: format!("Done · {title}"),
        undo: Undo::ReminderToggle { id },
    })
}

fn set_checkin(conn: &mut SqliteConnection, args: &Value) -> DbResult<Done> {
    let who = person(conn, arg_str(args, "person_id")?)?;
    let days = opt_int(args, "days").ok_or("Missing \"days\".")?;
    if !(0..=i64::from(db::MAX_CADENCE_DAYS)).contains(&days) {
        return Err(format!("A check-in cadence is between 1 and {} days, or 0 for off.", db::MAX_CADENCE_DAYS));
    }
    let next = Some(days as i32).filter(|d| *d > 0);
    db::set_checkin(conn, &who.key, next)?;
    let label = match next {
        Some(days) => format!("Check-in · {} · every {days} days", who.name),
        None => format!("Check-in off · {}", who.name),
    };
    Ok(Done {
        result: json!({ "person": who.name, "checkin_every_days": next }),
        label,
        undo: Undo::Checkin { lookup_key: who.key, before: who.checkin_days },
    })
}

/// Runs one tool call. Errors go back to the model as the tool's result, so it can
/// correct itself or tell the user.
async fn run_tool<B: Backend>(
    backend: &B,
    conn: &Mutex<SqliteConnection>,
    clock: Clock,
    name: &str,
    args: &Value,
    done: &mut Vec<(String, Undo)>,
) -> Result<Value, String> {
    let lock = || conn.lock().map_err(|_| "Database lock poisoned".to_string());
    let written = match name {
        "find_people" => return find_people(&mut *lock()?, clock, args),
        "list_people" => return list_people(&mut *lock()?, clock, args),
        "overview" => return overview(&mut *lock()?, clock),
        "list_reminders" => return list_reminders(&mut *lock()?),
        "relationship_stats" => {
            let who = person(&mut *lock()?, arg_str(args, "person_id")?)?;
            let since_days = opt_int(args, "since_days").unwrap_or(365).clamp(1, 3650);
            // The phone is asked without the database held.
            let phone = backend.phone_events(who.phones.clone()).await;
            return relationship_stats(&mut *lock()?, clock, &who, since_days, phone);
        }
        "log_touchpoint" => log_touchpoint(&mut *lock()?, clock, args)?,
        "set_reminder" => set_reminder(&mut *lock()?, clock, args)?,
        "complete_reminder" => complete_reminder(&mut *lock()?, args)?,
        "set_checkin" => set_checkin(&mut *lock()?, args)?,
        other => return Err(format!("There is no tool called \"{other}\".")),
    };
    done.push((written.label, written.undo));
    Ok(written.result)
}

/// One turn: the user's line in, the operator's answer out, with whatever it did on the
/// way. The line goes to the conversation named, or starts a new one.
pub async fn converse<B: Backend>(
    backend: &B,
    operator: &Operator,
    conn: &Mutex<SqliteConnection>,
    model: &str,
    clock: Clock,
    conversation_id: Option<i32>,
    text: &str,
) -> Result<Reply, String> {
    let _turn = operator.turn.lock().await;
    let lock = || conn.lock().map_err(|_| "Database lock poisoned".to_string());
    let before = match conversation_id {
        Some(id) => history(&mut *lock()?, id)?,
        None => vec![],
    };
    // This turn's messages, saved when it ends.
    let mut turn = vec![json!({ "role": "user", "content": text })];

    let mut done: Vec<(String, Undo)> = Vec::new();
    let mut answer: Option<String> = None;
    let mut failure: Option<String> = None;
    for _ in 0..MAX_ROUNDS {
        let mut sent = vec![json!({ "role": "system", "content": system_prompt(clock) })];
        sent.extend(before.iter().chain(turn.iter()).cloned());
        let body = json!({
            "model": model,
            "messages": sent,
            "tools": tools(),
            "max_tokens": 4000,
            // Has OpenRouter report each request's cost, which Relay adds up.
            "usage": { "include": true },
        });
        let response = match backend.chat(&body).await {
            Ok(response) => response,
            Err(e) => {
                failure = Some(e);
                break;
            }
        };
        // Paid for whether or not the turn goes on to succeed.
        record_usage(&mut *lock()?, model, &response, clock.now_ms)?;
        let Some(message) = response.pointer("/choices/0/message").filter(|m| m.is_object()).cloned() else {
            failure = Some("OpenRouter sent an answer Relay couldn't read.".into());
            break;
        };
        let calls: Vec<Value> = message.get("tool_calls").and_then(Value::as_array).cloned().unwrap_or_default();
        let said = message.get("content").and_then(Value::as_str).unwrap_or("").trim().to_string();
        // Kept as sent, so whatever the model needs to see again (its reasoning) is there.
        turn.push(message);
        if calls.is_empty() {
            answer = Some(said);
            break;
        }
        for call in calls {
            let name = call.pointer("/function/name").and_then(Value::as_str).unwrap_or("");
            let raw = call.pointer("/function/arguments").and_then(Value::as_str).unwrap_or("{}");
            let result = match serde_json::from_str::<Value>(if raw.trim().is_empty() { "{}" } else { raw }) {
                Ok(args) => run_tool(backend, conn, clock, name, &args, &mut done).await,
                Err(_) => Err("The arguments were not valid JSON.".to_string()),
            };
            let content = match result {
                Ok(value) => value.to_string(),
                Err(e) => json!({ "error": e }).to_string(),
            };
            turn.push(json!({
                "role": "tool",
                "tool_call_id": call.get("id").cloned().unwrap_or(Value::Null),
                "content": content,
            }));
        }
    }

    let text = match (answer, failure) {
        (Some(text), _) => text,
        // Nothing was changed: the line is forgotten, as if it wasn't sent.
        (None, Some(e)) if done.is_empty() => return Err(e),
        // Something was changed before it failed (or it never stopped calling tools): the
        // conversation keeps what happened, closed off so it stays well-formed.
        (None, failure) => {
            let text = failure.unwrap_or_else(|| "I did this much and then lost the thread. Ask again for the rest.".into());
            turn.push(json!({ "role": "assistant", "content": text }));
            text
        }
    };
    let (conversation_id, actions) = save_turn(&mut *lock()?, conversation_id, text_title(&turn), &turn, done, clock.now_ms)?;
    Ok(Reply { conversation_id, text, actions })
}

/// The user's line that opened a turn.
fn text_title(turn: &[Value]) -> &str {
    turn.first().and_then(|m| m["content"].as_str()).unwrap_or("")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use tauri_plugin_relay_phone::models::DeviceContact;

    /// Answers with a script of model messages, and records what it was sent.
    struct Script {
        replies: Mutex<VecDeque<Result<Value, String>>>,
        sent: Mutex<Vec<Value>>,
        phone: PhoneEvents,
    }

    impl Script {
        fn new(replies: Vec<Result<Value, String>>) -> Self {
            Self { replies: Mutex::new(replies.into()), sent: Mutex::new(vec![]), phone: PhoneEvents::default() }
        }

        /// The tool results the model was shown, in order.
        fn tool_results(&self) -> Vec<Value> {
            let sent = self.sent.lock().unwrap();
            sent.last().unwrap()["messages"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|m| m["role"] == "tool")
                .map(|m| serde_json::from_str(m["content"].as_str().unwrap()).unwrap())
                .collect()
        }
    }

    impl Backend for Script {
        async fn chat(&self, body: &Value) -> Result<Value, String> {
            self.sent.lock().unwrap().push(body.clone());
            self.replies.lock().unwrap().pop_front().expect("the script ran out")
        }

        async fn phone_events(&self, _phones: Vec<String>) -> PhoneEvents {
            self.phone.clone()
        }
    }

    fn says(text: &str) -> Result<Value, String> {
        Ok(json!({ "choices": [{ "message": { "role": "assistant", "content": text } }] }))
    }

    fn calls(list: &[(&str, Value)]) -> Result<Value, String> {
        let tool_calls: Vec<Value> = list
            .iter()
            .enumerate()
            .map(|(i, (name, args))| {
                json!({ "id": format!("call_{i}"), "type": "function", "function": { "name": name, "arguments": args.to_string() } })
            })
            .collect();
        Ok(json!({ "choices": [{ "message": { "role": "assistant", "content": null, "tool_calls": tool_calls } }] }))
    }

    // Monday 14 December 2026, 10:00 in Copenhagen (UTC+1).
    fn clock() -> Clock {
        Clock { now_ms: days_from_civil(2026, 12, 14) * DAY_MS + 9 * 3_600_000, offset_minutes: 60 }
    }

    fn database() -> Mutex<SqliteConnection> {
        let mut conn = db::open_in_memory().expect("db");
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
        let contacts = vec![
            contact("mona", "Mona Jensen", "+45 11 11 11 11"),
            contact("kim", "Kim Døfler", "+45 22 22 22 22"),
            contact("mona2", "Mona Holm", "+45 33 33 33 33"),
        ];
        db::sync_device_data(&mut conn, &contacts, &[]).expect("sync");
        db::set_checkin(&mut conn, "mona", Some(14)).expect("checkin");
        Mutex::new(conn)
    }

    fn block_on<F: Future>(f: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(f)
    }

    #[test]
    fn the_https_client_builds_with_the_compiled_in_roots() {
        assert!(webpki_root_certs::TLS_SERVER_ROOT_CERTS.len() > 50);
        OpenRouter::new("sk-or-test".into()).expect("client");
    }

    #[test]
    fn dates_round_trip() {
        assert_eq!(iso_date(days_from_civil(2026, 12, 14)), "2026-12-14");
        assert_eq!(iso_date(days_from_civil(2024, 2, 29)), "2024-02-29");
        assert_eq!(weekday(days_from_civil(2026, 12, 14)), "Monday");
        assert_eq!(parse_date("2026-12-13").map(iso_date).as_deref(), Ok("2026-12-13"));
        assert!(parse_date("13/12/2026").is_err());
        assert_eq!(parse_time("15:05"), Ok(905));
        assert!(parse_time("25:00").is_err());
        // 00:30 local is still the 14th, though it is the 13th in UTC.
        let c = clock();
        assert_eq!(c.date(c.at(c.today(), 30)), "2026-12-14");
    }

    #[test]
    fn logs_a_touchpoint_and_takes_it_back() {
        let conn = database();
        let operator = Operator::default();
        let script = Script::new(vec![
            calls(&[("find_people", json!({ "query": "mona jensen" }))]),
            calls(&[(
                "log_touchpoint",
                json!({ "person_id": "mona", "channel": "WhatsApp", "date": "2026-12-13", "note": "Chatted" }),
            )]),
            says("Logged: chatted with Mona Jensen on WhatsApp yesterday."),
        ]);
        let reply = block_on(converse(
            &script,
            &operator,
            &conn,
            DEFAULT_MODEL,
            clock(),
            None,
            "chatted with Mona Jensen yesterday on WhatsApp",
        ))
        .expect("reply");

        assert_eq!(reply.text, "Logged: chatted with Mona Jensen on WhatsApp yesterday.");
        assert_eq!(reply.actions.len(), 1);
        assert_eq!(reply.actions[0].label, "Logged · Mona Jensen · whatsapp · 13 Dec");
        let found = &script.tool_results()[0];
        assert_eq!(found["matches"], 1);
        assert_eq!(found["people"][0]["checkin_due"], true);

        let last = |conn: &Mutex<SqliteConnection>| {
            people::table
                .find("mona")
                .select((people::last_touch_at, people::last_touch_channel))
                .first::<(Option<i64>, Option<String>)>(&mut *conn.lock().unwrap())
                .unwrap()
        };
        let c = clock();
        assert_eq!(last(&conn), (Some(c.at(c.today() - 1, 12 * 60)), Some("whatsapp".into())));
        // No longer due: in touch yesterday, on a 14-day cadence.
        assert!(!person(&mut conn.lock().unwrap(), "mona").unwrap().due(c));

        undo(&mut conn.lock().unwrap(), reply.actions[0].id).expect("undo");
        assert_eq!(last(&conn), (None, None));
        let left: i64 = touchpoints::table.count().get_result(&mut *conn.lock().unwrap()).unwrap();
        assert_eq!(left, 0);
        // Undoing twice changes nothing.
        undo(&mut conn.lock().unwrap(), reply.actions[0].id).expect("undo again");
    }

    #[test]
    fn sets_a_timed_reminder_and_a_cadence() {
        let conn = database();
        let operator = Operator::default();
        let script = Script::new(vec![
            calls(&[
                ("set_reminder", json!({ "person_id": "kim", "title": "Ask about the AI network", "date": "2026-12-18", "time": "15:00" })),
                ("set_checkin", json!({ "person_id": "kim", "days": 30 })),
                ("set_reminder", json!({ "person_id": "kim", "title": "Too late", "date": "2026-12-01" })),
            ]),
            says("Done."),
        ]);
        let reply = block_on(converse(&script, &operator, &conn, DEFAULT_MODEL, clock(), None, "…")).expect("reply");
        assert_eq!(
            reply.actions.iter().map(|a| a.label.as_str()).collect::<Vec<_>>(),
            vec!["Reminder · Kim Døfler · 18 Dec 15:00 · Ask about the AI network", "Check-in · Kim Døfler · every 30 days"],
        );
        // The model is told why the third call didn't happen.
        assert!(script.tool_results()[2]["error"].as_str().unwrap().contains("has passed"));

        let due: Vec<String> = reminders::table.select(reminders::due_at).load(&mut *conn.lock().unwrap()).unwrap();
        assert_eq!(due, vec!["2026-12-18T15:00".to_string()]);

        for action in &reply.actions {
            undo(&mut conn.lock().unwrap(), action.id).expect("undo");
        }
        let mut c = conn.lock().unwrap();
        assert_eq!(reminders::table.count().get_result::<i64>(&mut *c).unwrap(), 0);
        assert_eq!(person(&mut c, "kim").unwrap().checkin_days, None);
    }

    #[test]
    fn counts_a_relation_without_message_text() {
        let conn = database();
        let operator = Operator::default();
        let c = clock();
        let event = |channel: &str, direction: &str, days_ago: i64, seconds: i64| Event {
            channel: channel.into(),
            direction: direction.into(),
            at: c.now_ms - days_ago * DAY_MS,
            duration_seconds: seconds,
        };
        let mut script = Script::new(vec![
            calls(&[
                ("relationship_stats", json!({ "person_id": "mona", "since_days": 60 })),
                ("list_people", json!({ "filter": "checkins_due" })),
                ("overview", json!({})),
            ]),
            says("…"),
        ]);
        script.phone = PhoneEvents {
            events: vec![
                event("sms", "outgoing", 2, 0),
                event("sms", "incoming", 2, 0),
                event("sms", "outgoing", 40, 0),
                event("calls", "incoming", 20, 600),
                event("calls", "missed", 21, 0),
                event("sms", "outgoing", 200, 0),
            ],
            truncated: vec!["sms"],
        };
        block_on(converse(&script, &operator, &conn, DEFAULT_MODEL, c, None, "how are things with Mona?")).expect("reply");

        let results = script.tool_results();
        let stats = &results[0];
        assert_eq!(stats["by_channel"]["sms"], json!({ "incoming": 1, "outgoing": 2 }));
        assert_eq!(stats["by_channel"]["calls"], json!({ "incoming": 1, "outgoing": 0, "missed": 1, "call_minutes": 10 }));
        assert_eq!(stats["contacts_by_month"], json!({ "2026-11": 3, "2026-12": 2 }));
        assert!(stats["note"].as_str().unwrap().contains("sms"));
        // Never in touch, on a cadence: due.
        assert_eq!(results[1]["total"], 1);
        assert_eq!(results[1]["people"][0]["name"], "Mona Jensen");
        assert_eq!(results[2]["people"], 3);
        assert_eq!(results[2]["checkins_due"], 1);
    }

    #[test]
    fn a_failed_turn_is_forgotten_and_the_conversation_goes_on() {
        let conn = database();
        let operator = Operator::default();
        let script = Script::new(vec![Err("OpenRouter didn't accept the API key.".into()), says("Hej!"), says("To.")]);
        let failed = block_on(converse(&script, &operator, &conn, DEFAULT_MODEL, clock(), None, "hej"));
        assert_eq!(failed.unwrap_err(), "OpenRouter didn't accept the API key.");
        assert!(conversations(&mut conn.lock().unwrap()).unwrap().is_empty());

        let first = block_on(converse(&script, &operator, &conn, DEFAULT_MODEL, clock(), None, "hej")).expect("reply");
        let id = Some(first.conversation_id);
        block_on(converse(&script, &operator, &conn, DEFAULT_MODEL, clock(), id, "og igen")).expect("reply");
        let sent = script.sent.lock().unwrap();
        let roles: Vec<&str> = sent[2]["messages"].as_array().unwrap().iter().map(|m| m["role"].as_str().unwrap()).collect();
        assert_eq!(roles, vec!["system", "user", "assistant", "user"]);
        assert!(sent[2]["messages"][0]["content"].as_str().unwrap().contains("Monday 2026-12-14, 10:00"));
        assert_eq!(sent[2]["model"], DEFAULT_MODEL);
    }

    #[test]
    fn conversations_are_kept_apart_and_saved() {
        let conn = database();
        let operator = Operator::default();
        let script = Script::new(vec![
            calls(&[("set_checkin", json!({ "person_id": "kim", "days": 30 }))]),
            says("Kim is on monthly."),
            says("Three people."),
            says("Yes."),
        ]);
        let later = |minutes: i64| Clock { now_ms: clock().now_ms + minutes * 60_000, ..clock() };
        let one = block_on(converse(&script, &operator, &conn, DEFAULT_MODEL, later(0), None, "put Kim on monthly")).unwrap();
        let two = block_on(converse(&script, &operator, &conn, DEFAULT_MODEL, later(1), None, "how many people do I have?")).unwrap();
        assert_ne!(one.conversation_id, two.conversation_id);
        // The second conversation starts clean: the model isn't sent the first.
        assert_eq!(script.sent.lock().unwrap()[2]["messages"].as_array().unwrap().len(), 2);

        undo(&mut conn.lock().unwrap(), one.actions[0].id).expect("undo");
        block_on(converse(&script, &operator, &conn, DEFAULT_MODEL, later(2), Some(one.conversation_id), "did that work?")).unwrap();
        // Back in the first, the model sees it all again, with the undo noted.
        let resumed: Vec<String> = script.sent.lock().unwrap()[3]["messages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["content"].as_str().unwrap_or("").to_string())
            .collect();
        assert_eq!(resumed.len(), 7);
        assert_eq!(resumed[5], "(The user undid this: Check-in · Kim Døfler · every 30 days.)");

        let mut c = conn.lock().unwrap();
        let list = conversations(&mut c).unwrap();
        // The one last written in comes first.
        assert_eq!(
            list.iter().map(|l| l.title.as_str()).collect::<Vec<_>>(),
            vec!["put Kim on monthly", "how many people do I have?"],
        );
        let read = conversation(&mut c, one.conversation_id).unwrap();
        let lines: Vec<(&str, &str)> = read.entries.iter().map(|e| (e.who, e.text.as_str())).collect();
        assert_eq!(
            lines,
            vec![("you", "put Kim on monthly"), ("operator", "Kim is on monthly."), ("you", "did that work?"), ("operator", "Yes.")],
        );
        assert_eq!(read.entries[1].actions.len(), 1);
        assert!(read.entries[1].actions[0].undone);
        assert_eq!(title_of(&"x".repeat(80)).chars().count(), 60);
    }

    #[test]
    fn finds_people_by_parts_of_names() {
        let conn = database();
        let mut c = conn.lock().unwrap();
        let found = find_people(&mut c, clock(), &json!({ "query": "Mona" })).unwrap();
        assert_eq!(found["matches"], 2);
        let found = find_people(&mut c, clock(), &json!({ "query": "døfler" })).unwrap();
        assert_eq!(found["people"][0]["person_id"], "kim");
        assert_eq!(channel_key(" Phone call "), "calls");
        assert_eq!(channel_key("Email"), "email");
    }

    #[test]
    fn adds_up_what_each_request_cost() {
        let conn = database();
        let operator = Operator::default();
        let paid = |reply: Result<Value, String>, cost: f64, model: &str| {
            reply.map(|mut r| {
                r["model"] = json!(model);
                r["usage"] = json!({ "prompt_tokens": 1000, "completion_tokens": 50, "cost": cost });
                r
            })
        };
        let script = Script::new(vec![
            paid(calls(&[("find_people", json!({ "query": "mona" }))]), 0.02, "anthropic/claude-opus-5.5"),
            paid(says("Two Monas."), 0.03, "anthropic/claude-opus-5.5"),
            paid(says("Hej."), 0.001, "openai/gpt-mini"),
        ]);
        block_on(converse(&script, &operator, &conn, DEFAULT_MODEL, clock(), None, "mona?")).unwrap();
        block_on(converse(&script, &operator, &conn, DEFAULT_MODEL, clock(), None, "hej")).unwrap();
        // Usage accounting is asked for in every request.
        assert_eq!(script.sent.lock().unwrap()[0]["usage"]["include"], true);

        let mut c = conn.lock().unwrap();
        let used = usage(&mut c, clock().now_ms).unwrap();
        assert!((used.total_cost - 0.051).abs() < 1e-9);
        assert!((used.recent_cost - 0.051).abs() < 1e-9);
        assert_eq!(used.requests, 3);
        assert_eq!(used.prompt_tokens, 3000);
        assert_eq!(used.completion_tokens, 150);
        assert_eq!(used.since, Some(clock().now_ms));
        assert_eq!(used.by_model[0].model, "anthropic/claude-opus-5.5");
        assert_eq!(used.by_model[0].requests, 2);
        assert_eq!(used.by_model[1].model, "openai/gpt-mini");
        // Older than 30 days counts in the total only.
        let later = usage(&mut c, clock().now_ms + 31 * DAY_MS).unwrap();
        assert!((later.total_cost - 0.051).abs() < 1e-9);
        assert_eq!(later.recent_cost, 0.0);

        reset_usage(&mut c).unwrap();
        assert_eq!(usage(&mut c, clock().now_ms).unwrap(), Usage::default());
    }

    #[test]
    fn lists_models_that_call_tools_with_prices_per_million() {
        let body = json!({ "data": [
            { "id": "openai/gpt-big", "name": "OpenAI: GPT Big", "context_length": 200000,
              "pricing": { "prompt": "0.000005", "completion": "0.00002" }, "supported_parameters": ["tools", "max_tokens"] },
            { "id": "anthropic/claude-opus-5.5", "name": "Anthropic: Claude Opus 5.5", "context_length": 1000000,
              "pricing": { "prompt": "0.000005", "completion": "0.000025" }, "supported_parameters": ["tools"] },
            { "id": "openai/gpt-small", "name": "OpenAI: GPT Small",
              "pricing": { "prompt": "0", "completion": "0" }, "supported_parameters": ["tools"] },
            { "id": "some/no-tools", "name": "No tools",
              "pricing": { "prompt": "0.000001", "completion": "0.000001" }, "supported_parameters": ["max_tokens"] },
            { "id": "openrouter/auto", "name": "Auto",
              "pricing": { "prompt": "-1", "completion": "-1" }, "supported_parameters": ["tools"] }
        ]});
        let models = parse_models(&body);
        let ids: Vec<&str> = models.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, vec!["anthropic/claude-opus-5.5", "openai/gpt-small", "openai/gpt-big"]);
        assert!((models[0].input_price - 5.0).abs() < 1e-9);
        assert!((models[0].output_price - 25.0).abs() < 1e-9);
        assert_eq!(models[0].context_length, 1000000);
        assert_eq!(models[1].input_price, 0.0);
    }
}
