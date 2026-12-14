//! Reading the configuration out of Facebook's messages page (www.facebook.com/messages,
//! the desktop "comet" page): the tokens every request needs, who is logged in, the
//! Lightspeed version, and the first batch of inbox data the page carries.
//!
//! The page embeds its configuration as JSON in `<script>` tags: `ScheduledServerJS`
//! "handle" lists whose items hold `__bbox.define` entries `[module, deps, config, id]`
//! and `__bbox.require` entries (the Lightspeed preloaders and prefetched results).

use std::collections::HashMap;

use serde_json::Value;

/// One `<script>` or `<link>` tag: its attributes, and a script's body.
#[derive(Debug, Default, Clone)]
pub struct Tag {
    pub attrs: HashMap<String, String>,
    pub body: String,
}

/// Lightspeed data the page carries: a payload (JSON text `{"name","step"}`) and the
/// dependency names it refers to.
#[derive(Debug, Clone)]
pub struct LsPayload {
    pub payload: String,
    pub deps: HashMap<String, String>,
}

/// What the page says. Modules are kept as raw JSON (merged when a module appears more
/// than once) and read through the accessors.
#[derive(Debug, Default)]
pub struct PageData {
    pub modules: HashMap<String, Value>,
    /// From the `__eqmc` script.
    pub jazoest: String,
    pub comet_req: String,
    pub eqmc_dtsg: String,
    /// Lightspeed schema version, from the page's own preloader (or a script file).
    pub version_id: i64,
    /// The doc id the page itself uses for the Lightspeed query, when found.
    pub ls_doc_id: Option<String>,
    pub ls_payloads: Vec<LsPayload>,
    /// Config ids of defined modules (`__dyn`) and bootloader resources (`__csr`).
    pub dyn_bits: Vec<u32>,
    pub csr_bits: Vec<u32>,
    /// Script URLs to search for the Lightspeed version when the page didn't carry it.
    pub script_urls: Vec<String>,
}

fn str_of(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

fn i64_of(v: &Value) -> Option<i64> {
    match v {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

impl PageData {
    fn module_field(&self, module: &str, field: &str) -> Option<&Value> {
        self.modules.get(module)?.get(field)
    }

    /// A module's field as text ("" when absent).
    pub fn text(&self, module: &str, field: &str) -> String {
        self.module_field(module, field).and_then(str_of).unwrap_or_default()
    }

    pub fn int(&self, module: &str, field: &str) -> i64 {
        self.module_field(module, field).and_then(i64_of).unwrap_or(0)
    }

    pub fn account_id(&self) -> String {
        self.text("CurrentUserInitialData", "ACCOUNT_ID")
    }

    pub fn user_id(&self) -> String {
        self.text("CurrentUserInitialData", "USER_ID")
    }

    pub fn name(&self) -> String {
        self.text("CurrentUserInitialData", "NAME")
    }

    /// Logged in: the page names a real account.
    pub fn authenticated(&self) -> bool {
        let (account, user) = (self.account_id(), self.user_id());
        !account.is_empty() && account != "0" && !user.is_empty() && user != "0"
    }

    pub fn fb_dtsg(&self) -> String {
        let mut token = self.text("DTSGInitData", "token");
        if token.is_empty() {
            token = self.text("DTSGInitialData", "token");
        }
        if token.is_empty() {
            token = self.eqmc_dtsg.clone();
        }
        token
    }

    pub fn lsd(&self) -> String {
        self.text("LSD", "token")
    }

    /// The crypto auth token for encrypted chats, and when it expires (unix seconds).
    pub fn crypto_auth_token(&self) -> (String, i64) {
        let cat = self.module_field("MessengerWebInitData", "cryptoAuthToken");
        let token = cat.and_then(|c| c.get("encrypted_serialized_cat")).and_then(str_of).unwrap_or_default();
        let expires = cat.and_then(|c| c.get("expiration_time_in_seconds")).and_then(i64_of).unwrap_or(0);
        (token, expires)
    }

    /// Lightspeed sync parameters for a database: a JSON text.
    pub fn sync_params(&self, database: i64) -> Option<String> {
        if database == 7 {
            return Some(r#"{"mnet_rank_types":[44]}"#.into());
        }
        let key = match database {
            1 => "mailbox",
            2 | 95 => "contact",
            _ => "e2ee",
        };
        let v = self.text("LSPlatformMessengerSyncParams", key);
        (!v.is_empty()).then_some(v)
    }

    /// The device id the page uses for Lightspeed (and the realtime socket).
    pub fn device_id(&self) -> String {
        self.text("MqttWebDeviceID", "clientID")
    }

    fn merge_module(&mut self, name: &str, config: &Value) {
        let Value::Object(new) = config else { return };
        let entry = self.modules.entry(name.to_string()).or_insert_with(|| Value::Object(Default::default()));
        if let Value::Object(old) = entry {
            for (k, v) in new {
                old.insert(k.clone(), v.clone());
            }
        }
    }
}

/// The `<script>` and `<link>` tags of an HTML page. Script bodies are raw text up to
/// `</script>` (JSON in them escapes that sequence).
pub fn find_tags(html: &str) -> (Vec<Tag>, Vec<Tag>) {
    let mut scripts = vec![];
    let mut links = vec![];
    let lower = html.to_ascii_lowercase();
    let mut i = 0;
    while let Some(off) = lower[i..].find('<') {
        let start = i + off;
        let rest = &lower[start + 1..];
        let (is_script, is_link) = (starts_tag(rest, "script"), starts_tag(rest, "link"));
        if !is_script && !is_link {
            i = start + 1;
            continue;
        }
        let Some(end) = lower[start..].find('>').map(|e| start + e) else { break };
        let attrs = parse_attrs(&html[start + 1 + if is_script { 6 } else { 4 }..end]);
        if is_script {
            let body_start = end + 1;
            let body_end = lower[body_start..].find("</script").map(|e| body_start + e).unwrap_or(html.len());
            scripts.push(Tag { attrs, body: html[body_start..body_end].replace(",BootloaderConfig", ",") });
            i = body_end;
        } else {
            links.push(Tag { attrs, body: String::new() });
            i = end + 1;
        }
    }
    (scripts, links)
}

fn starts_tag(rest: &str, name: &str) -> bool {
    rest.starts_with(name)
        && rest[name.len()..].chars().next().is_some_and(|c| c.is_ascii_whitespace() || c == '>' || c == '/')
}

fn parse_attrs(s: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        while i < b.len() && (b[i].is_ascii_whitespace() || b[i] == b'/') {
            i += 1;
        }
        let ks = i;
        while i < b.len() && !b[i].is_ascii_whitespace() && b[i] != b'=' && b[i] != b'/' {
            i += 1;
        }
        if ks == i {
            i += 1;
            continue;
        }
        let key = s[ks..i].to_ascii_lowercase();
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        let mut val = String::new();
        if i < b.len() && b[i] == b'=' {
            i += 1;
            while i < b.len() && b[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < b.len() && (b[i] == b'"' || b[i] == b'\'') {
                let q = b[i];
                let vs = i + 1;
                i = vs;
                while i < b.len() && b[i] != q {
                    i += 1;
                }
                val = s[vs..i.min(b.len())].to_string();
                i += 1;
            } else {
                let vs = i;
                while i < b.len() && !b[i].is_ascii_whitespace() {
                    i += 1;
                }
                val = s[vs..i].to_string();
            }
        }
        out.insert(key, html_unescape(&val));
    }
    out
}

fn html_unescape(s: &str) -> String {
    s.replace("&amp;", "&").replace("&quot;", "\"").replace("&#039;", "'").replace("&lt;", "<").replace("&gt;", ">")
}

/// Reads everything Relay needs from the messages page.
pub fn parse_page(html: &str) -> PageData {
    let mut data = PageData::default();
    let (scripts, links) = find_tags(html);
    for tag in &scripts {
        match tag.attrs.get("id").map(String::as_str) {
            Some("envjson") => {}
            Some("__eqmc") => handle_eqmc(&mut data, &tag.body),
            _ => {
                if let Some(src) = tag.attrs.get("src").filter(|s| s.starts_with("https://")) {
                    data.script_urls.push(src.clone());
                }
                let body = tag.body.trim();
                if body.is_empty() {
                    continue;
                }
                let Ok(v) = serde_json::from_str::<Value>(body) else { continue };
                if let Some(require) = v.get("require").and_then(Value::as_array) {
                    for entry in require {
                        handle_module(&mut data, entry);
                    }
                }
            }
        }
    }
    // Script files the page preloads come first when searching for the version.
    let mut urls: Vec<String> = links
        .iter()
        .filter(|l| l.attrs.get("as").map(String::as_str) == Some("script"))
        .filter_map(|l| l.attrs.get("href").filter(|h| !h.is_empty()).cloned())
        .collect();
    urls.append(&mut data.script_urls);
    data.script_urls = urls;
    data
}

fn handle_eqmc(data: &mut PageData, body: &str) {
    let Ok(v) = serde_json::from_str::<Value>(body.trim()) else { return };
    if let Some(f) = v.get("f").and_then(Value::as_str) {
        data.eqmc_dtsg = f.to_string();
    }
    let Some(u) = v.get("u").and_then(Value::as_str) else { return };
    let Ok(url) = url::Url::parse(&format!("https://www.facebook.com{u}")) else { return };
    for (k, v) in url.query_pairs() {
        match k.as_ref() {
            "jazoest" => data.jazoest = v.into_owned(),
            "__comet_req" => data.comet_req = v.into_owned(),
            _ => {}
        }
    }
}

/// A top-level `require` entry: `[name, method, _, args]`.
fn handle_module(data: &mut PageData, entry: &Value) {
    let Some(arr) = entry.as_array() else { return };
    let (Some(name), Some(args)) = (arr.first().and_then(Value::as_str), arr.get(3)) else { return };
    match name {
        "ScheduledServerJS" | "ScheduledServerJSWithCSS" => {
            for item in args.as_array().into_iter().flatten() {
                handle_ssjs(data, item);
            }
        }
        "Bootloader" => {
            for payload in args.as_array().into_iter().flatten() {
                handle_bootloader(data, payload);
            }
        }
        _ => {}
    }
}

fn handle_ssjs(data: &mut PageData, item: &Value) {
    if let Some(defines) = item.as_array() {
        for d in defines {
            handle_define(data, d);
        }
        return;
    }
    let Some(bbox) = item.get("__bbox") else { return };
    for r in bbox.get("require").and_then(Value::as_array).into_iter().flatten() {
        handle_require(data, r);
    }
    for d in bbox.get("define").and_then(Value::as_array).into_iter().flatten() {
        handle_define(data, d);
    }
}

/// `[module, deps, config, configId]`.
fn handle_define(data: &mut PageData, d: &Value) {
    let Some(arr) = d.as_array() else { return };
    let (Some(name), Some(config), Some(id)) = (arr.first().and_then(Value::as_str), arr.get(2), arr.get(3).and_then(i64_of))
    else {
        return;
    };
    if id <= 0 {
        return;
    }
    data.dyn_bits.push(id as u32);
    data.merge_module(name, config);
}

fn handle_bootloader(data: &mut PageData, payload: &Value) {
    if let Some(up) = payload.get("csrUpgrade").and_then(Value::as_str) {
        data.csr_bits.extend(parse_bits(up));
    }
    let phd_on = data.modules.get("BootloaderConfig").and_then(|c| c.get("phdOn")).and_then(Value::as_bool).unwrap_or(false);
    if let Some(map) = payload.get("rsrcMap").and_then(Value::as_object) {
        for v in map.values() {
            let c = v.get("c").and_then(i64_of).unwrap_or(0);
            if (phd_on && c == 2) || (!phd_on && c != 0) {
                if let Some(p) = v.get("p").and_then(Value::as_str) {
                    data.csr_bits.extend(parse_bits(p));
                }
            }
        }
    }
}

/// ":12,34,0" → [12, 34].
fn parse_bits(s: &str) -> Vec<u32> {
    s.strip_prefix(':')
        .unwrap_or(s)
        .split(',')
        .filter_map(|p| p.trim().parse::<u32>().ok())
        .filter(|n| *n != 0)
        .collect()
}

/// A `__bbox.require` entry: `[name, method, _, args]`.
fn handle_require(data: &mut PageData, r: &Value) {
    let Some(arr) = r.as_array() else { return };
    let Some(name) = arr.first().and_then(Value::as_str) else { return };
    let name = if name.starts_with("CometPlatformRootClient@") { "CometPlatformRootClient" } else { name };
    match name {
        "CometPlatformRootClient" => {
            let kind = arr.get(1).and_then(Value::as_str).unwrap_or("");
            let preloaders = match kind {
                "init" => arr.get(3).and_then(|a| a.get(4)),
                "initialize" => arr.get(3).and_then(|a| a.get(0)).and_then(|o| o.get("expectedPreloaders")),
                _ => None,
            };
            for p in preloaders.and_then(Value::as_array).into_iter().flatten() {
                let id = p.get("preloaderID").and_then(Value::as_str).unwrap_or("");
                if !id.starts_with("adp_LSPlatformGraphQLLightspeedRequest") {
                    continue;
                }
                if let Some(doc) = p.get("queryID").and_then(str_of) {
                    data.ls_doc_id.get_or_insert(doc);
                }
                let payload = p.get("variables").and_then(|v| v.get("requestPayload")).and_then(Value::as_str);
                if let Some(version) = payload
                    .and_then(|s| serde_json::from_str::<Value>(s).ok())
                    .and_then(|v| v.get("version").and_then(i64_of))
                {
                    data.version_id = version;
                    break;
                }
            }
        }
        "RelayPrefetchedStreamCache" => {
            let Some(args) = arr.get(3).and_then(Value::as_array) else { return };
            let (Some(id), Some(bbox)) = (args.first().and_then(Value::as_str), args.get(1)) else { return };
            let query = id.replace("adp_", "");
            let query = query.split("RelayPreloader_").next().unwrap_or("");
            if query != "LSPlatformGraphQLLightspeedRequestQuery" {
                return;
            }
            if let Some(result) = bbox.get("__bbox").and_then(|b| b.get("result")) {
                if let Some(p) = ls_payload_of(result) {
                    data.ls_payloads.push(p);
                }
            }
        }
        _ => {}
    }
}

/// The Lightspeed payload of a GraphQL result (`data.viewer.lightspeed_web_request`).
pub fn ls_payload_of(result: &Value) -> Option<LsPayload> {
    let req = result.get("data")?.get("viewer")?.get("lightspeed_web_request")?;
    let payload = req.get("payload")?.as_str()?.to_string();
    if payload.is_empty() {
        return None;
    }
    let deps = req
        .get("dependencies")
        .and_then(Value::as_array)
        .map(|deps| {
            deps.iter()
                .filter_map(|d| {
                    let name = d.get("name")?.as_str()?;
                    let value = d.get("value")?.get("__dr")?.as_str()?;
                    Some((name.to_string(), value.to_string()))
                })
                .collect()
        })
        .unwrap_or_default();
    Some(LsPayload { payload, deps })
}

/// The `LSVersion` module in a script file.
pub fn version_in_script(js: &str) -> Option<i64> {
    let re = regex::Regex::new(r#"__d\("LSVersion"[^)]+\)\{\w\.exports="(\d+)"\}"#).ok()?;
    re.captures(js)?.get(1)?.as_str().parse().ok()
}

/// Facebook's compressed bitmap of indices (`__dyn`, `__csr`): run lengths of the 0/1
/// array, Elias-gamma coded, six bits per character.
pub fn compress_bitmap(indices: &[u32]) -> String {
    let Some(&max) = indices.iter().max() else { return String::new() };
    let mut bits = vec![false; max as usize + 1];
    for &i in indices {
        bits[i as usize] = true;
    }
    let mut out = String::from(if bits[0] { "1" } else { "0" });
    let mut run = 1u32;
    for i in 1..=bits.len() {
        if i < bits.len() && bits[i] == bits[i - 1] {
            run += 1;
            continue;
        }
        let bin = format!("{run:b}");
        out.push_str(&"0".repeat(bin.len() - 1));
        out.push_str(&bin);
        run = 1;
    }
    while out.len() % 6 != 0 {
        out.push('0');
    }
    const ALPHABET: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ-_";
    out.as_bytes()
        .chunks(6)
        .map(|c| {
            let n = c.iter().fold(0usize, |acc, b| acc * 2 + usize::from(*b == b'1'));
            ALPHABET[n] as char
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bitmaps_match_facebooks_encoding() {
        assert_eq!(compress_bitmap(&[2, 5]), "aE");
        assert_eq!(compress_bitmap(&[1, 2, 3, 10, 11]), "mp0");
        assert_eq!(compress_bitmap(&[]), "");
    }

    #[test]
    fn reads_configs_version_and_inbox_from_the_page() {
        let ls_payload = r#"{"name":null,"step":[1,[5,"executeFirstBlockForSyncTransaction"]]}"#;
        let prefetch = serde_json::json!(["RelayPrefetchedStreamCache", "next", [], [
            "adp_LSPlatformGraphQLLightspeedRequestQueryRelayPreloader_6650a1",
            {"__bbox": {"complete": true, "result": {"data": {"viewer": {"lightspeed_web_request": {
                "dependencies": [{"name": "a", "value": {"__dr": "LSDep"}}],
                "payload": ls_payload
            }}}}}}
        ]]);
        let preloader = serde_json::json!(["CometPlatformRootClient@abc", "init", [], [0, 0, 0, 0, [
            {"preloaderID": "adp_Other", "variables": {}},
            {"preloaderID": "adp_LSPlatformGraphQLLightspeedRequestQueryRelayPreloader_1", "queryID": "123456",
             "variables": {"requestPayload": "{\"database\":1,\"version\":\"9477666248971112\"}"}}
        ]]]);
        let ssjs = serde_json::json!({"require": [["ScheduledServerJS", "handle", null, [
            {"__bbox": {
                "define": [
                    ["LSD", [], {"token": "LSDTOKEN"}, 323],
                    ["DTSGInitialData", [], {"token": "DTSG"}, 258],
                    ["CurrentUserInitialData", [], {"ACCOUNT_ID": "100012345678901", "USER_ID": "100012345678901", "NAME": "Jane Doe"}, 270],
                    ["CurrentUserInitialData", [], {"SHORT_NAME": "Jane"}, 270],
                    ["MessengerWebInitData", [], {"appId": 772021112871879u64, "cryptoAuthToken": {"encrypted_serialized_cat": "CAT", "expiration_time_in_seconds": 1718086400}}, 4875],
                    ["LSPlatformMessengerSyncParams", [], {"mailbox": "{\"locale\":\"en_US\"}"}, 5967],
                    ["Ignored", [], {}, -1]
                ],
                "require": [preloader, prefetch]
            }},
            [["MqttWebDeviceID", [], {"clientID": "dev-uuid"}, 5003]]
        ]]]});
        let html = format!(
            r#"<html><head><link rel="preload" as="script" href="https://static.xx.fbcdn.net/a.js">
            <script id="__eqmc" type="application/json">{{"u":"/ajax/qm/?__a=1&__user=1&__comet_req=15&jazoest=25432","f":"EQDTSG"}}</script>
            <script type="application/json" data-sjs>{ssjs}</script>
            <script src="https://static.xx.fbcdn.net/b.js"></script></head></html>"#
        );
        let page = parse_page(&html);
        assert!(page.authenticated());
        assert_eq!((page.user_id().as_str(), page.name().as_str()), ("100012345678901", "Jane Doe"));
        assert_eq!(page.text("CurrentUserInitialData", "SHORT_NAME"), "Jane", "repeated modules merge");
        assert_eq!((page.fb_dtsg().as_str(), page.lsd().as_str()), ("DTSG", "LSDTOKEN"));
        assert_eq!((page.jazoest.as_str(), page.comet_req.as_str()), ("25432", "15"));
        assert_eq!(page.crypto_auth_token(), ("CAT".to_string(), 1718086400));
        assert_eq!(page.int("MessengerWebInitData", "appId"), 772021112871879);
        assert_eq!(page.sync_params(1).as_deref(), Some(r#"{"locale":"en_US"}"#));
        assert_eq!(page.sync_params(7).as_deref(), Some(r#"{"mnet_rank_types":[44]}"#));
        assert_eq!(page.device_id(), "dev-uuid");
        assert_eq!(page.version_id, 9477666248971112);
        assert_eq!(page.ls_doc_id.as_deref(), Some("123456"));
        assert_eq!(page.ls_payloads.len(), 1);
        assert_eq!(page.ls_payloads[0].payload, ls_payload);
        assert_eq!(page.ls_payloads[0].deps.get("a").map(String::as_str), Some("LSDep"));
        let mut bits = page.dyn_bits.clone();
        bits.sort();
        assert_eq!(bits, vec![258, 270, 270, 323, 4875, 5003, 5967]);
        assert_eq!(page.script_urls, vec!["https://static.xx.fbcdn.net/a.js", "https://static.xx.fbcdn.net/b.js"]);
    }

    #[test]
    fn a_logged_out_page_is_not_authenticated() {
        let page = parse_page(r#"<script>{"require":[["ScheduledServerJS","handle",null,[[["CurrentUserInitialData",[],{"ACCOUNT_ID":"0","USER_ID":"0"},270]]]]]}</script>"#);
        assert!(!page.authenticated());
        assert!(!parse_page("<html></html>").authenticated());
    }

    #[test]
    fn finds_the_version_in_a_script() {
        let js = r#"__d("LSVersion",[],(function(a,b,c,d,e,f){e.exports="9477666248971112"}),null);"#;
        assert_eq!(version_in_script(js), Some(9477666248971112));
    }
}
