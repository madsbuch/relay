use std::time::{SystemTime, UNIX_EPOCH};

use serde::de::DeserializeOwned;
use tauri::{plugin::PluginApi, AppHandle, Runtime};

use crate::models::*;

pub fn init<R: Runtime, C: DeserializeOwned>(
    app: &AppHandle<R>,
    _api: PluginApi<R, C>,
) -> crate::Result<RelayPhone<R>> {
    Ok(RelayPhone(app.clone()))
}

/// Desktop simulator: provides sample contacts and SMS/call history off Android.
pub struct RelayPhone<R: Runtime>(#[allow(dead_code)] AppHandle<R>);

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

    pub async fn person_history(&self, phones: Vec<String>) -> crate::Result<Vec<ChannelEvent>> {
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

    pub async fn open_contact(&self, _lookup_key: &str) -> crate::Result<()> {
        Ok(())
    }

    pub async fn open_sms(&self, _phone: &str, _body: &str) -> crate::Result<()> {
        Ok(())
    }

    pub async fn open_dialer(&self, _phone: &str) -> crate::Result<()> {
        Ok(())
    }

    pub async fn open_email(&self, _email: &str) -> crate::Result<()> {
        Ok(())
    }
}
