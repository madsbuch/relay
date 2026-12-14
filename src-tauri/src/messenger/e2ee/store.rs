//! Relay's Messenger device and its Signal keys. The device's own keys live in
//! `messenger_e2ee.json`; sessions, other devices' identities, one-time prekeys and group
//! sender keys live in relay.sqlite (`messenger_e2ee_keys`).

use std::sync::Arc;

use async_trait::async_trait;
use diesel::prelude::*;
use diesel::sql_types::{Binary, Text};
use serde::{Deserialize, Serialize};
use wacore_libsignal::protocol::{
    Direction, IdentityChange, IdentityKey, IdentityKeyPair, IdentityKeyStore, KeyPair, PreKeyId, PreKeyRecord,
    PreKeyStore, ProtocolAddress, SenderKeyName, SenderKeyRecord, SenderKeyStore, SessionRecord, SessionStore,
    SignalProtocolError, SignedPreKeyId, SignedPreKeyRecord, SignedPreKeyStore,
};

use super::super::Shared;

pub const DEVICE_FILE: &str = "messenger_e2ee.json";
pub const SIGNED_PREKEY_ID: u32 = 1;

/// Relay's Messenger device: its keys and where Meta registered it.
#[derive(Serialize, Deserialize, Clone)]
pub struct Device {
    pub fbid: String,
    /// The device number Meta gave it (0 until registered).
    #[serde(default)]
    pub wa_device_id: u16,
    pub fb_uuid: String,
    pub registration_id: u32,
    pub noise: KeyPair,
    pub identity: KeyPair,
    pub signed_prekey: KeyPair,
    pub signed_prekey_sig: Vec<u8>,
    /// The next one-time prekey id to hand out.
    pub next_prekey_id: u32,
}

impl Device {
    pub fn new(fbid: &str) -> Device {
        let mut rng = rand10::rng();
        let identity = KeyPair::generate(&mut rng);
        let signed_prekey = KeyPair::generate(&mut rng);
        let sig = identity
            .private_key
            .calculate_signature(&signed_prekey.public_key.serialize(), &mut rng)
            .map(|s| s.to_vec())
            .unwrap_or_default();
        Device {
            fbid: fbid.to_string(),
            wa_device_id: 0,
            fb_uuid: uuid::Uuid::new_v4().to_string(),
            registration_id: rand10::random::<u32>(),
            noise: KeyPair::generate(&mut rng),
            identity,
            signed_prekey,
            signed_prekey_sig: sig,
            next_prekey_id: 1,
        }
    }

    pub fn load(shared: &Shared) -> Option<Device> {
        let text = std::fs::read_to_string(shared.data_dir.join(DEVICE_FILE)).ok()?;
        serde_json::from_str(&text).ok()
    }

    pub fn save(&self, shared: &Shared) {
        if let Ok(text) = serde_json::to_string(self) {
            let tmp = shared.data_dir.join(format!("{DEVICE_FILE}.tmp"));
            if std::fs::write(&tmp, text).is_ok() {
                let _ = std::fs::rename(&tmp, shared.data_dir.join(DEVICE_FILE));
            }
        }
    }

    /// Forgets the device and every key that came with it.
    pub fn forget(shared: &Shared) {
        let _ = std::fs::remove_file(shared.data_dir.join(DEVICE_FILE));
        let _ = shared.db(|c| {
            diesel::sql_query("DELETE FROM messenger_e2ee_keys").execute(c).map(|_| ()).map_err(|e| e.to_string())
        });
    }

    pub fn identity_pair(&self) -> IdentityKeyPair {
        IdentityKeyPair::new(IdentityKey::new(self.identity.public_key), self.identity.private_key.clone())
    }

    pub fn signed_record(&self) -> Result<SignedPreKeyRecord, SignalProtocolError> {
        SignedPreKeyRecord::new(SIGNED_PREKEY_ID.into(), 0u64, &self.signed_prekey, &self.signed_prekey_sig)
    }
}

#[derive(QueryableByName)]
struct Row {
    #[diesel(sql_type = Binary)]
    value: Vec<u8>,
}

fn db_err(e: String) -> SignalProtocolError {
    SignalProtocolError::InvalidState("relay key store", e)
}

/// Where the keys are kept: relay.sqlite (or memory, in tests).
pub trait KeyDb: Send + Sync {
    fn get(&self, kind: &str, name: &str) -> Result<Option<Vec<u8>>, String>;
    fn put(&self, kind: &str, name: &str, value: Vec<u8>) -> Result<(), String>;
    fn delete(&self, kind: &str, name: &str) -> Result<(), String>;
}

impl KeyDb for Shared {
    fn get(&self, kind: &str, name: &str) -> Result<Option<Vec<u8>>, String> {
        let (kind, name) = (kind.to_string(), name.to_string());
        self.db(move |c| {
            diesel::sql_query("SELECT value FROM messenger_e2ee_keys WHERE kind = ? AND name = ?")
                .bind::<Text, _>(kind)
                .bind::<Text, _>(name)
                .get_result::<Row>(c)
                .optional()
                .map(|r| r.map(|r| r.value))
                .map_err(|e| e.to_string())
        })
    }

    fn put(&self, kind: &str, name: &str, value: Vec<u8>) -> Result<(), String> {
        let (kind, name) = (kind.to_string(), name.to_string());
        self.db(move |c| {
            diesel::sql_query("INSERT OR REPLACE INTO messenger_e2ee_keys (kind, name, value) VALUES (?, ?, ?)")
                .bind::<Text, _>(kind)
                .bind::<Text, _>(name)
                .bind::<Binary, _>(value)
                .execute(c)
                .map(|_| ())
                .map_err(|e| e.to_string())
        })
    }

    fn delete(&self, kind: &str, name: &str) -> Result<(), String> {
        let (kind, name) = (kind.to_string(), name.to_string());
        self.db(move |c| {
            diesel::sql_query("DELETE FROM messenger_e2ee_keys WHERE kind = ? AND name = ?")
                .bind::<Text, _>(kind)
                .bind::<Text, _>(name)
                .execute(c)
                .map(|_| ())
                .map_err(|e| e.to_string())
        })
    }
}

/// The Signal stores, backed by a `KeyDb`.
#[derive(Clone)]
pub struct Keys {
    db: Arc<dyn KeyDb>,
    identity: IdentityKeyPair,
    registration_id: u32,
    signed: SignedPreKeyRecord,
}

impl Keys {
    pub fn new(db: Arc<dyn KeyDb>, device: &Device) -> Result<Keys, SignalProtocolError> {
        Ok(Keys {
            db,
            identity: device.identity_pair(),
            registration_id: device.registration_id,
            signed: device.signed_record()?,
        })
    }

    pub fn registration_id(&self) -> u32 {
        self.registration_id
    }

    pub fn get(&self, kind: &str, name: &str) -> Result<Option<Vec<u8>>, SignalProtocolError> {
        self.db.get(kind, name).map_err(db_err)
    }

    pub fn put(&self, kind: &str, name: &str, value: Vec<u8>) -> Result<(), SignalProtocolError> {
        self.db.put(kind, name, value).map_err(db_err)
    }

    pub fn delete(&self, kind: &str, name: &str) -> Result<(), SignalProtocolError> {
        self.db.delete(kind, name).map_err(db_err)
    }
}

/// Keys in memory, for tests.
#[cfg(test)]
#[derive(Default)]
pub struct MemDb(std::sync::Mutex<std::collections::HashMap<(String, String), Vec<u8>>>);

#[cfg(test)]
impl KeyDb for MemDb {
    fn get(&self, kind: &str, name: &str) -> Result<Option<Vec<u8>>, String> {
        Ok(self.0.lock().unwrap().get(&(kind.into(), name.into())).cloned())
    }
    fn put(&self, kind: &str, name: &str, value: Vec<u8>) -> Result<(), String> {
        self.0.lock().unwrap().insert((kind.into(), name.into()), value);
        Ok(())
    }
    fn delete(&self, kind: &str, name: &str) -> Result<(), String> {
        self.0.lock().unwrap().remove(&(kind.into(), name.into()));
        Ok(())
    }
}

#[async_trait]
impl SessionStore for Keys {
    async fn load_session(&self, address: &ProtocolAddress) -> Result<Option<SessionRecord>, SignalProtocolError> {
        match self.get("session", address.as_str())? {
            Some(b) => Ok(Some(SessionRecord::deserialize(&b)?)),
            None => Ok(None),
        }
    }

    async fn store_session(&mut self, address: &ProtocolAddress, record: SessionRecord) -> Result<(), SignalProtocolError> {
        self.put("session", address.as_str(), record.serialize()?)
    }
}

#[async_trait]
impl IdentityKeyStore for Keys {
    async fn get_identity_key_pair(&self) -> Result<IdentityKeyPair, SignalProtocolError> {
        Ok(self.identity.clone())
    }

    async fn get_local_registration_id(&self) -> Result<u32, SignalProtocolError> {
        Ok(self.registration_id)
    }

    async fn save_identity(&mut self, address: &ProtocolAddress, identity: &IdentityKey) -> Result<IdentityChange, SignalProtocolError> {
        let new = identity.serialize().to_vec();
        let old = self.get("identity", address.name())?;
        self.put("identity", address.name(), new.clone())?;
        Ok(IdentityChange::from_changed(old.is_some_and(|o| o != new)))
    }

    async fn is_trusted_identity(&self, _: &ProtocolAddress, _: &IdentityKey, _: Direction) -> Result<bool, SignalProtocolError> {
        // Relay only reads; a contact's new key (a new phone) is accepted, as Messenger does.
        Ok(true)
    }

    async fn get_identity(&self, address: &ProtocolAddress) -> Result<Option<IdentityKey>, SignalProtocolError> {
        match self.get("identity", address.name())? {
            Some(b) => Ok(Some(IdentityKey::decode(&b)?)),
            None => Ok(None),
        }
    }
}

#[async_trait]
impl PreKeyStore for Keys {
    async fn get_pre_key(&self, id: PreKeyId) -> Result<PreKeyRecord, SignalProtocolError> {
        match self.get("prekey", &id.0.to_string())? {
            Some(b) => PreKeyRecord::deserialize(&b),
            None => Err(SignalProtocolError::InvalidPreKeyId),
        }
    }

    async fn save_pre_key(&mut self, id: PreKeyId, record: &PreKeyRecord) -> Result<(), SignalProtocolError> {
        self.put("prekey", &id.0.to_string(), record.serialize()?)
    }

    async fn remove_pre_key(&mut self, id: PreKeyId) -> Result<(), SignalProtocolError> {
        self.delete("prekey", &id.0.to_string())
    }
}

#[async_trait]
impl SignedPreKeyStore for Keys {
    async fn get_signed_pre_key(&self, id: SignedPreKeyId) -> Result<SignedPreKeyRecord, SignalProtocolError> {
        if id.0 == SIGNED_PREKEY_ID {
            Ok(self.signed.clone())
        } else {
            Err(SignalProtocolError::InvalidSignedPreKeyId)
        }
    }

    async fn save_signed_pre_key(&mut self, _: SignedPreKeyId, _: &SignedPreKeyRecord) -> Result<(), SignalProtocolError> {
        Ok(())
    }
}

#[async_trait]
impl SenderKeyStore for Keys {
    async fn store_sender_key(&mut self, name: &SenderKeyName, record: SenderKeyRecord) -> Result<(), SignalProtocolError> {
        self.put("senderkey", name.cache_key(), record.serialize()?)
    }

    async fn load_sender_key(&self, name: &SenderKeyName) -> Result<Option<SenderKeyRecord>, SignalProtocolError> {
        match self.get("senderkey", name.cache_key())? {
            Some(b) => Ok(Some(SenderKeyRecord::deserialize(&b)?)),
            None => Ok(None),
        }
    }
}
