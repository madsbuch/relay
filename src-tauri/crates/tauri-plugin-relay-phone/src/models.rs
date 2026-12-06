use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionStatus {
    pub contacts: bool,
    pub sms: bool,
    pub calls: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceContact {
    pub lookup_key: String,
    pub name: String,
    pub given_name: Option<String>,
    pub family_name: Option<String>,
    pub phones: Vec<String>,
    pub emails: Vec<String>,
    pub company: Option<String>,
    pub job_title: Option<String>,
    pub note: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContactsResponse {
    pub contacts: Vec<DeviceContact>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PhoneTouch {
    pub phone_suffix: String,
    pub at: i64,
    pub channel: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TouchesResponse {
    pub touches: Vec<PhoneTouch>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChannelEvent {
    pub channel: String,
    pub kind: String,
    pub direction: String,
    pub at: i64,
    pub body: String,
    pub duration_seconds: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryResponse {
    pub events: Vec<ChannelEvent>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SmsMessage {
    pub id: i64,
    pub address: String,
    /// "incoming" | "outgoing"
    pub direction: String,
    /// "received" | "sent" | "sending" | "failed"
    pub status: String,
    pub at: i64,
    pub body: String,
    pub read: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SmsThread {
    /// Oldest first.
    pub messages: Vec<SmsMessage>,
    /// True when older messages exist before the first one returned.
    pub has_more: bool,
}
