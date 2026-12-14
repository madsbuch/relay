//! One connection of Relay's Messenger device: the WhatsApp-protocol socket Messenger
//! uses for encrypted chats. Relay registers its own device with Meta, logs in with the
//! web session's crypto token, uploads its prekeys and then receives: every encrypted
//! message to the account is decrypted, logged and acknowledged.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::{SinkExt as _, StreamExt as _};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tokio_tungstenite::{Connector, MaybeTlsStream, WebSocketStream};
use wacore_libsignal::protocol::{
    group_decrypt, message_decrypt, process_sender_key_distribution_message, CiphertextMessage, KeyPair,
    PreKeyRecord, PreKeySignalMessage, ProtocolAddress, SenderKeyDistributionMessage, SenderKeyName,
    SignalMessage, SignalProtocolError, UsePQRatchet,
};
use wacore_noise::framing::{encode_frame, FrameDecoder};
use wacore_noise::{NoiseCipher, XxHandshakeState};

use super::proto::{self, Said};
use super::store::{Device, Keys};
use super::wabin::{self, Jid, Node};
use super::{Config, E2eeCmd};
use crate::messenger::dgw;
use crate::messenger::http::USER_AGENT;
use crate::messenger::Shared;
use crate::messenger_index::{self as index, NewMessage, ThreadInfo};

const URL: &str = "wss://web-chat-e2ee.facebook.com/ws/chat";
const REGISTER_URL: &str = "https://reg-e2ee.facebook.com/v2/fb_register_v2";
const PING_EVERY: Duration = Duration::from_secs(20);
const SILENCE: Duration = Duration::from_secs(75);
/// One-time prekeys: the first upload, later top-ups, and the level that triggers one.
const FIRST_PREKEYS: u32 = 812;
const MORE_PREKEYS: u32 = 50;
const MIN_PREKEYS: u64 = 20;

/// Why a connection ended.
#[derive(Debug)]
pub enum Outcome {
    /// Lost or closed: connect again after a pause.
    Lost(String),
    /// The crypto auth token expired or was refused: get a fresh one from the page.
    TokenExpired(String),
    /// Meta doesn't know (or removed) this device: register a new one.
    Reregister(String),
    /// Told to stop (log out, other account): the device was let go.
    Stopped,
}

// ---- registration ----

pub enum RegisterError {
    /// The crypto token was refused (401): reload the page for a fresh one.
    Unauthorized,
    Other(String),
}

fn b64(b: &[u8]) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.encode(b)
}

/// Registers Relay's device with Meta; returns the device number it was given.
pub async fn register(cfg: &Config, device: &Device) -> Result<u16, RegisterError> {
    let client = crate::messenger::http::new_client().map_err(|e| RegisterError::Other(e.to_string()))?;
    let id = device.registration_id.to_be_bytes();
    let form = [
        ("app_id", cfg.app_id.clone()),
        ("device_id", device.fb_uuid.clone()),
        ("e_ident", b64(device.identity.public_key.public_key_bytes())),
        ("e_keytype", b64(&[5])),
        ("e_regid", b64(&id)),
        ("e_skey_id", b64(&super::store::SIGNED_PREKEY_ID.to_be_bytes()[1..])),
        ("e_skey_sig", b64(&device.signed_prekey_sig)),
        ("e_skey_val", b64(device.signed_prekey.public_key.public_key_bytes())),
        ("fb_cat", cfg.cat.clone()),
        ("fbid", cfg.fbid.clone()),
    ];
    let response = client
        .post(REGISTER_URL)
        .header("accept-language", "en-US,en;q=0.9")
        .header("user-agent", USER_AGENT)
        .header("sec-fetch-dest", "empty")
        .header("sec-fetch-mode", "cors")
        .header("sec-fetch-site", "cross-site")
        .header("origin", "https://www.facebook.com")
        .header("referer", "https://www.facebook.com/messages/")
        .form(&form)
        .send()
        .await
        .map_err(|e| RegisterError::Other(format!("device registration: {e}")))?;
    let status = response.status().as_u16();
    let body = response.text().await.unwrap_or_default();
    if status == 401 {
        return Err(RegisterError::Unauthorized);
    }
    if !(200..300).contains(&status) {
        return Err(RegisterError::Other(format!("device registration answered HTTP {status}")));
    }
    let v: serde_json::Value = serde_json::from_str(&body)
        .map_err(|_| RegisterError::Other(format!("device registration answer isn't JSON: {}", body.chars().take(120).collect::<String>())))?;
    let inner = v.get("status").and_then(|s| s.as_i64()).unwrap_or(200);
    if inner != 200 {
        return Err(RegisterError::Other(format!("device registration refused (status {inner})")));
    }
    v.get("wa_device_id")
        .and_then(|d| d.as_u64())
        .filter(|d| *d > 0 && *d <= u16::MAX as u64)
        .map(|d| d as u16)
        .ok_or_else(|| RegisterError::Other("device registration gave no device number".into()))
}

// ---- the connection ----

struct Conn {
    ws: WebSocketStream<MaybeTlsStream<TcpStream>>,
    frames: FrameDecoder,
    write: NoiseCipher,
    read: NoiseCipher,
    write_n: u32,
    read_n: u32,
}

impl Conn {
    async fn send(&mut self, node: &Node) -> Result<(), String> {
        let plain = wabin::marshal(node);
        let sealed = self.write.encrypt_with_counter(self.write_n, &plain).map_err(|e| format!("encrypt: {e}"))?;
        self.write_n = self.write_n.wrapping_add(1);
        let framed = encode_frame(&sealed, None).map_err(|e| format!("frame: {e}"))?;
        match tokio::time::timeout(Duration::from_secs(20), self.ws.send(WsMessage::Binary(framed.into()))).await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(e)) => Err(format!("socket write: {e}")),
            Err(_) => Err("socket write timed out".into()),
        }
    }

    /// The next node from the server.
    async fn next(&mut self) -> Result<Node, String> {
        loop {
            if let Some(mut frame) = self.frames.decode_frame() {
                self.read
                    .decrypt_in_place_with_counter(self.read_n, &mut frame)
                    .map_err(|e| format!("decrypt frame: {e}"))?;
                self.read_n = self.read_n.wrapping_add(1);
                return wabin::unmarshal(&frame);
            }
            match self.ws.next().await {
                None => return Err("socket ended".into()),
                Some(Err(e)) => return Err(format!("socket read: {e}")),
                Some(Ok(WsMessage::Binary(b))) => self.frames.feed(&b),
                Some(Ok(WsMessage::Close(f))) => {
                    return Err(format!("socket closed: {}", f.map(|f| format!("{} {}", u16::from(f.code), f.reason)).unwrap_or_default()))
                }
                Some(Ok(_)) => {}
            }
        }
    }
}

async fn open(cfg: &Config, device: &Device) -> Result<Conn, String> {
    let mut request = URL.into_client_request().map_err(|e| e.to_string())?;
    for (k, v) in [
        ("origin", "https://www.facebook.com"),
        ("user-agent", USER_AGENT),
        ("cache-control", "no-cache"),
        ("pragma", "no-cache"),
    ] {
        if let Ok(v) = HeaderValue::from_str(v) {
            request.headers_mut().insert(k, v);
        }
    }
    let tls = dgw::tls().map_err(|e| e.to_string())?;
    let connecting = tokio_tungstenite::connect_async_tls_with_config(request, None, true, Some(Connector::Rustls(tls)));
    let (mut ws, _) = tokio::time::timeout(Duration::from_secs(30), connecting)
        .await
        .map_err(|_| "the encrypted-chat server did not answer".to_string())?
        .map_err(|e| format!("encrypted-chat socket: {e}"))?;

    let payload = proto::client_payload(&proto::Login {
        fbid: cfg.fbid.parse().unwrap_or(0),
        device: device.wa_device_id as u32,
        cat: &cfg.cat,
        user_agent: USER_AGENT,
        revision: cfg.revision,
    });
    let header = wacore_binary::consts::WA_CONN_HEADER;
    let mut hs = XxHandshakeState::new(device.noise.clone(), payload, &header).map_err(|e| format!("handshake: {e}"))?;
    let hello = hs.build_client_hello().map_err(|e| format!("handshake: {e}"))?;
    let framed = encode_frame(&hello, Some(&header)).map_err(|e| format!("frame: {e}"))?;
    ws.send(WsMessage::Binary(framed.into())).await.map_err(|e| format!("socket write: {e}"))?;

    let mut frames = FrameDecoder::new();
    let server_hello = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            if let Some(f) = frames.decode_frame() {
                return Ok(f);
            }
            match ws.next().await {
                Some(Ok(WsMessage::Binary(b))) => frames.feed(&b),
                Some(Ok(WsMessage::Close(f))) => return Err(format!("closed during the handshake: {f:?}")),
                Some(Ok(_)) => {}
                Some(Err(e)) => return Err(format!("socket read: {e}")),
                None => return Err("socket ended during the handshake".to_string()),
            }
        }
    })
    .await
    .map_err(|_| "the handshake timed out".to_string())??;
    let finish = hs.read_server_hello_and_build_client_finish(&server_hello).map_err(|e| format!("handshake: {e}"))?;
    let framed = encode_frame(&finish, None).map_err(|e| format!("frame: {e}"))?;
    ws.send(WsMessage::Binary(framed.into())).await.map_err(|e| format!("socket write: {e}"))?;
    let outcome = hs.finish().map_err(|e| format!("handshake: {e}"))?;
    Ok(Conn { ws, frames, write: outcome.write_cipher, read: outcome.read_cipher, write_n: 0, read_n: 0 })
}

fn iq(id: &str, xmlns: &str, kind: &str) -> Node {
    Node::new("iq").attr("id", id).attr("xmlns", xmlns).attr("type", kind).jid("to", Jid::server_jid())
}

/// Connects, logs in and receives until the connection ends.
pub async fn run(
    shared: &Arc<Shared>,
    cfg: &Config,
    device: &mut Device,
    cmds: &mut mpsc::UnboundedReceiver<E2eeCmd>,
) -> Outcome {
    shared.log(format!("encrypted: connecting device {}", device.wa_device_id));
    let mut conn = match open(cfg, device).await {
        Ok(c) => c,
        Err(e) => return Outcome::Lost(e),
    };
    // The answer to the login: <success> or <failure reason="…">.
    let first = match tokio::time::timeout(Duration::from_secs(30), conn.next()).await {
        Ok(Ok(n)) => n,
        Ok(Err(e)) => return Outcome::Lost(e),
        Err(_) => return Outcome::Lost("no answer to the login".into()),
    };
    if first.tag == "failure" {
        let reason = first.text("reason");
        shared.log(format!("encrypted: login refused: {}", first.describe()));
        return match reason.as_str() {
            "413" | "414" | "400" => Outcome::TokenExpired(format!("login refused ({reason})")),
            "401" | "403" | "406" | "415" | "418" => Outcome::Reregister(format!("login refused ({reason})")),
            _ => Outcome::Lost(format!("login refused ({reason})")),
        };
    }
    if first.tag != "success" {
        return Outcome::Lost(format!("unexpected answer to the login: {}", first.describe()));
    }
    shared.log("encrypted: logged in");
    shared.set(|s| s.encrypted = "connected".into());

    let keys = match Keys::new(shared.clone() as Arc<dyn super::store::KeyDb>, device) {
        Ok(k) => k,
        Err(e) => return Outcome::Lost(format!("keys: {e}")),
    };
    let mut session = Live { shared: shared.clone(), keys, own: cfg.fbid.clone(), retried: HashSet::new(), next_id: 1 };
    if let Err(e) = conn.send(&iq("count", "encrypt", "get").children(vec![Node::new("count")])).await {
        return Outcome::Lost(e);
    }
    let mut ticker = tokio::time::interval(PING_EVERY);
    ticker.tick().await;
    let mut last_heard = Instant::now();
    let mut leaving = false;
    loop {
        tokio::select! {
            cmd = cmds.recv() => {
                match cmd {
                    Some(E2eeCmd::Logout) => {
                        // Tell Meta this device is gone, so messages stop being encrypted for it.
                        let remove = iq("remove", "fbid:devices", "set").children(vec![
                            Node::new("remove")
                                .attr("id", device.wa_device_id.to_string())
                                .children(vec![Node::new("identity").bytes(device.identity.public_key.public_key_bytes().to_vec())]),
                        ]);
                        if conn.send(&remove).await.is_err() {
                            return Outcome::Stopped;
                        }
                        leaving = true;
                        ticker.reset_after(Duration::from_secs(5));
                    }
                    Some(E2eeCmd::Forget) | None => return Outcome::Stopped,
                }
            }
            node = conn.next() => {
                let node = match node {
                    Ok(n) => n,
                    Err(e) => return Outcome::Lost(e),
                };
                last_heard = Instant::now();
                if leaving && node.tag == "iq" && node.text("id") == "remove" {
                    shared.log(format!("encrypted: device removed ({})", node.text("type")));
                    return Outcome::Stopped;
                }
                match session.handle(&node, device).await {
                    Ok(replies) => {
                        for r in replies {
                            if let Err(e) = conn.send(&r).await {
                                return Outcome::Lost(e);
                            }
                        }
                    }
                    Err(outcome) => return outcome,
                }
            }
            _ = ticker.tick() => {
                if leaving {
                    return Outcome::Stopped;
                }
                if last_heard.elapsed() > SILENCE {
                    return Outcome::Lost("the encrypted-chat socket went silent".into());
                }
                let id = session.id("ping");
                if let Err(e) = conn.send(&iq(&id, "w:p", "get").children(vec![Node::new("ping")])).await {
                    return Outcome::Lost(e);
                }
            }
        }
    }
}

/// What the receive side keeps.
struct Live {
    shared: Arc<Shared>,
    keys: Keys,
    own: String,
    /// Messages Relay asked to have sent again.
    retried: HashSet<String>,
    next_id: u64,
}

/// Makes and stores `n` one-time prekeys: (id, public key).
fn make_prekeys(keys: &Keys, device: &mut Device, n: u32) -> Result<Vec<(u32, [u8; 32])>, SignalProtocolError> {
    let mut rng = rand10::rng();
    let mut out = vec![];
    for _ in 0..n {
        let id = device.next_prekey_id & 0xff_ffff;
        device.next_prekey_id = if id >= 0xff_fffe { 1 } else { id + 1 };
        let kp = KeyPair::generate(&mut rng);
        keys.put("prekey", &id.to_string(), PreKeyRecord::new(id.into(), &kp).serialize()?)?;
        out.push((id, *kp.public_key.public_key_bytes()));
    }
    Ok(out)
}

/// Decrypts one `<enc>` payload of this type from this sender.
async fn decrypt(keys: &Keys, kind: &str, data: &[u8], chat: &Jid, sender: &Jid) -> Result<Vec<u8>, SignalProtocolError> {
    let address = signal_address(sender);
    // A sendable generator (the thread-local one can't cross an await).
    let mut rng = <rand10::rngs::StdRng as rand10::SeedableRng>::from_rng(&mut rand10::rng());
    match kind {
        "skmsg" => {
            let name = SenderKeyName::new(chat.to_string(), address.as_str().to_string());
            let mut store = keys.clone();
            group_decrypt(data, &mut store, &name).await
        }
        kind => {
            let message = if kind == "pkmsg" {
                CiphertextMessage::PreKeySignalMessage(PreKeySignalMessage::try_from(data)?)
            } else {
                CiphertextMessage::SignalMessage(SignalMessage::try_from(data)?)
            };
            let (mut s, mut i, mut p, k) = (keys.clone(), keys.clone(), keys.clone(), keys.clone());
            let result = message_decrypt(&message, &address, &mut s, &mut i, &mut p, &k, &mut rng, UsePQRatchet::No).await?;
            Ok(result.plaintext)
        }
    }
}

/// Takes a group member's sender key (sent alongside their first message to the group).
async fn take_group_key(keys: &Keys, chat: &Jid, sender: &Jid, skdm: &[u8]) -> Result<(), SignalProtocolError> {
    let name = SenderKeyName::new(chat.to_string(), signal_address(sender).as_str().to_string());
    let message = SenderKeyDistributionMessage::try_from(skdm)?;
    let mut store = keys.clone();
    process_sender_key_distribution_message(&name, &message, &mut store).await
}

fn signal_address(j: &Jid) -> ProtocolAddress {
    ProtocolAddress::new(&format!("{}@{}", j.user, j.server), (j.device as u32).into())
}

/// A receipt or ack echoes the stanza's addressing.
fn echo(mut reply: Node, node: &Node, keys: &[&str]) -> Node {
    for k in keys {
        if let Some(v) = node.get(k) {
            reply.attrs.push((k.to_string(), v.clone()));
        }
    }
    reply
}

impl Live {
    fn id(&mut self, prefix: &str) -> String {
        self.next_id += 1;
        format!("{prefix}-{}", self.next_id)
    }

    async fn handle(&mut self, node: &Node, device: &mut Device) -> Result<Vec<Node>, Outcome> {
        match node.tag.as_str() {
            "message" => Ok(self.message(node).await),
            "receipt" => Ok(vec![echo(
                Node::new("ack").attr("id", node.text("id")).attr("class", "receipt"),
                node,
                &["from", "participant", "type"],
            )
            .renamed_from_to()]),
            "notification" => Ok(vec![echo(
                Node::new("ack").attr("id", node.text("id")).attr("class", "notification"),
                node,
                &["from", "participant", "type"],
            )
            .renamed_from_to()]),
            "iq" => Ok(self.iq(node, device).await),
            "ib" => {
                for k in node.kids() {
                    if k.tag == "offline" {
                        self.shared.log(format!("encrypted: {} waiting messages delivered", k.text("count")));
                    }
                }
                Ok(vec![])
            }
            "stream:error" => {
                let code = node.text("code");
                let conflict = node.child("conflict").map(|c| c.text("type")).unwrap_or_default();
                self.shared.log(format!("encrypted: stream error {}", node.describe()));
                Err(match (code.as_str(), conflict.as_str()) {
                    ("413" | "414", _) => Outcome::TokenExpired(format!("stream error {code}")),
                    (_, "device_removed") | ("401", _) => Outcome::Reregister("this device was removed".into()),
                    _ => Outcome::Lost(format!("stream error {code} {conflict}")),
                })
            }
            "success" | "failure" => Ok(vec![]),
            _ => {
                self.shared.log(format!("encrypted: unhandled {}", node.describe()));
                Ok(vec![])
            }
        }
    }

    async fn iq(&mut self, node: &Node, device: &mut Device) -> Vec<Node> {
        let id = node.text("id");
        let kind = node.text("type");
        if kind == "get" && node.text("xmlns") == "urn:xmpp:ping" {
            return vec![Node::new("iq").attr("id", id).attr("type", "result").jid("to", Jid::server_jid())];
        }
        if id == "count" && kind == "result" {
            let count: u64 = node.child("count").map(|c| c.text("value")).and_then(|v| v.parse().ok()).unwrap_or(0);
            self.shared.log(format!("encrypted: {count} prekeys on the server"));
            let mut out = vec![];
            if count < MIN_PREKEYS {
                let n = if count == 0 && device.next_prekey_id == 1 { FIRST_PREKEYS } else { MORE_PREKEYS };
                match self.prekeys(device, n) {
                    Ok(upload) => out.push(upload),
                    Err(e) => self.shared.log(format!("encrypted: making prekeys failed: {e}")),
                }
            }
            out.push(iq("active", "passive", "set").children(vec![Node::new("active")]));
            return out;
        }
        if id == "keys" {
            self.shared.log(format!("encrypted: prekey upload: {kind}"));
        } else if kind == "error" {
            self.shared.log(format!("encrypted: request {id} failed: {}", node.kids().first().map(|k| k.describe()).unwrap_or_default()));
        }
        vec![]
    }

    /// Makes `n` one-time prekeys, stores them and returns their upload.
    fn prekeys(&mut self, device: &mut Device, n: u32) -> Result<Node, SignalProtocolError> {
        let list = make_prekeys(&self.keys, device, n)?
            .into_iter()
            .map(|(id, public)| {
                Node::new("key").children(vec![
                    Node::new("id").bytes(id.to_be_bytes()[1..].to_vec()),
                    Node::new("value").bytes(public.to_vec()),
                ])
            })
            .collect();
        device.save(&self.shared);
        Ok(iq("keys", "encrypt", "set").children(vec![
            Node::new("registration").bytes(device.registration_id.to_be_bytes().to_vec()),
            Node::new("type").bytes(vec![5]),
            Node::new("identity").bytes(device.identity.public_key.public_key_bytes().to_vec()),
            Node::new("list").children(list),
            Node::new("skey").children(vec![
                Node::new("id").bytes(super::store::SIGNED_PREKEY_ID.to_be_bytes()[1..].to_vec()),
                Node::new("value").bytes(device.signed_prekey.public_key.public_key_bytes().to_vec()),
                Node::new("signature").bytes(device.signed_prekey_sig.clone()),
            ]),
        ]))
    }

    async fn decrypt(&mut self, enc: &Node, chat: &Jid, sender: &Jid) -> Result<Vec<u8>, SignalProtocolError> {
        decrypt(&self.keys, &enc.text("type"), enc.data(), chat, sender).await
    }

    async fn message(&mut self, node: &Node) -> Vec<Node> {
        let id = node.text("id");
        let Some(from) = node.jid_attr("from") else { return vec![] };
        let group = from.server == "g.us";
        let sender = if group { node.jid_attr("participant").unwrap_or_else(|| from.clone()) } else { from.clone() };
        let outgoing = sender.user == self.own;
        let chat_key = if group {
            from.user.clone()
        } else if outgoing {
            node.jid_attr("recipient").map(|r| r.user).unwrap_or_else(|| from.user.clone())
        } else {
            from.user.clone()
        };
        let chat = if group { from.clone() } else { Jid::new(&chat_key, "msgr") };
        let at: i64 = node.text("t").parse::<i64>().unwrap_or(0) * 1000;

        let mut encs: Vec<&Node> = node.kids().iter().filter(|k| k.tag == "enc").collect();
        encs.sort_by_key(|e| e.text("type") == "skmsg");
        let mut failed = None;
        let mut said = vec![];
        for enc in encs {
            match self.decrypt(enc, &chat, &sender).await {
                Ok(plain) if enc.text("v") == "3" => match proto::decode_transport(&plain) {
                    Ok(d) => {
                        if let (Some(skdm), true) = (d.skdm, group) {
                            if let Err(e) = take_group_key(&self.keys, &chat, &sender, &skdm).await {
                                self.shared.log(format!("encrypted: group key from {sender}: {e}"));
                            }
                        }
                        if let Some(s) = d.said {
                            said.push(s);
                        }
                    }
                    Err(e) => self.shared.log(format!("encrypted: message {id}: {e}")),
                },
                Ok(_) => self.shared.log(format!("encrypted: message {id} uses enc v{}", enc.text("v"))),
                Err(SignalProtocolError::DuplicatedMessage(..)) => {}
                Err(e) => failed = Some((enc.text("count"), e)),
            }
        }
        if said.is_empty() {
            if let Some((count, e)) = failed {
                self.shared.log(format!("encrypted: could not decrypt message {id} from {sender}: {e}"));
                // Ask the sender's device to encrypt it again, once.
                if self.retried.insert(id.clone()) {
                    let count: u32 = count.parse::<u32>().unwrap_or(0) + 1;
                    let retry = Node::new("receipt").attr("id", id.clone()).attr("type", "retry");
                    let retry = echo(retry, node, &["from", "participant", "recipient"]).renamed_from_to();
                    let registration = self.keys_registration();
                    return vec![retry.children(vec![
                        Node::new("retry")
                            .attr("count", count.to_string())
                            .attr("id", id)
                            .attr("t", node.text("t"))
                            .attr("v", "1"),
                        Node::new("registration").bytes(registration.to_be_bytes().to_vec()),
                    ])];
                }
            }
        }
        for s in said {
            self.file(s, &chat_key, group, &id, &sender, outgoing, at);
        }
        let receipt = Node::new("receipt").attr("id", id);
        let receipt = if outgoing { receipt.attr("type", "sender") } else { receipt.attr("type", "inactive") };
        vec![echo(receipt, node, &["from", "participant", "recipient"]).renamed_from_to()]
    }

    fn keys_registration(&self) -> u32 {
        self.keys.registration_id()
    }

    /// Writes what a message said into Relay's log.
    #[allow(clippy::too_many_arguments)]
    fn file(&self, said: Said, chat: &str, group: bool, id: &str, sender: &Jid, outgoing: bool, at: i64) {
        let result = self.shared.db(|c| {
            match said {
                Said::Message(body) => {
                    index::upsert_thread(
                        c,
                        &ThreadInfo {
                            thread_key: chat.to_string(),
                            title: None,
                            is_group: Some(group),
                            other_user_id: (!group).then(|| chat.to_string()),
                            encrypted: Some(true),
                        },
                    )?;
                    index::insert_message(
                        c,
                        &NewMessage { thread_key: chat, msg_id: id, sender_id: &sender.user, outgoing, sent_at: at, body: &body },
                    )?;
                }
                Said::Edit(target, text) => {
                    index::edit_message(c, &target, &text)?;
                }
                Said::Revoke(target) => {
                    index::delete_message(c, &target)?;
                }
                Said::Nothing(_) => {}
            }
            Ok(())
        });
        match result {
            Ok(()) => {
                self.shared.refresh_counts();
            }
            Err(e) => self.shared.log(format!("encrypted: storing failed: {e}")),
        }
    }
}

impl Node {
    /// Replies go back where the stanza came from: its `from` becomes the reply's `to`.
    fn renamed_from_to(mut self) -> Node {
        for (k, _) in self.attrs.iter_mut() {
            if k == "from" {
                *k = "to".into();
            }
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use super::super::proto::Writer;
    use super::super::store::MemDb;
    use super::*;
    use wacore_libsignal::protocol::{
        create_sender_key_distribution_message, group_encrypt, message_encrypt, process_prekey_bundle, IdentityKey,
        PreKeyBundle,
    };

    fn wrap(field: u32, inner: &[u8]) -> Vec<u8> {
        let mut w = Writer::default();
        w.bytes(field, inner);
        w.0
    }

    fn sub(payload: &[u8], version: u64) -> Vec<u8> {
        let mut w = Writer::default();
        w.bytes(1, payload).uint(2, version);
        w.0
    }

    /// A Messenger text message as a device sends it (transport → application → consumer).
    fn text_message(text: &str) -> Vec<u8> {
        let consumer = wrap(1, &wrap(1, &wrap(1, &wrap(1, text.as_bytes()))));
        let app = wrap(1, &wrap(4, &wrap(2, &sub(&consumer, 1))));
        wrap(1, &wrap(1, &sub(&app, 2)))
    }

    #[tokio::test]
    async fn decrypts_what_a_contacts_device_encrypts() {
        // Relay's device, with one uploaded prekey.
        let mut relay = Device::new("100");
        relay.wa_device_id = 7;
        let relay_keys = Keys::new(Arc::new(MemDb::default()), &relay).unwrap();
        let (prekey_id, prekey) = make_prekeys(&relay_keys, &mut relay, 1).unwrap()[0];

        // A contact's phone builds a session from Relay's published keys.
        let phone = Device::new("200");
        let phone_keys = Keys::new(Arc::new(MemDb::default()), &phone).unwrap();
        let relay_address = signal_address(&Jid { user: "100".into(), agent: 0, device: 7, server: "msgr".into() });
        let bundle = PreKeyBundle::new(
            relay.registration_id,
            7u32.into(),
            Some((prekey_id.into(), wacore_libsignal::protocol::PublicKey::from_djb_public_key_bytes(&prekey).unwrap())),
            super::super::store::SIGNED_PREKEY_ID.into(),
            relay.signed_prekey.public_key,
            relay.signed_prekey_sig.clone(),
            IdentityKey::new(relay.identity.public_key),
        )
        .unwrap();
        let mut rng = <rand10::rngs::StdRng as rand10::SeedableRng>::from_rng(&mut rand10::rng());
        let (mut s, mut i) = (phone_keys.clone(), phone_keys.clone());
        process_prekey_bundle(&relay_address, &mut s, &mut i, &bundle, &mut rng, UsePQRatchet::No).await.unwrap();

        let sender = Jid { user: "200".into(), agent: 0, device: 3, server: "msgr".into() };
        let chat = Jid::new("200", "msgr");
        for text in ["first", "second"] {
            let sealed = message_encrypt(&text_message(text), &relay_address, &mut s, &mut i).await.unwrap();
            let kind = match sealed {
                CiphertextMessage::PreKeySignalMessage(_) => "pkmsg",
                _ => "msg",
            };
            let plain = decrypt(&relay_keys, kind, sealed.serialized(), &chat, &sender).await.unwrap();
            let said = proto::decode_transport(&plain).unwrap().said;
            assert_eq!(said, Some(Said::Message(text.into())));
        }

        // In a group, the phone hands out its sender key, then encrypts once for everyone.
        let group = Jid::new("555", "g.us");
        let sender_address = signal_address(&sender);
        let name = SenderKeyName::new(group.to_string(), sender_address.as_str().to_string());
        let mut phone_group = phone_keys.clone();
        let skdm = create_sender_key_distribution_message(&name, &mut phone_group, &mut rng).await.unwrap();
        take_group_key(&relay_keys, &group, &sender, &skdm.serialize()).await.unwrap();
        let sealed = group_encrypt(&mut phone_group, &name, &text_message("hi all"), &mut rng).await.unwrap();
        let plain = decrypt(&relay_keys, "skmsg", &sealed.serialize(), &group, &sender).await.unwrap();
        assert_eq!(proto::decode_transport(&plain).unwrap().said, Some(Said::Message("hi all".into())));
    }
}
