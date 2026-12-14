//! "Waiting on you": one-to-one conversations with people where they wrote last.
//!
//! No guessing about what a message means: a conversation waits on a reply when the latest
//! message is theirs, it's with a person (People, not a group), it came in within the last
//! two weeks, and it hasn't been handled. It shows once it has waited a few hours, so a
//! conversation still going on isn't flagged.
//!
//! Handled: you wrote back (then the latest message is yours), you marked it
//! "Conversation over" (until they write again), or, for WhatsApp and Messenger, you opened
//! the chat in its app, where Relay can't see your reply.

use std::collections::HashMap;

use diesel::prelude::*;
use diesel::sqlite::SqliteConnection;

use crate::categories;
use crate::db::DbResult;
use crate::models::ConversationDto;
use crate::schema::reply_dismissals;

const HOUR_MS: i64 = 60 * 60 * 1000;

/// How long a message waits before it counts as unanswered.
pub const GRACE_MS: i64 = 4 * HOUR_MS;

/// Older messages are left alone: an old conversation where they had the last word ended.
pub const LOOKBACK_MS: i64 = 14 * 24 * HOUR_MS;

/// What Relay knows of a conversation beyond its latest message.
#[derive(Debug, Clone, Copy, Default)]
pub struct Handling {
    pub is_group: bool,
    /// When the chat was opened in its own app (WhatsApp, Messenger); 0 if never.
    pub opened_at: i64,
    /// When it was marked "Conversation over"; 0 if never.
    pub dismissed_at: i64,
}

/// When `convo` falls due as waiting on a reply (ms), or `None` if it isn't waiting.
pub fn reply_due_at(convo: &ConversationDto, handling: Handling, now: i64) -> Option<i64> {
    let waiting = convo.direction == "incoming"
        && convo.category == categories::PEOPLE
        && !handling.is_group
        && convo.at > handling.opened_at
        && convo.at > handling.dismissed_at
        && convo.at >= now - LOOKBACK_MS;
    waiting.then_some(convo.at + GRACE_MS)
}

/// Conversations marked "Conversation over": key -> when.
pub fn dismissals(conn: &mut SqliteConnection) -> DbResult<HashMap<String, i64>> {
    Ok(reply_dismissals::table
        .select((reply_dismissals::conversation_key, reply_dismissals::dismissed_at))
        .load::<(String, i64)>(conn)
        .map_err(|e| e.to_string())?
        .into_iter()
        .collect())
}

/// Marks a conversation "Conversation over" as of `at`: it waits again once they write after.
pub fn dismiss(conn: &mut SqliteConnection, key: &str, at: i64) -> DbResult<()> {
    if key.trim().is_empty() {
        return Err("No conversation to mark over.".into());
    }
    diesel::replace_into(reply_dismissals::table)
        .values((reply_dismissals::conversation_key.eq(key), reply_dismissals::dismissed_at.eq(at)))
        .execute(conn)
        .map_err(|e| e.to_string())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::open_in_memory;

    const NOW: i64 = 1_800_000_000_000;

    fn convo(direction: &str, at: i64, category: &str) -> ConversationDto {
        ConversationDto {
            channel: "sms".into(),
            thread_id: 1,
            thread_key: String::new(),
            title: String::new(),
            address: "+4560178410".into(),
            at,
            direction: direction.into(),
            status: "received".into(),
            snippet: "Hvornår er du på Fyn?".into(),
            unread: 1,
            category: category.into(),
            category_key: "sms:60178410".into(),
            is_group: false,
            reply_due_at: None,
        }
    }

    #[test]
    fn waits_when_they_wrote_last() {
        let at = NOW - HOUR_MS;
        let c = convo("incoming", at, categories::PEOPLE);
        assert_eq!(reply_due_at(&c, Handling::default(), NOW), Some(at + GRACE_MS));
    }

    #[test]
    fn not_when_you_wrote_last_or_it_is_not_a_person() {
        let at = NOW - HOUR_MS;
        let none = Handling::default();
        assert_eq!(reply_due_at(&convo("outgoing", at, categories::PEOPLE), none, NOW), None);
        assert_eq!(reply_due_at(&convo("incoming", at, categories::OTHER), none, NOW), None);
        let group = Handling { is_group: true, ..none };
        assert_eq!(reply_due_at(&convo("incoming", at, categories::PEOPLE), group, NOW), None);
    }

    #[test]
    fn old_conversations_are_left_alone() {
        let none = Handling::default();
        let old = convo("incoming", NOW - LOOKBACK_MS - 1, categories::PEOPLE);
        assert_eq!(reply_due_at(&old, none, NOW), None);
        let recent = convo("incoming", NOW - LOOKBACK_MS + 1, categories::PEOPLE);
        assert!(reply_due_at(&recent, none, NOW).is_some());
    }

    #[test]
    fn dismissed_or_opened_until_they_write_again() {
        let at = NOW - 2 * HOUR_MS;
        let c = convo("incoming", at, categories::PEOPLE);
        let over = Handling { dismissed_at: at + 1, ..Handling::default() };
        assert_eq!(reply_due_at(&c, over, NOW), None);
        let opened = Handling { opened_at: at + 1, ..Handling::default() };
        assert_eq!(reply_due_at(&c, opened, NOW), None);
        // A newer message from them: waiting again.
        let again = convo("incoming", at + 2, categories::PEOPLE);
        assert!(reply_due_at(&again, over, NOW).is_some());
        assert!(reply_due_at(&again, opened, NOW).is_some());
    }

    #[test]
    fn dismissals_are_kept_and_replaced() {
        let mut conn = open_in_memory().expect("db");
        dismiss(&mut conn, "sms:60178410", 10).expect("dismiss");
        dismiss(&mut conn, "sms:60178410", 20).expect("dismiss again");
        dismiss(&mut conn, "whatsapp:abc", 5).expect("dismiss chat");
        assert!(dismiss(&mut conn, " ", 5).is_err());
        let all = dismissals(&mut conn).expect("load");
        assert_eq!(all.len(), 2);
        assert_eq!(all["sms:60178410"], 20);
        assert_eq!(all["whatsapp:abc"], 5);
    }
}
