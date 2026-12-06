//! Sorting conversations into People and Other (one-time codes, shops, deliveries).
//!
//! People: Signal chats, anyone in your contacts, and any number you have written to.
//! Other: named senders ("PostNord"), short codes, and numbers that only ever wrote to
//! you. A conversation moved by hand stays where it was put (`conversation_categories`).

use std::collections::{HashMap, HashSet};

use diesel::prelude::*;
use diesel::sqlite::SqliteConnection;

use crate::db::{self, DbResult};
use crate::schema::{conversation_categories, people};

pub const PEOPLE: &str = "people";
pub const OTHER: &str = "other";

pub fn sms_key(address: &str) -> String {
    format!("sms:{}", db::sms_address_key(address))
}

pub fn signal_key(thread_key: &str) -> String {
    format!("signal:{thread_key}")
}

/// Conversations moved by hand: key -> category.
pub fn overrides(conn: &mut SqliteConnection) -> DbResult<HashMap<String, String>> {
    Ok(conversation_categories::table
        .select((conversation_categories::conversation_key, conversation_categories::category))
        .load::<(String, String)>(conn)
        .map_err(|e| e.to_string())?
        .into_iter()
        .collect())
}

/// Moves a conversation to People or Other.
pub fn set(conn: &mut SqliteConnection, key: &str, category: &str) -> DbResult<()> {
    if category != PEOPLE && category != OTHER {
        return Err(format!("Unknown category: {category}"));
    }
    diesel::replace_into(conversation_categories::table)
        .values((
            conversation_categories::conversation_key.eq(key),
            conversation_categories::category.eq(category),
        ))
        .execute(conn)
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// The phone-number suffixes of everyone in the contacts.
pub fn contact_suffixes(conn: &mut SqliteConnection) -> DbResult<HashSet<String>> {
    let rows = people::table
        .select(people::phones_json)
        .load::<String>(conn)
        .map_err(|e| e.to_string())?;
    Ok(rows
        .iter()
        .flat_map(|json| serde_json::from_str::<Vec<String>>(json).unwrap_or_default())
        .filter_map(|phone| db::phone_suffix(&phone))
        .collect())
}

/// Where an SMS conversation belongs when it hasn't been moved by hand.
pub fn classify_sms(address: &str, replied: bool, contacts: &HashSet<String>) -> &'static str {
    let digits = address.chars().filter(|c| c.is_ascii_digit()).count();
    let named = address.chars().any(|c| c.is_alphabetic());
    if named || digits <= 6 {
        // "PostNord", "TDC", 1234: senders that aren't people.
        return OTHER;
    }
    let known = db::phone_suffix(address).is_some_and(|s| contacts.contains(&s));
    if known || replied {
        PEOPLE
    } else {
        OTHER
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn people_are_contacts_and_numbers_you_wrote_to() {
        let contacts: HashSet<String> = [db::phone_suffix("+45 20 41 88 12").unwrap()].into();
        assert_eq!(classify_sms("+4520418812", false, &contacts), PEOPLE);
        assert_eq!(classify_sms("+4529888618", true, &contacts), PEOPLE);
        assert_eq!(classify_sms("+447873077777", false, &contacts), OTHER);
        assert_eq!(classify_sms("SENDIT", true, &contacts), OTHER);
        assert_eq!(classify_sms("1272", false, &contacts), OTHER);
        assert_eq!(classify_sms("Danske Bank", false, &contacts), OTHER);
    }

    #[test]
    fn moves_by_hand_are_kept() {
        let mut conn = db::open_in_memory().expect("db");
        set(&mut conn, &sms_key("+4593898916"), PEOPLE).expect("move");
        set(&mut conn, &sms_key("+45 93 89 89 16"), OTHER).expect("move back");
        assert!(set(&mut conn, "sms:x", "spam").is_err());
        let moved = overrides(&mut conn).expect("load");
        assert_eq!(moved.len(), 1);
        assert_eq!(moved[&sms_key("+4593898916")], OTHER);
    }
}
