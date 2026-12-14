//! The protobuf Relay needs for encrypted Messenger, written by hand: the login payload it
//! sends, and the layers an encrypted message comes wrapped in (transport → application
//! → consumer message), read field by field. Field numbers follow Messenger's own
//! definitions.

// ---- writing ----

#[derive(Default)]
pub struct Writer(pub Vec<u8>);

impl Writer {
    fn varint(&mut self, mut v: u64) {
        while v >= 0x80 {
            self.0.push((v as u8) | 0x80);
            v >>= 7;
        }
        self.0.push(v as u8);
    }

    pub fn uint(&mut self, field: u32, v: u64) -> &mut Self {
        self.varint((field as u64) << 3);
        self.varint(v);
        self
    }

    pub fn bytes(&mut self, field: u32, b: &[u8]) -> &mut Self {
        self.varint(((field as u64) << 3) | 2);
        self.varint(b.len() as u64);
        self.0.extend_from_slice(b);
        self
    }

    pub fn string(&mut self, field: u32, s: &str) -> &mut Self {
        self.bytes(field, s.as_bytes())
    }
}

/// What the Messenger login payload carries.
pub struct Login<'a> {
    pub fbid: u64,
    pub device: u32,
    pub cat: &'a str,
    pub user_agent: &'a str,
    /// The web client's revision (`SiteData.client_revision`).
    pub revision: u32,
}

/// The `ClientPayload` Messenger's web client sends at the end of the handshake.
pub fn client_payload(l: &Login<'_>) -> Vec<u8> {
    let mut version = Writer::default();
    version.uint(1, 302).uint(2, 0).uint(3, l.revision as u64);
    let mut ua = Writer::default();
    ua.uint(1, 32) // platform BLUE_WEB
        .bytes(2, &version.0)
        .string(3, "000")
        .string(4, "000")
        .string(5, "")
        .string(6, "Linux")
        .string(7, "Chrome")
        .string(8, "")
        .uint(10, 0) // release
        .string(11, "en")
        .string(12, "en");
    let mut p = Writer::default();
    p.uint(1, l.fbid)
        .uint(3, 0) // passive: false
        .bytes(5, &ua.0)
        .uint(12, 1) // connect type WIFI_UNKNOWN
        .uint(13, 1) // connect reason USER_ACTIVATED
        .uint(18, l.device as u64)
        .uint(20, 1) // product MESSENGER
        .bytes(21, l.cat.as_bytes())
        .bytes(22, l.user_agent.as_bytes())
        .uint(33, 1); // pull
    p.0
}

// ---- reading ----

#[derive(Debug, Clone, PartialEq)]
pub enum Field<'a> {
    Varint(u64),
    Bytes(&'a [u8]),
    Fixed64(u64),
    Fixed32(u32),
}

/// The fields of a message, in order: (number, value). `None` when it isn't protobuf.
pub fn fields(mut b: &[u8]) -> Option<Vec<(u32, Field<'_>)>> {
    fn varint(b: &mut &[u8]) -> Option<u64> {
        let mut v = 0u64;
        for shift in (0..64).step_by(7) {
            let (&byte, rest) = b.split_first()?;
            *b = rest;
            v |= ((byte & 0x7f) as u64) << shift;
            if byte & 0x80 == 0 {
                return Some(v);
            }
        }
        None
    }
    let mut out = vec![];
    while !b.is_empty() {
        let key = varint(&mut b)?;
        let (field, wire) = ((key >> 3) as u32, key & 7);
        let value = match wire {
            0 => Field::Varint(varint(&mut b)?),
            1 => {
                let (v, rest) = b.split_at_checked(8)?;
                b = rest;
                Field::Fixed64(u64::from_le_bytes(v.try_into().ok()?))
            }
            2 => {
                let n = varint(&mut b)? as usize;
                let (v, rest) = b.split_at_checked(n)?;
                b = rest;
                Field::Bytes(v)
            }
            5 => {
                let (v, rest) = b.split_at_checked(4)?;
                b = rest;
                Field::Fixed32(u32::from_le_bytes(v.try_into().ok()?))
            }
            _ => return None,
        };
        out.push((field, value));
    }
    Some(out)
}

/// A field's bytes (a nested message, string or bytes).
pub fn get(b: &[u8], field: u32) -> Option<&[u8]> {
    fields(b)?.into_iter().find_map(|(f, v)| match v {
        Field::Bytes(x) if f == field => Some(x),
        _ => None,
    })
}

pub fn get_int(b: &[u8], field: u32) -> Option<u64> {
    fields(b)?.into_iter().find_map(|(f, v)| match v {
        Field::Varint(x) if f == field => Some(x),
        _ => None,
    })
}

pub fn get_str(b: &[u8], field: u32) -> Option<String> {
    get(b, field).map(|s| String::from_utf8_lossy(s).into_owned())
}

/// Follows a path of nested message fields.
pub fn path<'a>(mut b: &'a [u8], fields: &[u32]) -> Option<&'a [u8]> {
    for f in fields {
        b = get(b, *f)?;
    }
    Some(b)
}

/// A `SubProtocol {payload = 1, version = 2}`: its payload, if its version is right.
fn sub_protocol(b: &[u8], version: u64) -> Result<&[u8], String> {
    let v = get_int(b, 2).unwrap_or(0);
    if v != version {
        return Err(format!("unsupported sub-protocol version {v}"));
    }
    Ok(get(b, 1).unwrap_or(&[]))
}

/// A message key (`remoteJID = 1, fromMe = 2, ID = 3, participant = 4`): its id.
fn key_id(b: &[u8]) -> String {
    get_str(b, 3).unwrap_or_default()
}

/// `MessageText.text`.
fn text_of(b: Option<&[u8]>) -> String {
    b.and_then(|m| get_str(m, 1)).unwrap_or_default()
}

/// What an encrypted message says, for Relay's log.
#[derive(Debug, Clone, PartialEq)]
pub enum Said {
    /// A message (text, or a label for media) to log.
    Message(String),
    /// A new text for an earlier message (by id).
    Edit(String, String),
    /// An earlier message (by id) was unsent.
    Revoke(String),
    /// A reaction or something else that isn't a message of its own.
    Nothing(&'static str),
}

/// What a decrypted payload holds: the sender-key distribution for a group, if any, and
/// what the message says.
#[derive(Debug, Default)]
pub struct Decoded {
    pub skdm: Option<Vec<u8>>,
    pub said: Option<Said>,
}

/// Decodes a decrypted `<enc v="3">` payload (a `MessageTransport`).
pub fn decode_transport(plaintext: &[u8]) -> Result<Decoded, String> {
    fields(plaintext).ok_or("not a message transport")?;
    let mut out = Decoded {
        // protocol (2) → ancillary (2) → skdm (2) → axolotlSenderKeyDistributionMessage (2)
        skdm: path(plaintext, &[2, 2, 2, 2]).map(|b| b.to_vec()),
        said: None,
    };
    // payload (1) → applicationPayload (1): a SubProtocol, version 2 for Messenger
    let Some(app) = path(plaintext, &[1, 1]) else { return Ok(out) };
    let app = sub_protocol(app, 2)?;
    out.said = Some(decode_application(app)?);
    Ok(out)
}

/// A `MessageApplication`: payload (1) → subProtocol (4) → consumerMessage (2) or armadillo (7).
fn decode_application(app: &[u8]) -> Result<Said, String> {
    let Some(sub) = path(app, &[1, 4]) else {
        return Ok(Said::Nothing("application payload without a message"));
    };
    if let Some(consumer) = get(sub, 2) {
        return decode_consumer(sub_protocol(consumer, 1)?);
    }
    if let Some(armadillo) = get(sub, 7) {
        return decode_armadillo(sub_protocol(armadillo, 1)?);
    }
    Ok(Said::Nothing("unsupported sub-protocol"))
}

/// `ConsumerApplication`: payload (1) → content (1) or applicationData (2).
pub fn decode_consumer(b: &[u8]) -> Result<Said, String> {
    let Some(payload) = get(b, 1) else { return Ok(Said::Nothing("empty consumer message")) };
    if let Some(data) = get(payload, 2) {
        // applicationData → revoke (1) → key (1)
        if let Some(key) = path(data, &[1, 1]) {
            return Ok(Said::Revoke(key_id(key)));
        }
        return Ok(Said::Nothing("application data"));
    }
    let Some(content) = get(payload, 1) else { return Ok(Said::Nothing("consumer signal")) };
    let Some((field, Field::Bytes(m))) = fields(content).and_then(|f| f.into_iter().next()) else {
        return Ok(Said::Nothing("empty content"));
    };
    let caption = |label: &str, at: u32| {
        let c = text_of(get(m, at));
        if c.is_empty() { label.to_string() } else { format!("{label}: {c}") }
    };
    Ok(match field {
        1 => Said::Message(text_of(Some(m))),
        2 => Said::Message(caption("Photo", 2)),
        3 => Said::Message("Contact".into()),
        4 => {
            let name = path(m, &[1]).and_then(|l| get_str(l, 3)).unwrap_or_default();
            Said::Message(if name.is_empty() { "Location".into() } else { format!("Location: {name}") })
        }
        5 => {
            let text = text_of(get(m, 1));
            Said::Message(if text.is_empty() { get_str(m, 3).unwrap_or_else(|| "Link".into()) } else { text })
        }
        7 => {
            let name = get_str(m, 2).unwrap_or_default();
            Said::Message(if name.is_empty() { "File".into() } else { format!("File: {name}") })
        }
        8 => Said::Message("Voice message".into()),
        9 => Said::Message(caption("Video", 2)),
        10 => Said::Message("Contacts".into()),
        11 => Said::Message("Live location".into()),
        12 => Said::Message("Sticker".into()),
        13 => Said::Message("Group invite".into()),
        14 => Said::Message("View-once media".into()),
        16 => Said::Nothing("reaction"),
        17 => Said::Message(format!("Poll: {}", get_str(m, 2).unwrap_or_default())),
        18 => Said::Nothing("poll vote"),
        19 => {
            let id = get(m, 1).map(key_id).unwrap_or_default();
            Said::Edit(id, text_of(get(m, 2)))
        }
        _ => Said::Message("Message".into()),
    })
}

/// `Armadillo` (Messenger-specific content): payload (1) → content (1).
fn decode_armadillo(b: &[u8]) -> Result<Said, String> {
    let Some(content) = path(b, &[1, 1]) else { return Ok(Said::Nothing("armadillo without content")) };
    let Some((field, Field::Bytes(m))) = fields(content).and_then(|f| f.into_iter().next()) else {
        return Ok(Said::Nothing("empty armadillo content"));
    };
    Ok(match field {
        1 => Said::Message("Sticker".into()),
        3 => Said::Message("Took a screenshot".into()),
        4 | 7 => {
            // ExtendedContentMessage (XMA): messageText 20, titleText 9, headerTitle 15
            let xma = if field == 7 { get(m, 1).unwrap_or(m) } else { m };
            let text = get_str(xma, 20).unwrap_or_default();
            let title = get_str(xma, 9).or_else(|| get_str(xma, 15)).unwrap_or_default();
            Said::Message(match (text.is_empty(), title.is_empty()) {
                (false, _) => text,
                (true, false) => format!("Shared: {title}"),
                (true, true) => "Shared content".into(),
            })
        }
        5 | 14 => Said::Message("Disappearing photo or video".into()),
        8 => Said::Message("Photos".into()),
        10 => Said::Message("Payment".into()),
        11 => Said::Nothing("bumped a message"),
        13 => Said::Message(text_of(get(m, 4)).trim().to_string()).nonempty_or("Note reply"),
        _ => Said::Nothing("armadillo content"),
    })
}

impl Said {
    fn nonempty_or(self, label: &str) -> Said {
        match self {
            Said::Message(s) if s.is_empty() => Said::Message(label.into()),
            other => other,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

    /// transport → application (v2) → consumer (v1) around a consumer `Content` field.
    fn transport(content_field: u32, content: &[u8]) -> Vec<u8> {
        let consumer = wrap(1, &wrap(1, &wrap(content_field, content)));
        let app = wrap(1, &wrap(4, &wrap(2, &sub(&consumer, 1))));
        wrap(1, &wrap(1, &sub(&app, 2)))
    }

    #[test]
    fn reads_text_edits_and_unsends() {
        let text = wrap(1, b"hello there");
        let d = decode_transport(&transport(1, &text)).unwrap();
        assert_eq!(d.said, Some(Said::Message("hello there".into())));
        assert!(d.skdm.is_none());

        let mut key = Writer::default();
        key.string(1, "100@msgr").uint(2, 1).string(3, "7271");
        let mut edit = Writer::default();
        edit.bytes(1, &key.0).bytes(2, &wrap(1, b"fixed"));
        let d = decode_transport(&transport(19, &edit.0)).unwrap();
        assert_eq!(d.said, Some(Said::Edit("7271".into(), "fixed".into())));

        let consumer = wrap(1, &wrap(2, &wrap(1, &wrap(1, &key.0))));
        let app = wrap(1, &wrap(4, &wrap(2, &sub(&consumer, 1))));
        let d = decode_transport(&wrap(1, &wrap(1, &sub(&app, 2)))).unwrap();
        assert_eq!(d.said, Some(Said::Revoke("7271".into())));
    }

    #[test]
    fn photo_caption_and_group_key() {
        let mut img = Writer::default();
        img.bytes(1, &sub(b"media", 1)).bytes(2, &wrap(1, b"sunset"));
        let mut t = transport(2, &img.0);
        // protocol (2) → ancillary (2) → skdm (2) → axolotl… (2)
        t.extend(wrap(2, &wrap(2, &wrap(2, &wrap(2, b"SKDM")))));
        let d = decode_transport(&t).unwrap();
        assert_eq!(d.said, Some(Said::Message("Photo: sunset".into())));
        assert_eq!(d.skdm.as_deref(), Some(&b"SKDM"[..]));
    }

    #[test]
    fn rejects_other_versions_and_writes_varints() {
        let t = wrap(1, &wrap(1, &sub(b"", 3)));
        assert!(decode_transport(&t).is_err());
        let mut w = Writer::default();
        w.uint(33, 300);
        assert_eq!(w.0, vec![0x88, 0x02, 0xac, 0x02]);
        assert_eq!(get_int(&w.0, 33), Some(300));
    }
}
