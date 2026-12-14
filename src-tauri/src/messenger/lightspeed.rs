//! Lightspeed, the format Messenger's web app syncs in: a small program (a JSON tree of
//! steps) whose stored-procedure calls carry the data, e.g.
//! `[5,"insertMessage","hi",[9],[19,"80"],[19,"100004321"],…]`. Relay runs the program
//! as Messenger's web client does, collects the calls, and reads the threads, people,
//! messages and sync cursors out of them by argument position.

use std::collections::{HashMap, HashSet};

use serde_json::Value;

/// A decoded value. 64-bit integers are written `[19,"123"]`, never as JSON numbers.
#[derive(Debug, Clone, PartialEq)]
pub enum Ls {
    Null,
    I64(i64),
    F64(f64),
    Str(String),
    Bool(bool),
    Bytes(Vec<u8>),
    List(Vec<Ls>),
    Map(Vec<(String, Ls)>),
}

impl Ls {
    pub fn i64(&self) -> Option<i64> {
        match self {
            Ls::I64(n) => Some(*n),
            Ls::F64(f) if f.fract() == 0.0 => Some(*f as i64),
            Ls::Str(s) => s.parse().ok(),
            _ => None,
        }
    }

    pub fn str(&self) -> Option<&str> {
        match self {
            Ls::Str(s) => Some(s),
            _ => None,
        }
    }

    pub fn bool(&self) -> bool {
        match self {
            Ls::Bool(b) => *b,
            Ls::I64(n) => *n != 0,
            _ => false,
        }
    }
}

/// One stored-procedure call: its name and arguments.
#[derive(Debug, Clone, PartialEq)]
pub struct Call {
    pub name: String,
    pub args: Vec<Ls>,
}

impl Call {
    pub fn arg(&self, i: usize) -> &Ls {
        self.args.get(i).unwrap_or(&Ls::Null)
    }

    pub fn i64(&self, i: usize) -> Option<i64> {
        self.arg(i).i64()
    }

    /// An id argument (i64) as decimal text.
    pub fn id(&self, i: usize) -> Option<String> {
        match self.arg(i) {
            Ls::Str(s) if !s.is_empty() => Some(s.clone()),
            v => v.i64().map(|n| n.to_string()),
        }
    }

    pub fn text(&self, i: usize) -> String {
        self.arg(i).str().unwrap_or("").to_string()
    }

    pub fn bool(&self, i: usize) -> bool {
        self.arg(i).bool()
    }
}

/// Runs a Lightspeed payload (`{"name":…,"step":[…]}` as JSON text) and returns its
/// stored-procedure calls in order.
pub fn decode_payload(payload: &str) -> Result<Vec<Call>, String> {
    let v: Value = serde_json::from_str(payload).map_err(|e| format!("Lightspeed payload isn't JSON: {e}"))?;
    let step = v.get("step").ok_or("Lightspeed payload has no steps")?;
    let mut d = Decoder::default();
    d.eval(step);
    Ok(d.calls)
}

#[derive(Default)]
struct Decoder {
    registers: HashMap<i64, Ls>,
    calls: Vec<Call>,
}

impl Decoder {
    fn eval(&mut self, node: &Value) -> Ls {
        let Some(arr) = node.as_array() else {
            return match node {
                Value::String(s) => Ls::Str(s.clone()),
                Value::Bool(b) => Ls::Bool(*b),
                Value::Number(n) => n.as_i64().map(Ls::I64).unwrap_or_else(|| Ls::F64(n.as_f64().unwrap_or(0.0))),
                _ => Ls::Null,
            };
        };
        let Some(kind) = arr.first().and_then(Value::as_i64) else { return Ls::Null };
        let op = &arr[1..];
        match kind {
            // BLOCK
            1 => {
                for s in op {
                    if s.is_array() {
                        self.eval(s);
                    }
                }
                Ls::Null
            }
            // LOAD
            2 => op.first().and_then(Value::as_i64).and_then(|k| self.registers.get(&k).cloned()).unwrap_or(Ls::I64(0)),
            // STORE
            3 => {
                if let (Some(k), Some(e)) = (op.first().and_then(Value::as_i64), op.get(1)) {
                    let v = self.eval(e);
                    self.registers.insert(k, v);
                }
                Ls::Null
            }
            // STORE_ARRAY: call a procedure and keep "its result" (assumed truthy).
            4 => {
                let Some(k) = op.first().and_then(Value::as_i64) else { return Ls::Null };
                if op.len() == 3 {
                    if let Some(inner) = op[2].as_array() {
                        if inner.len() == 4 && inner.get(1).and_then(Value::as_str) == Some("hasPollAttachmentNewerThan") {
                            self.registers.insert(k, Ls::I64(0));
                            return Ls::Null;
                        }
                    }
                }
                let n = op.get(1).and_then(Value::as_i64).unwrap_or(1);
                self.registers.insert(k, Ls::I64(n));
                let rest: Vec<Value> = op[1..].to_vec();
                self.eval(&Value::Array(rest));
                Ls::Null
            }
            // CALL_STORED_PROCEDURE
            5 => {
                let Some(name) = op.first().and_then(Value::as_str) else { return Ls::Null };
                let args = op[1..].iter().map(|a| self.eval(a)).collect();
                self.calls.push(Call { name: name.to_string(), args });
                Ls::Null
            }
            // UNDEFINED
            9 => Ls::Null,
            // TO_BLOB
            16 => {
                use base64::Engine as _;
                let s = op.first().and_then(Value::as_str).unwrap_or("");
                base64::engine::general_purpose::STANDARD.decode(s).map(Ls::Bytes).unwrap_or(Ls::Null)
            }
            // I64_FROM_STRING
            19 => Ls::I64(op.first().and_then(Value::as_str).and_then(|s| s.trim().parse().ok()).unwrap_or(0)),
            // IF: runs a branch only when the condition is an integer.
            23 => {
                let cond = op.first().map(|c| self.eval(c)).unwrap_or(Ls::Null);
                match cond {
                    Ls::I64(c) if c > 0 => {
                        if let Some(t) = op.get(1) {
                            self.eval(t);
                        }
                    }
                    Ls::I64(_) => {
                        if let Some(e) = op.get(2).filter(|e| !e.is_null()) {
                            self.eval(e);
                        }
                    }
                    _ => {}
                }
                Ls::Null
            }
            // NOT (Messenger's own client returns the value unchanged)
            26 => match op.first().map(|x| self.eval(x)) {
                Some(Ls::I64(n)) => Ls::I64(n),
                _ => Ls::Null,
            },
            // I64_EQUAL
            30 => match (op.first().map(|a| self.eval(a)), op.get(1).map(|b| self.eval(b))) {
                (Some(Ls::I64(a)), Some(Ls::I64(b))) => Ls::Bool(a == b),
                _ => Ls::Null,
            },
            // ARRAY_CREATE, ARRAY_APPEND, ARRAY_GET_SIZE
            50 => Ls::List(vec![]),
            51 => match (op.first().map(|a| self.eval(a)), op.get(1).map(|v| self.eval(v))) {
                (Some(Ls::List(mut l)), Some(v)) => {
                    l.push(v);
                    Ls::List(l)
                }
                _ => Ls::Null,
            },
            52 => match op.first().map(|a| self.eval(a)) {
                Some(Ls::List(l)) => Ls::I64(l.len() as i64),
                _ => Ls::Null,
            },
            // MAP_CREATE
            53 => Ls::Map(vec![]),
            // CURRENT_TIME
            60 => Ls::I64(
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis() as i64)
                    .unwrap_or(0),
            ),
            // I64_ADD
            69 => match (op.first().map(|a| self.eval(a)), op.get(1).map(|b| self.eval(b))) {
                (Some(Ls::I64(a)), Some(Ls::I64(b))) => Ls::I64(a.wrapping_add(b)),
                _ => Ls::Null,
            },
            _ => Ls::Null,
        }
    }
}

// --- What the calls mean ----------------------------------------------------------------

/// Thread types that are group chats.
fn is_group_type(t: i64) -> bool {
    matches!(t, 2 | 3 | 8 | 11 | 16 | 18 | 19 | 21..=26 | 200)
}

/// Thread types of end-to-end encrypted chats (whose messages Lightspeed doesn't carry).
fn is_encrypted_type(t: i64) -> bool {
    matches!(t, 7 | 8 | 13 | 15 | 16)
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Thread {
    pub key: String,
    pub name: String,
    pub thread_type: Option<i64>,
    pub folder: String,
    /// Your own read position (ms), when the row says.
    pub read_until: Option<i64>,
    /// When the chat last had activity (ms).
    pub last_activity: Option<i64>,
}

impl Thread {
    pub fn is_group(&self) -> Option<bool> {
        self.thread_type.map(is_group_type)
    }

    pub fn encrypted(&self) -> Option<bool> {
        if self.folder.starts_with("e2ee_cutover") {
            return Some(true);
        }
        self.thread_type.map(is_encrypted_type)
    }

    /// Folders and other non-chat rows aren't chats to log.
    pub fn is_chat(&self) -> bool {
        !matches!(self.thread_type, Some(4 | 5 | 6 | 17 | 20 | 101)) && !self.key.starts_with('-')
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Message {
    pub thread_key: String,
    pub msg_id: String,
    pub sender_id: String,
    pub at: i64,
    pub text: String,
    pub sticker: bool,
    pub admin: bool,
    pub unsent: bool,
}

/// A sync position for one Lightspeed database.
#[derive(Debug, Clone, PartialEq)]
pub struct Cursor {
    pub database: i64,
    pub current: String,
    pub next: String,
    pub resync: bool,
    /// The next request for this database sends its sync parameters (not a cursor).
    pub send_params: bool,
}

/// Where the thread list continues (`upsertSyncGroupThreadsRange`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadRange {
    pub sync_group: i64,
    pub parent: i64,
    pub min_activity_ms: i64,
    pub has_more_before: bool,
    pub min_thread_key: i64,
}

/// A page of a chat's history (`insertNewMessageRange`).
#[derive(Debug, Clone)]
pub struct MessageRange {
    pub thread_key: String,
    pub min_id: String,
    pub has_more_before: bool,
}

/// Everything a payload says that Relay keeps.
#[derive(Debug, Default)]
pub struct Batch {
    pub threads: Vec<Thread>,
    /// (Facebook id, name)
    pub contacts: Vec<(String, String)>,
    pub messages: Vec<Message>,
    /// (message id, new text)
    pub edits: Vec<(String, String)>,
    pub unsent: Vec<String>,
    /// (thread key, read up to ms): your own reading, on any device.
    pub read: Vec<(String, i64)>,
    /// What each message's attachments are, by message id.
    pub attachments: HashMap<String, Vec<String>>,
    pub cursors: Vec<Cursor>,
    /// Thread keys of folders the inbox has (for fetching their threads).
    pub parent_thread_keys: Vec<i64>,
    pub thread_ranges: Vec<ThreadRange>,
    /// Pages of a chat's history (an answer to a history request).
    pub message_ranges: Vec<MessageRange>,
    /// (thread key, timestamp): nothing more before this point.
    pub range_ends: Vec<(String, i64)>,
    /// Names of procedures seen, with counts (for the connection log).
    pub seen: Vec<(String, usize)>,
}

fn attachment_label(kind: i64, name: &str) -> String {
    match kind {
        1 | 10 | 15 => "Sticker".into(),
        2 | 8 => "Photo".into(),
        3 => "GIF".into(),
        4 | 9 => "Video".into(),
        5 | 12 => "Voice message".into(),
        6 if !name.is_empty() => format!("File: {name}"),
        6 => "File".into(),
        7 if !name.is_empty() => format!("Link: {name}"),
        7 => "Link".into(),
        _ => "Attachment".into(),
    }
}

/// Messenger's thumbs-up stickers (the "like" button).
const THUMBS_UP: [i64; 3] = [369239263222822, 369239343222814, 369239383222810];

/// Reads a payload's calls. `own_id` tells your own messages apart.
pub fn interpret(calls: &[Call]) -> Batch {
    let mut b = Batch::default();
    let mut counts: HashMap<&str, usize> = HashMap::new();
    let mut replies_unsent: HashSet<String> = HashSet::new();
    for c in calls {
        if c.name == "handleRepliesOnUnsend" {
            if let Some(id) = c.arg(1).str() {
                replies_unsent.insert(id.to_string());
            }
        }
    }
    for c in calls {
        *counts.entry(c.name.as_str()).or_default() += 1;
        match c.name.as_str() {
            "deleteThenInsertThread" | "updateOrInsertThread" => {
                if let Some(key) = c.id(7) {
                    b.threads.push(Thread {
                        key,
                        name: c.text(3),
                        thread_type: c.i64(9),
                        folder: c.text(10),
                        read_until: c.i64(1).filter(|t| *t > 0),
                        last_activity: c.i64(0).filter(|t| *t > 0),
                    });
                }
            }
            "verifyThreadExists" => {
                if let Some(key) = c.id(0) {
                    b.threads.push(Thread { key, thread_type: c.i64(1), folder: c.text(2), ..Default::default() });
                }
            }
            "syncUpdateThreadName" => {
                if let Some(key) = c.id(1) {
                    b.threads.push(Thread { key, name: c.text(0), ..Default::default() });
                }
            }
            "moveThreadToE2EECutoverFolder" => {
                if let Some(key) = c.id(0) {
                    b.threads.push(Thread { key, folder: "e2ee_cutover".into(), ..Default::default() });
                }
            }
            "verifyContactRowExists" => {
                if let Some(id) = c.id(0) {
                    b.contacts.push((id, c.text(3)));
                }
            }
            "deleteThenInsertContact" => {
                if let Some(id) = c.id(0) {
                    b.contacts.push((id, c.text(9)));
                }
            }
            "verifyContactParticipantExist" => {
                if let Some(id) = c.id(0) {
                    b.contacts.push((id, c.text(2)));
                }
            }
            "insertMessage" | "upsertMessage" | "deleteThenInsertMessage" => {
                let (Some(thread_key), Some(msg_id)) = (c.id(3), c.arg(8).str().map(str::to_string)) else { continue };
                let sticker = c.i64(11).filter(|s| *s != 0);
                let text = match sticker {
                    Some(s) if THUMBS_UP.contains(&s) && c.text(0).is_empty() => "👍".to_string(),
                    _ => c.text(0),
                };
                b.messages.push(Message {
                    thread_key,
                    msg_id,
                    sender_id: c.id(10).unwrap_or_default(),
                    at: c.i64(5).unwrap_or(0),
                    text,
                    sticker: sticker.is_some(),
                    admin: c.bool(12),
                    unsent: c.bool(17),
                });
            }
            "deleteMessage" => {
                // Only an unsend (which also fixes the replies quoting it) erases the
                // text: "remove for you" keeps the log.
                if let Some(id) = c.arg(1).str().filter(|id| replies_unsent.contains(*id)) {
                    b.unsent.push(id.to_string());
                }
            }
            "editMessage" => {
                if let Some(id) = c.arg(0).str() {
                    b.edits.push((id.to_string(), c.text(2)));
                }
            }
            "insertBlobAttachment" => attach(&mut b, c, 32, 29, 0),
            "insertAttachment" => attach(&mut b, c, 37, 34, 1),
            "insertXmaAttachment" => attach(&mut b, c, 30, 27, 58),
            "insertStickerAttachment" => {
                if let Some(id) = c.arg(18).str() {
                    let label = c.text(13);
                    b.attachments
                        .entry(id.to_string())
                        .or_default()
                        .push(if label.is_empty() { "Sticker".into() } else { format!("Sticker: {label}") });
                }
            }
            "markThreadRead" => {
                if let (Some(at), Some(key)) = (c.i64(0), c.id(1)) {
                    b.read.push((key, at));
                }
            }
            "markThreadReadV2" => {
                if let (Some(key), Some(at)) = (c.id(0), c.i64(1)) {
                    b.read.push((key, at));
                }
            }
            "executeFirstBlockForSyncTransaction" => {
                if let Some(db) = c.i64(0) {
                    if !b.cursors.iter().any(|x| x.database == db) {
                        b.cursors.push(Cursor {
                            database: db,
                            current: c.text(2),
                            next: c.text(3),
                            resync: c.i64(4) == Some(3),
                            send_params: c.bool(5),
                        });
                    }
                }
            }
            "executeFirstBlockForSyncTransactionV4" => {
                if let Some(db) = c.i64(0) {
                    b.cursors.retain(|x| x.database != db);
                    b.cursors.push(Cursor {
                        database: db,
                        current: c.text(2),
                        next: c.text(3),
                        resync: c.i64(5) == Some(3),
                        send_params: c.bool(6),
                    });
                }
            }
            "threadsRangesQuery" => {
                if let Some(k) = c.i64(0) {
                    if !b.parent_thread_keys.contains(&k) {
                        b.parent_thread_keys.push(k);
                    }
                }
            }
            "upsertSyncGroupThreadsRange" => {
                if let Some(group) = c.i64(0) {
                    b.thread_ranges.push(ThreadRange {
                        sync_group: group,
                        parent: c.i64(1).unwrap_or(0),
                        min_activity_ms: c.i64(2).unwrap_or(0),
                        has_more_before: c.bool(3),
                        min_thread_key: c.i64(5).unwrap_or(0),
                    });
                }
            }
            "insertNewMessageRange" => {
                if let Some(key) = c.id(0) {
                    b.message_ranges.push(MessageRange {
                        thread_key: key,
                        min_id: c.text(3),
                        has_more_before: c.bool(7),
                    });
                }
            }
            "updateExistingMessageRange" => {
                if let (Some(key), Some(at)) = (c.id(0), c.i64(1)) {
                    if c.bool(2) && !c.bool(3) {
                        b.range_ends.push((key, at));
                    }
                }
            }
            _ => {}
        }
    }
    let mut seen: Vec<(String, usize)> = counts.into_iter().map(|(k, v)| (k.to_string(), v)).collect();
    seen.sort();
    b.seen = seen;
    b
}

fn attach(b: &mut Batch, c: &Call, id_at: usize, kind_at: usize, name_at: usize) {
    if let Some(id) = c.arg(id_at).str() {
        b.attachments
            .entry(id.to_string())
            .or_default()
            .push(attachment_label(c.i64(kind_at).unwrap_or(0), &c.text(name_at)));
    }
}

impl Message {
    /// What the log shows: the text, else what was sent, joined.
    pub fn body(&self, attachments: &HashMap<String, Vec<String>>) -> String {
        let labels = attachments.get(&self.msg_id).map(|l| l.join(", ")).unwrap_or_default();
        match (self.text.trim().is_empty(), labels.is_empty()) {
            (false, true) => self.text.clone(),
            (false, false) => format!("{}\n[{labels}]", self.text),
            (true, false) => labels,
            (true, true) if self.sticker => "Sticker".into(),
            (true, true) => "Message".into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"{"name":null,"step":[1,
        [5,"executeFirstBlockForSyncTransaction",[19,"1"],[19,"7333"],"CUR_A","CUR_B",[19,"1"],false,[19,"0"],false,[19,"1"]],
        [1,[5,"verifyThreadExists",[19,"100004321"],[19,"1"],"inbox",[19,"-1"],[19,"80"],[19,"1"]]],
        [1,[5,"verifyContactRowExists",[19,"100004321"],[19,"1"],"https://pic",  "Freja Lund"]],
        [4,0,1,[5,"insertMessage","hi there",[9],[19,"80"],[19,"100004321"],[9],[19,"1734000000000"],[19,"1734000000000"],[19,"0"],"mid.$cAAB",
            "7273000000000000000",[19,"100004321"],[9],false,[19,"0"],[9],[19,"3"],[19,"3"],false,[9]]],
        [23,[19,"1"],[5,"insertMessage","",[9],[19,"80"],[19,"100004321"],[9],[19,"1734000000500"],[9],[9],"mid.$photo","1",[19,"100004321"],[9],false]],
        [23,[30,[19,"1"],[19,"1"]],[5,"insertMessage","skipped",[9],[9],[19,"1"],[9],[9],[9],[9],"mid.$x"]],
        [5,"insertBlobAttachment","IMG_1.jpg",[19,"1000"],[9],[9],[9],[9],[9],[9],[9],[9],[9],[9],[9],[9],[9],[9],[9],[9],[9],[9],[9],[9],[9],[9],[9],[9],[9],[19,"100004321"],[9],[19,"2"],"image/jpeg",[9],"mid.$photo"],
        [5,"deleteThenInsertThread",[19,"1734000000500"],[19,"1734000000000"],"","Climbing",[9],[9],[9],[19,"555"],[19,"0"],[19,"2"],"inbox"],
        [5,"markThreadReadV2",[19,"555"],[19,"1734000000400"]],
        [5,"editMessage","mid.$cAAB",[19,"80"],"hi there!",[19,"1"]],
        [5,"handleRepliesOnUnsend",[19,"555"],"mid.$gone"],
        [5,"deleteMessage",[19,"555"],"mid.$gone"],
        [5,"deleteMessage",[19,"555"],"mid.$hidden"],
        [5,"executeFinallyBlockForSyncTransaction",false,[19,"1"],[19,"7333"]]
    ]}"#;

    #[test]
    fn runs_the_program_and_reads_its_calls() {
        let calls = decode_payload(SAMPLE).unwrap();
        let names: Vec<&str> = calls.iter().map(|c| c.name.as_str()).collect();
        // The IF whose condition is a comparison (not an integer) runs no branch, as in
        // Messenger's own client.
        assert!(!calls.iter().any(|c| c.args.first() == Some(&Ls::Str("skipped".into()))));
        assert_eq!(names.first(), Some(&"executeFirstBlockForSyncTransaction"));
        assert_eq!(calls[3].args[2], Ls::I64(80));
        assert_eq!(calls[3].i64(5), Some(1734000000000));

        let b = interpret(&calls);
        assert_eq!(b.cursors, vec![Cursor { database: 1, current: "CUR_A".into(), next: "CUR_B".into(), resync: false, send_params: false }]);
        assert_eq!(b.contacts, vec![("100004321".to_string(), "Freja Lund".to_string())]);
        assert_eq!(b.messages.len(), 2);
        let m = &b.messages[0];
        assert_eq!((m.thread_key.as_str(), m.msg_id.as_str(), m.sender_id.as_str(), m.at), ("100004321", "mid.$cAAB", "100004321", 1734000000000));
        assert_eq!(m.body(&b.attachments), "hi there");
        assert_eq!(b.messages[1].body(&b.attachments), "Photo");
        let group = b.threads.iter().find(|t| t.key == "555").unwrap();
        assert_eq!((group.name.as_str(), group.is_group(), group.encrypted()), ("Climbing", Some(true), Some(false)));
        assert_eq!(b.read, vec![("555".to_string(), 1734000000400)]);
        assert_eq!(b.edits, vec![("mid.$cAAB".to_string(), "hi there!".to_string())]);
        assert_eq!(b.unsent, vec!["mid.$gone".to_string()], "only an unsend erases a message");
    }

    #[test]
    fn encrypted_threads_and_labels() {
        let t = Thread { key: "1".into(), thread_type: Some(15), ..Default::default() };
        assert_eq!((t.encrypted(), t.is_group()), (Some(true), Some(false)));
        let t = Thread { key: "2".into(), folder: "e2ee_cutover".into(), ..Default::default() };
        assert_eq!(t.encrypted(), Some(true));
        assert!(!Thread { key: "-1".into(), thread_type: Some(6), ..Default::default() }.is_chat());
        assert_eq!(attachment_label(6, "cv.pdf"), "File: cv.pdf");
        let m = Message { msg_id: "x".into(), text: "".into(), sticker: true, ..Default::default() };
        assert_eq!(m.body(&HashMap::new()), "Sticker");
    }
}
