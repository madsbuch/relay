use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionStatus {
    pub contacts: bool,
    pub sms: bool,
    pub calls: bool,
    /// SEND_SMS and RECEIVE_SMS.
    #[serde(default)]
    pub can_send: bool,
    #[serde(default)]
    pub notifications: bool,
    /// Relay is the phone's default SMS app.
    #[serde(default)]
    pub default_sms: bool,
    /// The app Android's telephony names as the default SMS app ("" when none).
    #[serde(default)]
    pub default_sms_app: String,
    /// Notification access, through which Relay reads WhatsApp and Messenger chats.
    #[serde(default)]
    pub chats: bool,
    #[serde(default)]
    pub whatsapp: bool,
    #[serde(default)]
    pub messenger: bool,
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
    /// Pictures in a picture message (MMS), as data URLs.
    #[serde(default)]
    pub images: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SmsThread {
    /// Oldest first.
    pub messages: Vec<SmsMessage>,
    /// True when older messages exist before the first one returned.
    pub has_more: bool,
}

/// The latest message of one Android SMS conversation.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Conversation {
    pub thread_id: i64,
    pub address: String,
    pub at: i64,
    pub direction: String,
    pub status: String,
    pub snippet: String,
    pub unread: i64,
    /// When each unread incoming message arrived, newest first (capped).
    #[serde(default)]
    pub unread_at: Vec<i64>,
    /// The user has written in this conversation.
    #[serde(default)]
    pub replied: bool,
    /// A group text (more than one other person).
    #[serde(default)]
    pub is_group: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConversationsResponse {
    pub conversations: Vec<Conversation>,
}

/// A request from a notification or another app to open a conversation.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LaunchRequest {
    /// Empty for things shared to Relay: the user picks who to send them to.
    pub address: String,
    #[serde(default)]
    pub body: String,
    /// Files shared or attached, staged for a picture message.
    #[serde(default)]
    pub attachments: Vec<Attachment>,
}

/// A file staged for a picture message (MMS), known by its id.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Attachment {
    pub id: String,
    pub name: String,
    pub mime: String,
    #[serde(default)]
    pub size: i64,
    /// A thumbnail data URL for pictures; empty otherwise.
    #[serde(default)]
    pub preview: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentsResponse {
    #[serde(default)]
    pub attachments: Vec<Attachment>,
    /// Files that couldn't be attached, and why.
    #[serde(default)]
    pub problems: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LaunchRequestResponse {
    #[serde(default)]
    pub request: Option<LaunchRequest>,
}

/// The latest message of a WhatsApp or Messenger chat, as seen in its notifications.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatConversation {
    /// "whatsapp" | "messenger"
    pub app: String,
    pub thread_key: String,
    pub title: String,
    /// The chat's number, when the app gives it (WhatsApp one-to-one chats).
    #[serde(default)]
    pub phone: String,
    #[serde(default)]
    pub is_group: bool,
    pub direction: String,
    pub at: i64,
    pub snippet: String,
    #[serde(default)]
    pub unread: i64,
    /// When the chat was last opened in its own app (ms; 0 if never seen).
    #[serde(default)]
    pub opened_at: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatConversationsResponse {
    pub conversations: Vec<ChatConversation>,
}

/// A page of a chat, shaped like an SMS thread (`address` names the sender).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatThread {
    pub messages: Vec<SmsMessage>,
    pub has_more: bool,
    /// The chat's notification is showing, so Relay can answer through it.
    #[serde(default)]
    pub can_reply: bool,
}

/// The latest message of a one-to-one chat: a touch with whoever has that number or name.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatTouch {
    pub channel: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub phone: String,
    pub at: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatTouchesResponse {
    pub touches: Vec<ChatTouch>,
}
