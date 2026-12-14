//! The WhatsApp binary XML that encrypted Messenger speaks: Relay's own small encoder for
//! what it sends (so Messenger device ids survive in JIDs), and the library decoder for
//! what it receives, turned into a simple owned tree.

use wacore_binary::node::{NodeContentRef, NodeRef, ValueRef};
use wacore_binary::token::{self, TokenKind};

/// A JID: `user[.agent][:device]@server`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Jid {
    pub user: String,
    pub agent: u8,
    pub device: u16,
    pub server: String,
}

impl Jid {
    pub fn new(user: &str, server: &str) -> Self {
        Jid { user: user.into(), agent: 0, device: 0, server: server.into() }
    }

    pub fn server_jid() -> Self {
        Jid::new("", "s.whatsapp.net")
    }
}

impl std::fmt::Display for Jid {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.user.is_empty() {
            return write!(f, "{}", self.server);
        }
        write!(f, "{}", self.user)?;
        if self.agent != 0 {
            write!(f, ".{}", self.agent)?;
        }
        if self.device != 0 {
            write!(f, ":{}", self.device)?;
        }
        write!(f, "@{}", self.server)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Val {
    Str(String),
    Jid(Jid),
}

impl Val {
    pub fn text(&self) -> String {
        match self {
            Val::Str(s) => s.clone(),
            Val::Jid(j) => j.to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Content {
    None,
    Bytes(Vec<u8>),
    Nodes(Vec<Node>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Node {
    pub tag: String,
    pub attrs: Vec<(String, Val)>,
    pub content: Content,
}

impl Node {
    pub fn new(tag: &str) -> Self {
        Node { tag: tag.into(), attrs: vec![], content: Content::None }
    }

    pub fn attr(mut self, key: &str, value: impl Into<String>) -> Self {
        self.attrs.push((key.into(), Val::Str(value.into())));
        self
    }

    pub fn jid(mut self, key: &str, jid: Jid) -> Self {
        self.attrs.push((key.into(), Val::Jid(jid)));
        self
    }

    pub fn bytes(mut self, b: impl Into<Vec<u8>>) -> Self {
        self.content = Content::Bytes(b.into());
        self
    }

    pub fn children(mut self, nodes: Vec<Node>) -> Self {
        self.content = Content::Nodes(nodes);
        self
    }

    pub fn get(&self, key: &str) -> Option<&Val> {
        self.attrs.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    /// An attribute as text ("" when absent).
    pub fn text(&self, key: &str) -> String {
        self.get(key).map(|v| v.text()).unwrap_or_default()
    }

    pub fn jid_attr(&self, key: &str) -> Option<Jid> {
        match self.get(key)? {
            Val::Jid(j) => Some(j.clone()),
            Val::Str(s) => parse_jid(s),
        }
    }

    pub fn kids(&self) -> &[Node] {
        match &self.content {
            Content::Nodes(n) => n,
            _ => &[],
        }
    }

    pub fn child(&self, tag: &str) -> Option<&Node> {
        self.kids().iter().find(|n| n.tag == tag)
    }

    pub fn data(&self) -> &[u8] {
        match &self.content {
            Content::Bytes(b) => b,
            _ => &[],
        }
    }

    /// A short description for logs: the tag and its attributes, no content.
    pub fn describe(&self) -> String {
        let attrs: Vec<String> = self.attrs.iter().map(|(k, v)| format!("{k}={}", v.text())).collect();
        let kids: Vec<&str> = self.kids().iter().map(|k| k.tag.as_str()).collect();
        format!("<{} {}> [{}]", self.tag, attrs.join(" "), kids.join(","))
    }
}

pub fn parse_jid(s: &str) -> Option<Jid> {
    let (left, server) = s.split_once('@').unwrap_or(("", s));
    let (left, device) = match left.split_once(':') {
        Some((l, d)) => (l, d.parse().ok()?),
        None => (left, 0),
    };
    let (user, agent) = match left.split_once('.') {
        Some((u, a)) => (u, a.parse().ok()?),
        None => (left, 0),
    };
    Some(Jid { user: user.into(), agent, device, server: server.into() })
}

// ---- encoding ----

struct Enc(Vec<u8>);

impl Enc {
    fn list_start(&mut self, n: usize) {
        if n == 0 {
            self.0.push(token::LIST_EMPTY);
        } else if n < 256 {
            self.0.push(token::LIST_8);
            self.0.push(n as u8);
        } else {
            self.0.push(token::LIST_16);
            self.0.extend_from_slice(&(n as u16).to_be_bytes());
        }
    }

    fn raw(&mut self, b: &[u8]) {
        let n = b.len();
        if n < 256 {
            self.0.push(token::BINARY_8);
            self.0.push(n as u8);
        } else if n < 1 << 20 {
            self.0.push(token::BINARY_20);
            self.0.extend_from_slice(&[(n >> 16) as u8 & 0x0f, (n >> 8) as u8, n as u8]);
        } else {
            self.0.push(token::BINARY_32);
            self.0.extend_from_slice(&(n as u32).to_be_bytes());
        }
        self.0.extend_from_slice(b);
    }

    fn string(&mut self, s: &str) {
        match token::index_of_token(s) {
            Some(TokenKind::Single(t)) => self.0.push(t),
            Some(TokenKind::Double(dict, t)) => {
                self.0.push(token::DICTIONARY_0 + dict);
                self.0.push(t);
            }
            None => self.raw(s.as_bytes()),
        }
    }

    fn jid(&mut self, j: &Jid) {
        if j.server == "msgr" {
            self.0.push(token::FB_JID);
            self.string(&j.user);
            self.0.extend_from_slice(&j.device.to_be_bytes());
            self.string("msgr");
            return;
        }
        let domain = match j.server.as_str() {
            "s.whatsapp.net" => Some(0u8),
            "lid" => Some(1),
            _ => None,
        };
        if let (Some(domain), true) = (domain, j.device > 0 || j.agent > 0) {
            self.0.push(token::AD_JID);
            self.0.push(domain);
            self.0.push(j.device as u8);
            self.string(&j.user);
            return;
        }
        self.0.push(token::JID_PAIR);
        if j.user.is_empty() {
            self.0.push(token::LIST_EMPTY);
        } else {
            self.string(&j.user);
        }
        self.string(&j.server);
    }

    fn node(&mut self, n: &Node) {
        let has_content = !matches!(n.content, Content::None);
        self.list_start(1 + n.attrs.len() * 2 + has_content as usize);
        self.string(&n.tag);
        for (k, v) in &n.attrs {
            self.string(k);
            match v {
                Val::Str(s) => self.string(s),
                Val::Jid(j) => self.jid(j),
            }
        }
        match &n.content {
            Content::None => {}
            Content::Bytes(b) => self.raw(b),
            Content::Nodes(kids) => {
                self.list_start(kids.len());
                for k in kids {
                    self.node(k);
                }
            }
        }
    }
}

/// A node as sent: the format byte (0, uncompressed) and the encoded node.
pub fn marshal(node: &Node) -> Vec<u8> {
    let mut e = Enc(vec![0]);
    e.node(node);
    e.0
}

// ---- decoding ----

fn from_ref(n: &NodeRef<'_>) -> Node {
    let attrs = n
        .attrs
        .iter()
        .map(|(k, v)| {
            let val = match v {
                ValueRef::String(s) => Val::Str(s.to_string()),
                ValueRef::Jid(j) => Val::Jid(Jid {
                    user: j.user.to_string(),
                    agent: j.agent,
                    device: j.device,
                    server: j.server.as_str().to_string(),
                }),
            };
            (k.to_string(), val)
        })
        .collect();
    let content = match &n.content {
        None => Content::None,
        Some(NodeContentRef::Bytes(b)) => Content::Bytes(b.to_vec()),
        Some(NodeContentRef::String(s)) => Content::Bytes(s.as_bytes().to_vec()),
        Some(NodeContentRef::Nodes(kids)) => Content::Nodes(kids.iter().map(from_ref).collect()),
    };
    Node { tag: n.tag.to_string(), attrs, content }
}

/// Decodes a received (decrypted) frame: format byte, maybe zlib, then the node.
pub fn unmarshal(frame: &[u8]) -> Result<Node, String> {
    let data = wacore_binary::util::unpack(frame).map_err(|e| format!("frame: {e}"))?;
    let node = wacore_binary::marshal::unmarshal_ref(&data).map_err(|e| format!("node: {e}"))?;
    Ok(from_ref(&node))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_through_the_library_decoder() {
        let node = Node::new("receipt")
            .attr("id", "7271234567890123456")
            .jid("to", Jid { user: "100012345678901".into(), agent: 0, device: 12, server: "msgr".into() })
            .jid("participant", Jid::new("1234", "g.us"))
            .attr("type", "inactive")
            .children(vec![Node::new("registration").bytes(vec![0, 0, 1, 2]), Node::new("empty")]);
        let bytes = marshal(&node);
        let back = unmarshal(&bytes).unwrap();
        assert_eq!(back.tag, "receipt");
        assert_eq!(back.text("id"), "7271234567890123456");
        assert_eq!(back.jid_attr("to").unwrap().device, 12);
        assert_eq!(back.text("to"), "100012345678901:12@msgr");
        assert_eq!(back.text("participant"), "1234@g.us");
        assert_eq!(back.child("registration").unwrap().data(), &[0, 0, 1, 2]);
        assert!(back.child("empty").is_some());
    }

    #[test]
    fn parses_jids() {
        let j = parse_jid("100012345678901:12@msgr").unwrap();
        assert_eq!((j.user.as_str(), j.device, j.server.as_str()), ("100012345678901", 12, "msgr"));
        assert_eq!(parse_jid("s.whatsapp.net").unwrap(), Jid::server_jid());
    }
}
