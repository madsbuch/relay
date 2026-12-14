//! Facebook's realtime gateway ("DGW"): the WebSocket Messenger in a browser keeps open
//! to `gateway.facebook.com`. It carries little-endian frames that multiplex numbered
//! streams; Lightspeed requests and the server's pushes ride in their data frames.

use std::sync::Arc;
use std::time::Duration;

use futures::{SinkExt as _, StreamExt as _};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tokio_tungstenite::{Connector, MaybeTlsStream, WebSocketStream};

use super::http::{FbError, USER_AGENT};

pub const URL: &str = "wss://gateway.facebook.com/ws/lightspeed";

const T_DRAIN: u8 = 3;
const T_DEAUTH: u8 = 4;
const T_PING: u8 = 9;
const T_PONG: u8 = 10;
const T_ACK: u8 = 12;
const T_DATA: u8 = 13;
const T_END: u8 = 14;
const T_ESTAB: u8 = 15;
const T_END_REASON: u8 = 16;
const T_EXT_DATA: u8 = 17;

const REQUIRES_ACK: u16 = 0x8000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Frame {
    Drain(u8),
    Deauth,
    Ping,
    Pong,
    Ack { stream: u16, ack: u16 },
    Data { stream: u16, ack: u16, needs_ack: bool, payload: Vec<u8> },
    End { stream: u16, reason: Option<u8> },
    Estab { stream: u16, params: Vec<u8> },
}

fn u16_at(b: &[u8], i: usize) -> Option<u16> {
    Some(u16::from_le_bytes([*b.get(i)?, *b.get(i + 1)?]))
}

fn u24_at(b: &[u8], i: usize) -> Option<usize> {
    Some(*b.get(i)? as usize | (*b.get(i + 1)? as usize) << 8 | (*b.get(i + 2)? as usize) << 16)
}

fn put_u24(out: &mut Vec<u8>, n: usize) {
    out.extend_from_slice(&[(n & 0xff) as u8, (n >> 8 & 0xff) as u8, (n >> 16 & 0xff) as u8]);
}

/// The frames of one WebSocket message. A frame Relay can't read ends the message: the
/// rest is dropped, with a note.
pub fn parse(buf: &[u8]) -> (Vec<Frame>, Option<String>) {
    let mut frames = vec![];
    let mut i = 0;
    while i < buf.len() {
        let kind = buf[i];
        let parsed: Option<(Frame, usize)> = (|| match kind {
            T_DRAIN => {
                let len = u24_at(buf, i + 1)?;
                Some((Frame::Drain(*buf.get(i + 4)?), 4 + len.max(1)))
            }
            T_DEAUTH => Some((Frame::Deauth, 1)),
            T_PING => Some((Frame::Ping, 1)),
            T_PONG => Some((Frame::Pong, 1)),
            T_ACK => {
                let stream = u16_at(buf, i + 1)?;
                let len = u24_at(buf, i + 3)?;
                let ack = u16_at(buf, i + 6)?;
                Some((Frame::Ack { stream, ack: ack & 0x7fff }, 6 + len))
            }
            T_DATA | T_EXT_DATA => {
                let stream = u16_at(buf, i + 1)?;
                let len = u24_at(buf, i + 3)?;
                let raw = u16_at(buf, i + 6)?;
                let skip = if kind == T_EXT_DATA { 3 } else { 2 };
                if len < skip {
                    return None;
                }
                let payload = buf.get(i + 6 + skip..i + 6 + len)?.to_vec();
                Some((
                    Frame::Data { stream, ack: raw & 0x7fff, needs_ack: raw & REQUIRES_ACK != 0, payload },
                    6 + len,
                ))
            }
            T_END => Some((Frame::End { stream: u16_at(buf, i + 1)?, reason: None }, 3)),
            T_END_REASON => {
                let stream = u16_at(buf, i + 1)?;
                let len = u24_at(buf, i + 3)?;
                Some((Frame::End { stream, reason: buf.get(i + 6).copied() }, 6 + len))
            }
            T_ESTAB => {
                let stream = u16_at(buf, i + 1)?;
                let len = u24_at(buf, i + 3)?;
                Some((Frame::Estab { stream, params: buf.get(i + 6..i + 6 + len)?.to_vec() }, 6 + len))
            }
            _ => None,
        })();
        match parsed {
            Some((frame, used)) => {
                frames.push(frame);
                i += used;
            }
            None => return (frames, Some(format!("unreadable frame of type {kind}; {} bytes dropped", buf.len() - i))),
        }
    }
    (frames, None)
}

pub fn estab(out: &mut Vec<u8>, stream: u16, params: &[u8]) {
    out.push(T_ESTAB);
    out.extend_from_slice(&stream.to_le_bytes());
    put_u24(out, params.len());
    out.extend_from_slice(params);
}

pub fn data(out: &mut Vec<u8>, stream: u16, ack: u16, needs_ack: bool, payload: &[u8]) {
    out.push(T_DATA);
    out.extend_from_slice(&stream.to_le_bytes());
    put_u24(out, payload.len() + 2);
    let raw = (ack & 0x7fff) | if needs_ack { REQUIRES_ACK } else { 0 };
    out.extend_from_slice(&raw.to_le_bytes());
    out.extend_from_slice(payload);
}

pub fn ack(out: &mut Vec<u8>, stream: u16, ack: u16) {
    out.push(T_ACK);
    out.extend_from_slice(&stream.to_le_bytes());
    put_u24(out, 2);
    out.extend_from_slice(&(ack & 0x7fff).to_le_bytes());
}

pub fn pong_into(out: &mut Vec<u8>) {
    out.push(T_PONG);
}

pub fn end(out: &mut Vec<u8>, stream: u16) {
    out.push(T_END);
    out.extend_from_slice(&stream.to_le_bytes());
}

/// Whether a stream's establish answer says yes: `200` or `{"code":200,…}`.
pub fn estab_ok(params: &[u8]) -> bool {
    match serde_json::from_slice::<serde_json::Value>(params) {
        Ok(serde_json::Value::Number(n)) => n.as_i64() == Some(200),
        Ok(v) => v.get("code").and_then(|c| c.as_i64()) == Some(200),
        Err(_) => false,
    }
}

/// What a socket read brought.
pub enum Incoming {
    Frames(Vec<Frame>, Option<String>),
    /// The server closed the socket, with its code.
    Closed(u16, String),
}

pub struct Socket {
    ws: WebSocketStream<MaybeTlsStream<TcpStream>>,
}

/// TLS with the Mozilla roots and an explicit crypto provider (Relay links more than one).
pub fn tls() -> Result<Arc<rustls::ClientConfig>, FbError> {
    let mut roots = rustls::RootCertStore::empty();
    for der in webpki_root_certs::TLS_SERVER_ROOT_CERTS {
        let _ = roots.add(der.clone());
    }
    let config = rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()
        .map_err(|e| FbError::Other(format!("TLS: {e}")))?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(Arc::new(config))
}

fn query_escape(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// The gateway URL for this account and device (keys in alphabetical order).
pub fn url(app_id: &str, device_id: &str, user_id: &str) -> String {
    let logging = uuid::Uuid::new_v4().to_string();
    let device = if device_id.is_empty() { uuid::Uuid::new_v4().to_string() } else { device_id.to_string() };
    let params = [
        ("x-dgw-appid", app_id.to_string()),
        ("x-dgw-appversion", "0".into()),
        ("x-dgw-authtype", "1:0".into()),
        ("x-dgw-deviceid", device),
        ("x-dgw-loggingid", logging),
        ("x-dgw-tier", "prod".into()),
        ("x-dgw-uuid", user_id.to_string()),
        ("x-dgw-version", "5".into()),
    ];
    let query: Vec<String> = params.iter().map(|(k, v)| format!("{k}={}", query_escape(v))).collect();
    format!("{URL}?{}", query.join("&"))
}

impl Socket {
    pub async fn connect(url: &str, cookie: &str) -> Result<Socket, FbError> {
        let mut request = url.into_client_request().map_err(|e| FbError::Other(format!("socket address: {e}")))?;
        let headers = request.headers_mut();
        for (k, v) in [
            ("cookie", cookie),
            ("user-agent", USER_AGENT),
            ("origin", "https://www.facebook.com"),
            ("sec-fetch-dest", "empty"),
            ("sec-fetch-mode", "websocket"),
            ("sec-fetch-site", "same-site"),
            ("accept-language", "en-US,en;q=0.9"),
            ("cache-control", "no-cache"),
            ("pragma", "no-cache"),
        ] {
            if let Ok(v) = HeaderValue::from_str(v) {
                headers.insert(k, v);
            }
        }
        let connecting = tokio_tungstenite::connect_async_tls_with_config(request, None, true, Some(Connector::Rustls(tls()?)));
        let (ws, _response) = match tokio::time::timeout(Duration::from_secs(30), connecting).await {
            Err(_) => return Err(FbError::Other("the realtime socket did not answer".into())),
            Ok(Err(tokio_tungstenite::tungstenite::Error::Http(resp))) => {
                let status = resp.status().as_u16();
                return Err(match status {
                    401 | 403 => FbError::Other(format!("the realtime socket refused the session (HTTP {status})")),
                    429 => FbError::RateLimited,
                    _ => FbError::Other(format!("the realtime socket answered HTTP {status}")),
                });
            }
            Ok(Err(e)) => return Err(FbError::Other(format!("realtime socket: {e}"))),
            Ok(Ok(pair)) => pair,
        };
        Ok(Socket { ws })
    }

    pub async fn send(&mut self, bytes: Vec<u8>) -> Result<(), FbError> {
        match tokio::time::timeout(Duration::from_secs(20), self.ws.send(WsMessage::Binary(bytes.into()))).await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(e)) => Err(FbError::Other(format!("socket write: {e}"))),
            Err(_) => Err(FbError::Other("socket write timed out".into())),
        }
    }

    /// The next binary message's frames (text and WebSocket pings are handled here).
    pub async fn next(&mut self) -> Result<Incoming, FbError> {
        loop {
            let Some(msg) = self.ws.next().await else {
                return Ok(Incoming::Closed(0, "socket ended".into()));
            };
            match msg.map_err(|e| FbError::Other(format!("socket read: {e}")))? {
                WsMessage::Binary(b) => {
                    let (frames, note) = parse(&b);
                    return Ok(Incoming::Frames(frames, note));
                }
                WsMessage::Close(frame) => {
                    let (code, reason) = frame
                        .map(|f| (u16::from(f.code), f.reason.to_string()))
                        .unwrap_or((u16::from(CloseCode::Status), String::new()));
                    return Ok(Incoming::Closed(code, reason));
                }
                _ => {}
            }
        }
    }

    pub async fn ping(&mut self) -> Result<(), FbError> {
        self.send(vec![T_PING]).await
    }

    pub async fn close(mut self) {
        let _ = tokio::time::timeout(Duration::from_secs(2), self.ws.close(None)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_the_documented_bytes() {
        let mut out = vec![];
        estab(&mut out, 0, b"");
        assert_eq!(out, [0x0f, 0, 0, 0, 0, 0]);
        out.clear();
        estab(&mut out, 1, b"{}");
        assert_eq!(out, [0x0f, 1, 0, 2, 0, 0, b'{', b'}']);
        out.clear();
        data(&mut out, 2, 5, true, b"0123456789");
        assert_eq!(&out[..8], &[0x0d, 2, 0, 0x0c, 0, 0, 5, 0x80]);
        out.clear();
        ack(&mut out, 1, 0);
        assert_eq!(out, [0x0c, 1, 0, 2, 0, 0, 0, 0]);
        out.clear();
        end(&mut out, 1);
        assert_eq!(out, [0x0e, 1, 0]);
    }

    #[test]
    fn parses_several_frames_in_one_message() {
        let mut buf = vec![];
        estab(&mut buf, 3, br#"{"code":200}"#);
        data(&mut buf, 3, 7, true, b"hello");
        buf.extend_from_slice(&[0x10, 3, 0, 1, 0, 0, 8]);
        buf.extend_from_slice(&[0x03, 1, 0, 0, 5]);
        buf.push(0x09);
        let (frames, note) = parse(&buf);
        assert!(note.is_none());
        assert_eq!(
            frames,
            vec![
                Frame::Estab { stream: 3, params: br#"{"code":200}"#.to_vec() },
                Frame::Data { stream: 3, ack: 7, needs_ack: true, payload: b"hello".to_vec() },
                Frame::End { stream: 3, reason: Some(8) },
                Frame::Drain(5),
                Frame::Ping,
            ]
        );
        assert!(estab_ok(br#"{"code":200}"#));
        assert!(estab_ok(b"200"));
        assert!(!estab_ok(br#"{"code":401}"#));
    }

    #[test]
    fn unknown_frames_drop_the_rest() {
        let (frames, note) = parse(&[0x09, 0x02, 0x09]);
        assert_eq!(frames, vec![Frame::Ping]);
        assert!(note.is_some());
    }

    #[test]
    fn url_sorts_and_escapes() {
        let u = url("123", "dev", "42");
        assert!(u.starts_with("wss://gateway.facebook.com/ws/lightspeed?x-dgw-appid=123&x-dgw-appversion=0&x-dgw-authtype=1%3A0&x-dgw-deviceid=dev&x-dgw-loggingid="));
        assert!(u.ends_with("&x-dgw-tier=prod&x-dgw-uuid=42&x-dgw-version=5"));
    }
}
