use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::de::DeserializeOwned;
use tauri::{plugin::PluginApi, AppHandle, Runtime};

use crate::models::*;

pub fn init<R: Runtime, C: DeserializeOwned>(
    app: &AppHandle<R>,
    _api: PluginApi<R, C>,
) -> crate::Result<RelayPhone<R>> {
    Ok(RelayPhone {
        _app: app.clone(),
        sent: Mutex::new(Vec::new()),
    })
}

/// Desktop simulator: provides sample contacts and SMS/call history off Android, and
/// keeps texts "sent" during the session so the composer can be tried out.
pub struct RelayPhone<R: Runtime> {
    _app: AppHandle<R>,
    sent: Mutex<Vec<SmsMessage>>,
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

const DAY_MS: i64 = 24 * 60 * 60 * 1000;

impl<R: Runtime> RelayPhone<R> {
    pub async fn permissions(&self) -> crate::Result<PermissionStatus> {
        Ok(PermissionStatus {
            contacts: true,
            sms: true,
            calls: true,
            can_send: true,
            notifications: true,
            default_sms: false,
            default_sms_app: String::new(),
            chats: false,
            whatsapp: false,
            messenger: false,
        })
    }

    pub async fn request_permission(&self, _kind: &str) -> crate::Result<PermissionStatus> {
        self.permissions().await
    }

    pub async fn list_contacts(&self) -> crate::Result<Vec<DeviceContact>> {
        Ok(vec![
            DeviceContact {
                lookup_key: "sim:freja".into(),
                name: "Freja Lindholm".into(),
                given_name: Some("Freja".into()),
                family_name: Some("Lindholm".into()),
                phones: vec!["+45 20 41 88 12".into()],
                emails: vec!["freja@nordicstudio.dk".into()],
                company: Some("Nordic Studio".into()),
                job_title: Some("Design Partner".into()),
                note: Some("Met at Copenhagen Design Week".into()),
            },
            DeviceContact {
                lookup_key: "sim:kasper".into(),
                name: "Kasper Vestergaard".into(),
                given_name: Some("Kasper".into()),
                family_name: Some("Vestergaard".into()),
                phones: vec!["+45 28 73 19 04".into()],
                emails: vec!["kasper@vestergaard.io".into()],
                company: Some("Vestergaard Labs".into()),
                job_title: Some("Founder".into()),
                note: None,
            },
            DeviceContact {
                lookup_key: "sim:clara".into(),
                name: "Clara Nørgaard".into(),
                given_name: Some("Clara".into()),
                family_name: Some("Nørgaard".into()),
                phones: vec!["+45 31 55 42 90".into()],
                emails: vec!["clara@norgaard.dk".into()],
                company: Some("København Ventures".into()),
                job_title: Some("Principal".into()),
                note: None,
            },
            DeviceContact {
                lookup_key: "sim:mikkel".into(),
                name: "Mikkel Holm".into(),
                given_name: Some("Mikkel".into()),
                family_name: Some("Holm".into()),
                phones: vec!["+45 40 12 77 31".into()],
                emails: vec!["mikkel@holm.dev".into()],
                company: Some("Holm Systems".into()),
                job_title: Some("Staff Engineer".into()),
                note: Some("Rust & Elm enthusiast".into()),
            },
        ])
    }

    pub async fn latest_touches(&self) -> crate::Result<Vec<PhoneTouch>> {
        let now = now_ms();
        Ok(vec![
            PhoneTouch {
                phone_suffix: "0418812".into(),
                at: now - 2 * DAY_MS,
                channel: "sms".into(),
            },
            PhoneTouch {
                phone_suffix: "8731904".into(),
                at: now - 16 * DAY_MS,
                channel: "calls".into(),
            },
            PhoneTouch {
                phone_suffix: "1554290".into(),
                at: now - 5 * DAY_MS,
                channel: "sms".into(),
            },
            PhoneTouch {
                phone_suffix: "0127731".into(),
                at: now - 34 * DAY_MS,
                channel: "calls".into(),
            },
        ])
    }

    /// Calls only, like Android: texts are read in the conversation, not the history.
    pub async fn person_history(&self, phones: Vec<String>) -> crate::Result<Vec<ChannelEvent>> {
        let mut events = self.simulated_history(phones)?;
        events.retain(|e| e.channel != "sms");
        Ok(events)
    }

    fn simulated_history(&self, phones: Vec<String>) -> crate::Result<Vec<ChannelEvent>> {
        let now = now_ms();
        let joined = phones.join(" ");
        if joined.contains("88 12") {
            return Ok(vec![
                ChannelEvent {
                    channel: "sms".into(),
                    kind: "text".into(),
                    direction: "incoming".into(),
                    at: now - 2 * DAY_MS,
                    body: "Coffee at Prolog Thursday morning? Would love to see the new build.".into(),
                    duration_seconds: 0,
                },
                ChannelEvent {
                    channel: "sms".into(),
                    kind: "text".into(),
                    direction: "outgoing".into(),
                    at: now - 2 * DAY_MS - 3600_000,
                    body: "Sounds great — 09:30 works well for me.".into(),
                    duration_seconds: 0,
                },
                ChannelEvent {
                    channel: "calls".into(),
                    kind: "call".into(),
                    direction: "outgoing".into(),
                    at: now - 9 * DAY_MS,
                    body: "Outgoing call".into(),
                    duration_seconds: 412,
                },
            ]);
        }
        if joined.contains("19 04") {
            return Ok(vec![ChannelEvent {
                channel: "calls".into(),
                kind: "call".into(),
                direction: "incoming".into(),
                at: now - 16 * DAY_MS,
                body: "Incoming call".into(),
                duration_seconds: 685,
            }]);
        }
        Ok(vec![])
    }

    pub async fn sms_thread(
        &self,
        phones: Vec<String>,
        thread_id: Option<i64>,
        before: Option<i64>,
        limit: u32,
    ) -> crate::Result<SmsThread> {
        let now = now_ms();
        let joined = phones.join(" ");
        let (address, script): (&str, &[SimSms]) = match thread_id {
            Some(1) => ("+4520418812", FREJA_THREAD),
            Some(2) => ("+4531554290", CLARA_THREAD),
            Some(3) => ("PostNord", POSTNORD_THREAD),
            Some(_) => return Ok(SmsThread::default()),
            None if joined.contains("88 12") || joined.contains("20418812") => ("+4520418812", FREJA_THREAD),
            None if joined.contains("42 90") || joined.contains("31554290") => ("+4531554290", CLARA_THREAD),
            None => ("", &[]),
        };
        let suffixes: Vec<String> = phones.iter().filter_map(|p| sim_suffix(p)).collect();

        // Oldest first.
        let mut all: Vec<SmsMessage> = script
            .iter()
            .enumerate()
            .map(|(idx, m)| SmsMessage {
                id: idx as i64 + 1,
                address: address.into(),
                direction: if m.outgoing { "outgoing" } else { "incoming" }.into(),
                status: if m.outgoing {
                    if m.failed { "failed" } else { "sent" }
                } else {
                    "received"
                }
                .into(),
                at: now - m.minutes_ago * 60_000,
                body: m.body.into(),
                read: true,
                images: Vec::new(),
            })
            .collect();
        let sent = self.sent.lock().map(|s| s.clone()).unwrap_or_default();
        all.extend(sent.into_iter().filter(|m| {
            sim_suffix(&m.address).is_some_and(|s| suffixes.contains(&s))
                || (!address.is_empty() && sim_suffix(&m.address) == sim_suffix(address))
        }));
        all.sort_by_key(|m| m.at);
        Ok(page_thread(all, before, limit))
    }

    pub async fn conversations(&self, _limit: u32) -> crate::Result<Vec<Conversation>> {
        let now = now_ms();
        let latest = |thread_id: i64, address: &str, script: &[SimSms], unread: i64| {
            let last = script.iter().min_by_key(|m| m.minutes_ago).expect("sim thread");
            Conversation {
                thread_id,
                address: address.into(),
                at: now - last.minutes_ago * 60_000,
                direction: if last.outgoing { "outgoing" } else { "incoming" }.into(),
                status: if last.outgoing { "sent" } else { "received" }.into(),
                snippet: last.body.into(),
                unread,
                unread_at: if unread > 0 {
                    vec![now - last.minutes_ago * 60_000]
                } else {
                    vec![]
                },
                replied: script.iter().any(|m| m.outgoing),
                is_group: false,
            }
        };
        let mut list = vec![
            latest(1, "+4520418812", FREJA_THREAD, 0),
            latest(2, "+4531554290", CLARA_THREAD, 0),
            latest(3, "PostNord", POSTNORD_THREAD, 1),
        ];
        list.sort_by_key(|c| -c.at);
        Ok(list)
    }

    pub async fn mark_read(&self, _phones: Vec<String>, _thread_id: Option<i64>) -> crate::Result<()> {
        Ok(())
    }

    pub async fn send_sms(&self, to: &str, body: &str) -> crate::Result<()> {
        let mut sent = self
            .sent
            .lock()
            .map_err(|_| crate::Error::Message("Simulator lock poisoned".into()))?;
        let id = 10_000 + sent.len() as i64;
        sent.push(SmsMessage {
            id,
            address: to.into(),
            direction: "outgoing".into(),
            status: "sent".into(),
            at: now_ms(),
            body: body.into(),
            read: true,
            images: Vec::new(),
        });
        Ok(())
    }

    pub async fn send_mms(&self, to: &str, body: &str, attachments: Vec<String>) -> crate::Result<()> {
        let note = format!("[{} file(s)] {body}", attachments.len());
        self.send_sms(to, note.trim()).await
    }

    pub async fn pick_attachments(&self) -> crate::Result<AttachmentsResponse> {
        Ok(AttachmentsResponse::default())
    }

    /// Desktop has no login page: paste the cookies instead.
    pub async fn facebook_login(&self, _fresh: bool) -> crate::Result<String> {
        Err(crate::Error::Message(
            "No Facebook login page on desktop: paste the facebook.com cookies instead".into(),
        ))
    }

    pub async fn facebook_forget(&self) -> crate::Result<()> {
        Ok(())
    }

    pub async fn set_signal_linking(&self, _active: bool) -> crate::Result<()> {
        Ok(())
    }

    pub async fn set_linking(&self, _active: bool, _app: &str) -> crate::Result<()> {
        Ok(())
    }

    pub async fn discard_attachment(&self, _id: &str) -> crate::Result<()> {
        Ok(())
    }

    pub async fn chat_conversations(&self, _limit: u32) -> crate::Result<Vec<ChatConversation>> {
        Ok(vec![])
    }

    pub async fn chat_thread(
        &self,
        _app: &str,
        _thread_key: &str,
        _before: Option<i64>,
        _limit: u32,
    ) -> crate::Result<ChatThread> {
        Ok(ChatThread::default())
    }

    pub async fn chat_mark_read(&self, _app: &str, _thread_key: &str) -> crate::Result<()> {
        Ok(())
    }

    pub async fn chat_touches(&self) -> crate::Result<Vec<ChatTouch>> {
        Ok(vec![])
    }

    pub async fn chat_reply(&self, _app: &str, _thread_key: &str, _body: &str) -> crate::Result<()> {
        Ok(())
    }

    pub async fn open_chat(&self, _app: &str, _thread_key: &str, _phone: &str, _text: &str) -> crate::Result<()> {
        Ok(())
    }

    pub async fn open_chat_access(&self) -> crate::Result<()> {
        Ok(())
    }

    pub async fn open_signal(&self, _phone: &str) -> crate::Result<()> {
        Ok(())
    }

    pub async fn open_app_info(&self) -> crate::Result<()> {
        Ok(())
    }

    pub async fn request_default_sms(&self) -> crate::Result<PermissionStatus> {
        self.permissions().await
    }

    pub async fn open_default_apps_settings(&self) -> crate::Result<()> {
        Ok(())
    }

    pub async fn take_launch_request(&self) -> crate::Result<Option<LaunchRequest>> {
        Ok(None)
    }

    pub async fn set_system_bars(&self, _dark: bool, _color: &str) -> crate::Result<()> {
        Ok(())
    }

    pub async fn open_contact(&self, _lookup_key: &str) -> crate::Result<()> {
        Ok(())
    }

    pub async fn open_sms(&self, _phone: &str, _body: &str) -> crate::Result<()> {
        Ok(())
    }

    pub async fn open_dialer(&self, _phone: &str) -> crate::Result<()> {
        Ok(())
    }

    pub async fn open_email(&self, _email: &str, _subject: &str, _body: &str) -> crate::Result<()> {
        Ok(())
    }

    pub async fn list_sims(&self) -> crate::Result<serde_json::Value> {
        Ok(serde_json::json!({ "canList": true, "sims": [], "selected": -1 }))
    }

    pub async fn set_sms_sim(&self, _id: i32) -> crate::Result<()> {
        Ok(())
    }

    pub async fn set_agenda(&self, _items_json: &str) -> crate::Result<()> {
        Ok(())
    }

    pub async fn share_image(&self, _png_base64: &str, _file_name: &str, _text: &str) -> crate::Result<()> {
        Ok(())
    }
}

/// Takes the newest `limit` messages strictly older than `before` from an oldest-first list.
fn page_thread(mut all: Vec<SmsMessage>, before: Option<i64>, limit: u32) -> SmsThread {
    if let Some(before) = before {
        all.retain(|m| m.at < before);
    }
    let limit = limit.max(1) as usize;
    let has_more = all.len() > limit;
    let messages = all.split_off(all.len().saturating_sub(limit));
    SmsThread { messages, has_more }
}

fn sim_suffix(raw: &str) -> Option<String> {
    let digits: String = raw.chars().filter(|c| c.is_ascii_digit()).collect();
    (digits.len() >= 5).then(|| digits[digits.len().saturating_sub(7)..].to_string())
}

struct SimSms {
    minutes_ago: i64,
    outgoing: bool,
    failed: bool,
    body: &'static str,
}

const fn sms(minutes_ago: i64, outgoing: bool, body: &'static str) -> SimSms {
    SimSms { minutes_ago, outgoing, failed: false, body }
}

const HOUR: i64 = 60;
const DAY: i64 = 24 * HOUR;

const FREJA_THREAD: &[SimSms] = &[
    sms(41 * DAY + 3 * HOUR, false, "Hi! It's Freja from Design Week — great chatting about Relay."),
    sms(41 * DAY + 2 * HOUR, true, "Likewise! Let's stay in touch. Sending you the deck tonight."),
    sms(41 * DAY + HOUR, false, "Perfect, thank you 🙏"),
    sms(30 * DAY + 5 * HOUR, true, "Deck is in your inbox. Curious what you think of the onboarding flow."),
    sms(30 * DAY + 2 * HOUR, false, "Read it on the train. The check-in idea is lovely. The colour palette less so 😅"),
    sms(30 * DAY + 2 * HOUR - 4, false, "Happy to do a pass on it if you want."),
    sms(30 * DAY + HOUR, true, "Yes please! No rush."),
    sms(21 * DAY + 6 * HOUR, false, "Sketches attached in email. Went with a darker, botanical direction."),
    sms(21 * DAY + 5 * HOUR, true, "These are gorgeous. Shipping the dark theme first."),
    sms(14 * DAY + 3 * HOUR, true, "Are you around for Distortion this year?"),
    sms(14 * DAY + 2 * HOUR, false, "Sadly travelling — Lisbon until the 20th."),
    sms(14 * DAY + 2 * HOUR - 1, false, "Next time!"),
    sms(9 * DAY + 4 * HOUR, true, "Back in town? Called earlier, will try again tomorrow."),
    sms(9 * DAY + 3 * HOUR, false, "Just landed, ring me tomorrow afternoon"),
    sms(2 * DAY + HOUR + 30, true, "Sounds great — 09:30 works well for me."),
    sms(2 * DAY, false, "Coffee at Prolog Thursday morning? Would love to see the new build."),
    sms(5 * HOUR, true, "See you tomorrow — I'll bring the phone with the new SMS reader 📱"),
    sms(4 * HOUR + 52, false, "Can't wait!"),
    SimSms { minutes_ago: 3, outgoing: true, failed: true, body: "Running 5 min late" },
];

const POSTNORD_THREAD: &[SimSms] = &[
    sms(3 * DAY, false, "Your parcel is on its way. Track it: https://tracking.example/XK29384756"),
    sms(50, false, "Your parcel is ready for pickup at Netto Nørrebrogade. Code: 4821"),
];

const CLARA_THREAD: &[SimSms] = &[
    sms(12 * DAY + 2 * HOUR, true, "Hi Clara, thanks for the intro call today."),
    sms(12 * DAY + HOUR, false, "My pleasure. Send over the one-pager when ready."),
    sms(5 * DAY + 3 * HOUR, true, "One-pager sent. Let me know if anything is unclear."),
    sms(5 * DAY, false, "Got it — reviewing with the partners on Monday."),
];

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(at: i64) -> SmsMessage {
        SmsMessage {
            id: at,
            address: "+4500000000".into(),
            direction: "incoming".into(),
            status: "received".into(),
            at,
            body: format!("m{at}"),
            read: true,
            images: Vec::new(),
        }
    }

    #[test]
    fn pages_backwards_from_newest() {
        let all: Vec<_> = (1..=10).map(msg).collect();

        let first = page_thread(all.clone(), None, 4);
        assert_eq!(first.messages.iter().map(|m| m.at).collect::<Vec<_>>(), vec![7, 8, 9, 10]);
        assert!(first.has_more);

        let second = page_thread(all.clone(), Some(7), 4);
        assert_eq!(second.messages.iter().map(|m| m.at).collect::<Vec<_>>(), vec![3, 4, 5, 6]);
        assert!(second.has_more);

        let last = page_thread(all, Some(3), 4);
        assert_eq!(last.messages.iter().map(|m| m.at).collect::<Vec<_>>(), vec![1, 2]);
        assert!(!last.has_more);
    }
}
