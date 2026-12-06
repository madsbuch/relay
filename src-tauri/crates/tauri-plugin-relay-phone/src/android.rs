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
        before: Option<i64>,
        limit: u32,
    ) -> crate::Result<SmsThread> {
        self.call(
            "smsThread",
            json!({ "phones": phones, "before": before, "limit": limit }),
        )
        .await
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

    pub async fn open_email(&self, email: &str) -> crate::Result<()> {
        let _: serde_json::Value = self
            .call("openEmail", json!({ "email": email }))
            .await
            .unwrap_or_default();
        Ok(())
    }
}
