use serde::{de::DeserializeOwned, Serialize};
use serde_json::json;
use tauri::{
    plugin::{PluginApi, PluginHandle},
    AppHandle, Runtime,
};

use crate::models::*;

const PLUGIN_IDENTIFIER: &str = "dk.madsbuch.relay.phone";

pub fn init<R: Runtime, C: DeserializeOwned>(
    _app: &AppHandle<R>,
    api: PluginApi<R, C>,
) -> crate::Result<RelayPhone<R>> {
    let handle = api.register_android_plugin(PLUGIN_IDENTIFIER, "RelayPhonePlugin")?;
    Ok(RelayPhone(handle))
}

pub struct RelayPhone<R: Runtime>(PluginHandle<R>);

impl<R: Runtime> RelayPhone<R> {
    async fn call<T: DeserializeOwned>(
        &self,
        command: &str,
        payload: impl Serialize,
    ) -> crate::Result<T> {
        self.0
            .run_mobile_plugin_async(command, payload)
            .await
            .map_err(Into::into)
    }

    pub async fn permissions(&self) -> crate::Result<PermissionStatus> {
        self.call("getPermissions", ()).await
    }

    pub async fn request_permission(&self, kind: &str) -> crate::Result<PermissionStatus> {
        self.call("requestPermission", json!({ "kind": kind })).await
    }

    pub async fn list_contacts(&self) -> crate::Result<Vec<DeviceContact>> {
        let resp: ContactsResponse = self.call("listContacts", ()).await?;
        Ok(resp.contacts)
    }

    pub async fn latest_touches(&self) -> crate::Result<Vec<PhoneTouch>> {
        let resp: TouchesResponse = self.call("latestTouches", ()).await?;
        Ok(resp.touches)
    }

    pub async fn person_history(&self, phones: Vec<String>) -> crate::Result<Vec<ChannelEvent>> {
        let resp: HistoryResponse = self.call("personHistory", json!({ "phones": phones })).await?;
        Ok(resp.events)
    }

    pub async fn sms_thread(
        &self,
        phones: Vec<String>,
        thread_id: Option<i64>,
        before: Option<i64>,
        limit: u32,
    ) -> crate::Result<SmsThread> {
        self.call(
            "smsThread",
            json!({ "phones": phones, "threadId": thread_id, "before": before, "limit": limit }),
        )
        .await
    }

    pub async fn conversations(&self, limit: u32) -> crate::Result<Vec<Conversation>> {
        let resp: ConversationsResponse = self.call("conversations", json!({ "limit": limit })).await?;
        Ok(resp.conversations)
    }

    pub async fn mark_read(&self, phones: Vec<String>, thread_id: Option<i64>) -> crate::Result<()> {
        let _: serde_json::Value = self
            .call("markRead", json!({ "phones": phones, "threadId": thread_id }))
            .await?;
        Ok(())
    }

    pub async fn send_sms(&self, to: &str, body: &str) -> crate::Result<()> {
        let _: serde_json::Value = self
            .call("sendSms", json!({ "to": to, "body": body }))
            .await?;
        Ok(())
    }

    pub async fn send_mms(&self, to: &str, body: &str, attachments: Vec<String>) -> crate::Result<()> {
        let _: serde_json::Value = self
            .call("sendMms", json!({ "to": to, "body": body, "attachments": attachments }))
            .await?;
        Ok(())
    }

    pub async fn pick_attachments(&self) -> crate::Result<AttachmentsResponse> {
        self.call("pickAttachments", ()).await
    }

    /// Facebook's login page; the session's cookies ("name=value; ...") once logged in.
    /// `fresh` logs out of the old session first.
    pub async fn facebook_login(&self, fresh: bool) -> crate::Result<String> {
        let v: serde_json::Value = self.call("facebookLogin", json!({ "fresh": fresh })).await?;
        Ok(v.get("cookies").and_then(|c| c.as_str()).unwrap_or_default().to_string())
    }

    /// Forgets the Facebook session in Android's cookie store.
    pub async fn facebook_forget(&self) -> crate::Result<()> {
        let _: serde_json::Value = self.call("facebookForget", ()).await?;
        Ok(())
    }

    pub async fn set_signal_linking(&self, active: bool) -> crate::Result<()> {
        self.set_linking(active, "signal").await
    }

    /// Keeps Relay awake while it links to `app` ("signal" or "whatsapp").
    pub async fn set_linking(&self, active: bool, app: &str) -> crate::Result<()> {
        let _: serde_json::Value = self
            .call("setSignalLinking", json!({ "active": active, "app": app }))
            .await?;
        Ok(())
    }

    pub async fn discard_attachment(&self, id: &str) -> crate::Result<()> {
        let _: serde_json::Value = self.call("discardAttachment", json!({ "id": id })).await?;
        Ok(())
    }

    pub async fn chat_conversations(&self, limit: u32) -> crate::Result<Vec<ChatConversation>> {
        let resp: ChatConversationsResponse =
            self.call("chatConversations", json!({ "limit": limit })).await?;
        Ok(resp.conversations)
    }

    pub async fn chat_thread(
        &self,
        app: &str,
        thread_key: &str,
        before: Option<i64>,
        limit: u32,
    ) -> crate::Result<ChatThread> {
        self.call(
            "chatThread",
            json!({ "app": app, "threadKey": thread_key, "before": before, "limit": limit }),
        )
        .await
    }

    pub async fn chat_mark_read(&self, app: &str, thread_key: &str) -> crate::Result<()> {
        let _: serde_json::Value = self
            .call("chatMarkRead", json!({ "app": app, "threadKey": thread_key }))
            .await?;
        Ok(())
    }

    pub async fn chat_touches(&self) -> crate::Result<Vec<ChatTouch>> {
        let resp: ChatTouchesResponse = self.call("chatTouches", ()).await?;
        Ok(resp.touches)
    }

    pub async fn chat_reply(&self, app: &str, thread_key: &str, body: &str) -> crate::Result<()> {
        let _: serde_json::Value = self
            .call("chatReply", json!({ "app": app, "threadKey": thread_key, "body": body }))
            .await?;
        Ok(())
    }

    /// Opens a chat in its app; `phone` (a 1:1 chat's number, or "") opens it directly
    /// when the chat isn't one Relay saw in a notification.
    /// Opens a chat in its app; `text`, when given, is written in it (WhatsApp, by number).
    pub async fn open_chat(&self, app: &str, thread_key: &str, phone: &str, text: &str) -> crate::Result<()> {
        let _: serde_json::Value = self
            .call("openChat", json!({ "app": app, "threadKey": thread_key, "phone": phone, "text": text }))
            .await?;
        Ok(())
    }

    pub async fn open_chat_access(&self) -> crate::Result<()> {
        let _: serde_json::Value = self.call("openChatAccess", ()).await?;
        Ok(())
    }

    /// Opens Signal: the chat with `phone` (E.164) when given, else the app.
    pub async fn open_signal(&self, phone: &str) -> crate::Result<()> {
        let _: serde_json::Value = self.call("openSignal", json!({ "phone": phone })).await?;
        Ok(())
    }

    pub async fn open_app_info(&self) -> crate::Result<()> {
        let _: serde_json::Value = self.call("openAppInfo", ()).await?;
        Ok(())
    }

    pub async fn request_default_sms(&self) -> crate::Result<PermissionStatus> {
        self.call("requestDefaultSms", ()).await
    }

    pub async fn open_default_apps_settings(&self) -> crate::Result<()> {
        let _: serde_json::Value = self.call("openDefaultAppsSettings", ()).await?;
        Ok(())
    }

    pub async fn take_launch_request(&self) -> crate::Result<Option<LaunchRequest>> {
        let resp: LaunchRequestResponse = self.call("takeLaunchRequest", ()).await?;
        Ok(resp.request)
    }

    pub async fn set_system_bars(&self, dark: bool, color: &str) -> crate::Result<()> {
        let _: serde_json::Value = self
            .call("setSystemBars", json!({ "dark": dark, "color": color }))
            .await
            .unwrap_or_default();
        Ok(())
    }

    pub async fn open_contact(&self, lookup_key: &str) -> crate::Result<()> {
        let _: serde_json::Value = self
            .call("openContact", json!({ "lookupKey": lookup_key }))
            .await
            .unwrap_or_default();
        Ok(())
    }

    pub async fn open_sms(&self, phone: &str, body: &str) -> crate::Result<()> {
        let _: serde_json::Value = self
            .call("openSms", json!({ "phone": phone, "body": body }))
            .await
            .unwrap_or_default();
        Ok(())
    }

    pub async fn open_dialer(&self, phone: &str) -> crate::Result<()> {
        let _: serde_json::Value = self
            .call("openDialer", json!({ "phone": phone }))
            .await
            .unwrap_or_default();
        Ok(())
    }

    /// Opens the email app on a new email to `email`, with the subject and body when given.
    pub async fn open_email(&self, email: &str, subject: &str, body: &str) -> crate::Result<()> {
        let _: serde_json::Value = self
            .call("openEmail", json!({ "email": email, "subject": subject, "body": body }))
            .await
            .unwrap_or_default();
        Ok(())
    }

    /// The phone's SIMs and the one picked for texts.
    pub async fn list_sims(&self) -> crate::Result<serde_json::Value> {
        self.call("listSims", ()).await
    }

    /// Picks the SIM texts are sent from (-1: automatic).
    pub async fn set_sms_sim(&self, id: i32) -> crate::Result<()> {
        let _: serde_json::Value = self.call("setSmsSim", json!({ "id": id })).await?;
        Ok(())
    }

    /// Replaces the open items behind the to-do notification (a JSON array).
    pub async fn set_agenda(&self, items_json: &str) -> crate::Result<()> {
        let _: serde_json::Value = self
            .call("setAgenda", json!({ "itemsJson": items_json }))
            .await?;
        Ok(())
    }

    pub async fn share_image(&self, png_base64: &str, file_name: &str, text: &str) -> crate::Result<()> {
        let _: serde_json::Value = self
            .call(
                "shareImage",
                json!({ "pngBase64": png_base64, "fileName": file_name, "text": text }),
            )
            .await?;
        Ok(())
    }
}
