//! Facebook over HTTPS, as the desktop web app does it: the session cookies, loading the
//! messages page (which yields every token and the first inbox data), and GraphQL
//! requests, including Lightspeed sync requests.

use std::collections::BTreeMap;
use std::time::Duration;

use rand::Rng as _;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use serde_json::{json, Value};

use super::page::{self, LsPayload, PageData};

pub const BASE_URL: &str = "https://www.facebook.com";
pub const MESSAGES_URL: &str = "https://www.facebook.com/messages";
pub const GRAPHQL_URL: &str = "https://www.facebook.com/api/graphql/";
/// Fallback doc ids; the page's own preloader names the current Lightspeed one.
pub const LS_DOC_ID: &str = "9697184873702141";
pub const CAT_DOC_ID: &str = "29559957360285299";

pub const CHROME: &str = "157";
pub const CHROME_FULL: &str = "157.0.8103.78";
pub const USER_AGENT: &str =
    "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/157.0.0.0 Safari/537.36";
const ASBD_ID: &str = "359341";

/// Why Facebook refused: what the user must do differs.
#[derive(Debug, Clone, PartialEq)]
pub enum FbError {
    /// The session ended (logged out elsewhere, password changed, expired): log in again.
    LoggedOut(String),
    /// Facebook wants the user to confirm something in a browser (checkpoint, challenge,
    /// consent, suspension). Logging in again on Facebook's page usually resolves it.
    Blocked(String),
    RateLimited,
    /// Anything else: network trouble, a changed page. Worth retrying later.
    Other(String),
}

impl std::fmt::Display for FbError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FbError::LoggedOut(why) => write!(f, "Facebook logged Relay out ({why}). Log in again."),
            FbError::Blocked(why) => write!(f, "Facebook wants you to confirm something first ({why}). Log in again to see it."),
            FbError::RateLimited => write!(f, "Facebook is rate limiting Relay. It will try again later."),
            FbError::Other(why) => write!(f, "{why}"),
        }
    }
}

impl FbError {
    /// Retrying won't help until the user logs in again.
    pub fn is_permanent(&self) -> bool {
        matches!(self, FbError::LoggedOut(_) | FbError::Blocked(_))
    }
}

fn other(e: impl std::fmt::Display) -> FbError {
    FbError::Other(e.to_string())
}

/// The session cookies, by name ("c_user", "xs", "datr", "fr", …).
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Cookies(pub BTreeMap<String, String>);

impl Cookies {
    /// From a Cookie header ("name=value; name2=value2"), as Android's cookie store or a
    /// browser gives it.
    pub fn parse(header: &str) -> Self {
        Cookies(
            header
                .split(';')
                .filter_map(|p| {
                    let (k, v) = p.trim().split_once('=')?;
                    let k = k.trim();
                    (!k.is_empty()).then(|| (k.to_string(), v.trim().trim_matches('"').to_string()))
                })
                .collect(),
        )
    }

    pub fn get(&self, name: &str) -> &str {
        self.0.get(name).map(String::as_str).unwrap_or("")
    }

    pub fn user_id(&self) -> &str {
        self.get("c_user")
    }

    /// The cookies a session needs.
    pub fn missing(&self) -> Vec<&'static str> {
        ["c_user", "xs", "datr"].into_iter().filter(|n| self.get(n).is_empty()).collect()
    }

    pub fn header(&self) -> String {
        self.0.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("; ")
    }

    /// Applies a response's Set-Cookie headers. Returns whether `xs` was deleted.
    pub fn update(&mut self, headers: &HeaderMap) -> bool {
        let mut xs_deleted = false;
        for v in headers.get_all(reqwest::header::SET_COOKIE) {
            let Ok(v) = v.to_str() else { continue };
            let mut parts = v.split(';');
            let Some((name, value)) = parts.next().and_then(|nv| nv.split_once('=')) else { continue };
            let (name, value) = (name.trim(), value.trim().trim_matches('"'));
            let mut delete = false;
            for attr in parts {
                let (k, v) = attr.split_once('=').unwrap_or((attr, ""));
                match k.trim().to_ascii_lowercase().as_str() {
                    "max-age" => delete |= v.trim().parse::<i64>().is_ok_and(|n| n <= 0),
                    "expires" => delete |= expired(v.trim()),
                    _ => {}
                }
            }
            if delete || value == "deleted" {
                self.0.remove(name);
                xs_deleted |= name == "xs";
            } else {
                self.0.insert(name.to_string(), value.to_string());
            }
        }
        xs_deleted
    }
}

/// An `Expires` date in the past (Facebook deletes cookies with 1970 dates).
fn expired(date: &str) -> bool {
    date.contains("1970") || date.contains("Jan 01 1970")
}

/// A logged-in Facebook session: cookies, the page's configuration and request counters.
pub struct Session {
    client: reqwest::Client,
    pub cookies: Cookies,
    pub page: PageData,
    req: u64,
    ls_request_id: u64,
    web_session_id: String,
    dyn_bitmap: String,
    csr_bitmap: String,
    /// Pages and requests worth noting in the connection log.
    pub notes: Vec<String>,
}

fn rand_chars(n: usize) -> String {
    const CHARS: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let mut rng = rand::rng();
    (0..n).map(|_| CHARS[rng.random_range(0..CHARS.len())] as char).collect()
}

fn header(name: &str, value: &str) -> Option<(HeaderName, HeaderValue)> {
    Some((HeaderName::from_bytes(name.as_bytes()).ok()?, HeaderValue::from_str(value).ok()?))
}

/// Strip the anti-JSON-hijacking prefix.
pub fn strip_prefix(body: &str) -> &str {
    body.strip_prefix("for (;;);").unwrap_or(body)
}

/// An HTTP client with the Mozilla roots that doesn't follow redirects by itself.
pub fn new_client() -> Result<reqwest::Client, FbError> {
    let roots = webpki_root_certs::TLS_SERVER_ROOT_CERTS
        .iter()
        .filter_map(|der| reqwest::Certificate::from_der(der.as_ref()).ok());
    reqwest::Client::builder()
        .tls_certs_only(roots)
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(20))
        .timeout(Duration::from_secs(90))
        .build()
        .map_err(other)
}

impl Session {
    pub fn new(cookies: Cookies) -> Result<Self, FbError> {
        let client = new_client()?;
        Ok(Session {
            client,
            cookies,
            page: PageData::default(),
            req: 1,
            ls_request_id: 0,
            web_session_id: String::new(),
            dyn_bitmap: String::new(),
            csr_bitmap: String::new(),
            notes: vec![],
        })
    }

    pub fn client(&self) -> &reqwest::Client {
        &self.client
    }

    fn base_headers(&self, document: bool) -> HeaderMap {
        let viewport = self.cookies.get("wd").split('x').next().filter(|w| !w.is_empty()).unwrap_or("1920").to_string();
        let ua_brands = format!(r#""Not-A.Brand";v="99", "Google Chrome";v="{CHROME}", "Chromium";v="{CHROME}""#);
        let ua_full = format!(r#""Not-A.Brand";v="99.0.0.0", "Google Chrome";v="{CHROME_FULL}", "Chromium";v="{CHROME_FULL}""#);
        let mut list = vec![
            ("accept-language", "en-US,en;q=0.9".to_string()),
            ("dpr", "1".into()),
            ("user-agent", USER_AGENT.into()),
            ("sec-ch-ua", ua_brands),
            ("sec-ch-ua-platform", r#""Linux""#.into()),
            ("sec-ch-prefers-color-scheme", "light".into()),
            ("sec-ch-ua-full-version-list", ua_full),
            ("sec-ch-ua-mobile", "?0".into()),
            ("sec-ch-ua-model", r#""""#.into()),
            ("sec-ch-ua-platform-version", r#""""#.into()),
            ("viewport-width", viewport),
            ("x-asbd-id", ASBD_ID.into()),
        ];
        if document {
            list.extend([
                ("accept", "text/html,application/xhtml+xml,application/xml;q=0.9,image/avif,image/webp,image/apng,*/*;q=0.8,application/signed-exchange;v=b3;q=0.7".to_string()),
                ("sec-fetch-dest", "document".into()),
                ("sec-fetch-mode", "navigate".into()),
                ("sec-fetch-site", "none".into()),
                ("sec-fetch-user", "?1".into()),
                ("upgrade-insecure-requests", "1".into()),
            ]);
        } else {
            list.push(("accept", "*/*".into()));
        }
        let cookie = self.cookies.header();
        if !cookie.is_empty() {
            list.push(("cookie", cookie));
        }
        list.into_iter().filter_map(|(k, v)| header(k, &v)).collect()
    }

    /// Loads the messages page, following redirects by hand (cookies apply at every
    /// hop; a login, checkpoint or consent page means the session can't be used).
    pub async fn load_page(&mut self) -> Result<(), FbError> {
        if self.cookies.get("xs").is_empty() {
            return Err(FbError::LoggedOut("no session cookie".into()));
        }
        let mut url = url::Url::parse(MESSAGES_URL).map_err(other)?;
        let mut attempt = 0;
        let html = 'fetch: loop {
            for _hop in 0..=5 {
                let resp = match self.client.get(url.clone()).headers(self.base_headers(true)).send().await {
                    Ok(r) => r,
                    Err(e) if attempt < 3 => {
                        attempt += 1;
                        self.notes.push(format!("page fetch failed, retrying: {e}"));
                        tokio::time::sleep(Duration::from_secs(3 * attempt)).await;
                        continue 'fetch;
                    }
                    Err(e) => return Err(FbError::Other(format!("Could not reach Facebook: {e}"))),
                };
                let xs_deleted = self.cookies.update(resp.headers());
                let status = resp.status();
                if status.is_redirection() {
                    let location = resp.headers().get("location").and_then(|l| l.to_str().ok()).unwrap_or("");
                    let next = url.join(location).map_err(other)?;
                    self.notes.push(format!("redirected to {}", next.path()));
                    check_redirect(next.path())?;
                    if xs_deleted {
                        return Err(FbError::LoggedOut("Facebook ended the session".into()));
                    }
                    url = next;
                    continue;
                }
                if status.as_u16() == 429 {
                    return Err(FbError::RateLimited);
                }
                if status.is_server_error() && attempt < 3 {
                    attempt += 1;
                    self.notes.push(format!("page fetch: HTTP {status}, retrying"));
                    tokio::time::sleep(Duration::from_secs(3 * attempt)).await;
                    continue 'fetch;
                }
                if !status.is_success() {
                    return Err(FbError::Other(format!("Facebook's messages page answered HTTP {status}")));
                }
                break 'fetch resp.text().await.map_err(other)?;
            }
            return Err(FbError::Other("Too many redirects from Facebook".into()));
        };
        if html.contains(r#""USER_ID":"0""#) {
            return Err(FbError::LoggedOut("the page says nobody is logged in".into()));
        }
        let mut page = page::parse_page(&html);
        if !page.authenticated() {
            return Err(FbError::Other(format!(
                "Facebook's messages page didn't name the logged-in account ({} bytes; Facebook may have changed the page)",
                html.len()
            )));
        }
        if page.account_id() != self.cookies.user_id() {
            return Err(FbError::LoggedOut("the page is for a different account than the cookies".into()));
        }
        if page.version_id == 0 {
            self.notes.push("Lightspeed version not in the page; searching its scripts".into());
            for src in page.script_urls.clone().iter().take(40) {
                let Ok(resp) = self.client.get(src).header("user-agent", USER_AGENT).send().await else { continue };
                let Ok(js) = resp.text().await else { continue };
                if let Some(v) = page::version_in_script(&js) {
                    page.version_id = v;
                    break;
                }
            }
            if page.version_id == 0 {
                return Err(FbError::Other("Could not find the Lightspeed version on Facebook's page".into()));
            }
        }
        self.notes.push(format!(
            "page loaded: {} modules, Lightspeed version {}, {} inbox payloads",
            page.modules.len(),
            page.version_id,
            page.ls_payloads.len()
        ));
        self.web_session_id = format!("{}:{}:{}", rand_chars(6), rand_chars(6), rand_chars(6));
        self.dyn_bitmap = page::compress_bitmap(&page.dyn_bits);
        self.csr_bitmap = page::compress_bitmap(&page.csr_bits);
        self.page = page;
        Ok(())
    }

    fn next_req(&mut self) -> String {
        self.req += 1;
        radix36(self.req)
    }

    /// The form every GraphQL request sends.
    fn form(&mut self, friendly_name: &str, doc_id: &str, variables: &Value, extra: &[(&str, &str)]) -> Vec<(String, String)> {
        let p = &self.page;
        let spin_r = p.int("SiteData", "__spin_r").to_string();
        let pr = p.module_field_f64("SiteData", "pr").unwrap_or(1.0);
        let req = self.next_req();
        let p = &self.page;
        let mut form: Vec<(String, String)> = vec![
            ("__a".into(), "1".into()),
            ("__aaid".into(), "0".into()),
            ("__user".into(), p.user_id()),
            ("av".into(), p.user_id()),
            ("__req".into(), req),
            ("__hs".into(), p.text("SiteData", "haste_session")),
            ("dpr".into(), format_dpr(pr)),
            ("__ccg".into(), p.text("WebConnectionClassServerGuess", "connectionClass")),
            ("__rev".into(), spin_r.clone()),
            ("__s".into(), self.web_session_id.clone()),
            ("__hsi".into(), p.text("SiteData", "hsi")),
            ("__dyn".into(), self.dyn_bitmap.clone()),
            ("__csr".into(), self.csr_bitmap.clone()),
            ("__comet_req".into(), p.comet_req.clone()),
            ("fb_dtsg".into(), p.fb_dtsg()),
            ("jazoest".into(), p.jazoest.clone()),
            ("lsd".into(), p.lsd()),
            ("__spin_r".into(), spin_r),
            ("__spin_b".into(), p.text("SiteData", "__spin_b")),
            ("__spin_t".into(), p.int("SiteData", "__spin_t").to_string()),
            ("fb_api_caller_class".into(), "RelayModern".into()),
            ("fb_api_req_friendly_name".into(), friendly_name.into()),
            ("variables".into(), variables.to_string()),
            ("server_timestamps".into(), "true".into()),
            ("doc_id".into(), doc_id.into()),
        ];
        form.extend(extra.iter().map(|(k, v)| (k.to_string(), v.to_string())));
        form.retain(|(_, v)| !v.is_empty());
        form.sort();
        form
    }

    /// A GraphQL query; its JSON answer.
    pub async fn graphql(&mut self, friendly_name: &str, doc_id: &str, variables: &Value, extra: &[(&str, &str)]) -> Result<Value, FbError> {
        let form = self.form(friendly_name, doc_id, variables, extra);
        let mut headers = self.base_headers(false);
        for (k, v) in [
            ("x-fb-friendly-name", friendly_name.to_string()),
            ("x-fb-lsd", self.page.lsd()),
            ("sec-fetch-dest", "empty".into()),
            ("sec-fetch-mode", "cors".into()),
            ("sec-fetch-site", "same-origin".into()),
            ("origin", BASE_URL.into()),
            ("referer", format!("{BASE_URL}/messages/")),
        ] {
            if let Some((k, v)) = header(k, &v) {
                headers.insert(k, v);
            }
        }
        let resp = self
            .client
            .post(GRAPHQL_URL)
            .headers(headers)
            .form(&form)
            .send()
            .await
            .map_err(|e| FbError::Other(format!("GraphQL request failed: {e}")))?;
        let status = resp.status();
        if status.as_u16() == 429 {
            return Err(FbError::RateLimited);
        }
        if status.is_redirection() {
            let location = resp.headers().get("location").and_then(|l| l.to_str().ok()).unwrap_or("").to_string();
            check_redirect(url::Url::parse(&location).map(|u| u.path().to_string()).unwrap_or_default().as_str())?;
            return Err(FbError::Other(format!("GraphQL redirected to {location}")));
        }
        let cookie_headers = resp.headers().clone();
        let text = resp.text().await.map_err(other)?;
        if !status.is_success() {
            return Err(FbError::Other(format!("GraphQL answered HTTP {status}")));
        }
        self.cookies.update(&cookie_headers);
        // Some answers stream several JSON objects, one per line: the first is the result.
        let body = strip_prefix(text.trim());
        let first = body.lines().next().unwrap_or(body);
        let v: Value = serde_json::from_str(body)
            .or_else(|_| serde_json::from_str(first))
            .map_err(|e| FbError::Other(format!("GraphQL answer isn't JSON ({e}): {}", truncate(body, 200))))?;
        check_graphql_error(&v)?;
        Ok(v)
    }

    /// A Lightspeed sync request for one database over GraphQL.
    pub async fn ls_sync(&mut self, database: i64, cursor: Option<&str>) -> Result<LsPayload, FbError> {
        let mut payload = serde_json::Map::new();
        payload.insert("database".into(), json!(database));
        payload.insert("epoch_id".into(), json!(0));
        if let Some(params) = self.page.sync_params(database) {
            payload.insert("sync_params".into(), json!(params));
        }
        payload.insert("last_applied_cursor".into(), cursor.map(|c| json!(c)).unwrap_or(Value::Null));
        payload.insert("version".into(), json!(self.page.version_id));
        let mut variables = serde_json::Map::new();
        let device = self.page.device_id();
        if !device.is_empty() {
            variables.insert("deviceId".into(), json!(device));
        }
        variables.insert("includeChatVisibility".into(), json!(false));
        variables.insert("requestId".into(), json!(self.ls_request_id));
        variables.insert("requestPayload".into(), json!(Value::Object(payload).to_string()));
        variables.insert("requestType".into(), json!(1));
        self.ls_request_id += 1;
        let doc = self.page.ls_doc_id.clone().unwrap_or_else(|| LS_DOC_ID.into());
        let v = self
            .graphql("LSPlatformGraphQLLightspeedRequestQuery", &doc, &Value::Object(variables), &[])
            .await?;
        page::ls_payload_of(&v).ok_or_else(|| FbError::Other(format!("Lightspeed sync of database {database} returned no data")))
    }

    /// A fresh crypto auth token for encrypted chats.
    pub async fn refresh_cat(&mut self) -> Result<(String, i64), FbError> {
        let v = self.graphql("MAWCatQuery", CAT_DOC_ID, &json!({}), &[("__jssesw", "1")]).await?;
        let cat = v.get("data").and_then(|d| d.get("secure_message_over_wa_cat_query"));
        let token = cat.and_then(|c| c.get("encrypted_serialized_cat")).and_then(Value::as_str).unwrap_or("");
        if token.is_empty() {
            return Err(FbError::Other("Facebook didn't return a crypto auth token".into()));
        }
        let expires = cat.and_then(|c| c.get("expiration_time_in_seconds")).and_then(Value::as_i64).unwrap_or(0);
        Ok((token.to_string(), expires))
    }
}

impl PageData {
    fn module_field_f64(&self, module: &str, field: &str) -> Option<f64> {
        self.modules.get(module)?.get(field)?.as_f64()
    }
}

fn format_dpr(pr: f64) -> String {
    if pr <= 0.0 {
        return "1".into();
    }
    let s = format!("{pr:.4}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

fn truncate(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

pub fn radix36(mut n: u64) -> String {
    const D: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    if n == 0 {
        return "0".into();
    }
    let mut out = vec![];
    while n > 0 {
        out.push(D[(n % 36) as usize]);
        n /= 36;
    }
    out.reverse();
    String::from_utf8(out).unwrap_or_default()
}

/// Where Facebook redirects tells why it won't serve the page.
fn check_redirect(path: &str) -> Result<(), FbError> {
    let p = format!("/{}/", path.trim_matches('/'));
    if p.contains("/challenge/") || p.contains("/auth_platform/") || p == "/accounts/scraping_warning/" || p == "/accounts/update_risky_contactpoint/" {
        return Err(FbError::Blocked("a security check".into()));
    }
    if p == "/accounts/suspended/" {
        return Err(FbError::Blocked("the account is suspended".into()));
    }
    if p == "/consent/" || p == "/terms/unblock/" || p.starts_with("/privacy/consent/") {
        return Err(FbError::Blocked("terms or privacy consent".into()));
    }
    if p.contains("/checkpoint/") {
        return Err(FbError::Blocked("a checkpoint".into()));
    }
    if p == "/login.php/" || p == "/login/" {
        return Err(FbError::LoggedOut("redirected to the login page".into()));
    }
    Ok(())
}

/// Facebook's two error shapes: ajax (`{"error":1357001,...}`) and GraphQL (`{"errors":[...]}`).
fn check_graphql_error(v: &Value) -> Result<(), FbError> {
    if let Some(code) = v.get("error").and_then(Value::as_i64).filter(|c| *c != 0) {
        let summary = v.get("errorSummary").and_then(Value::as_str).unwrap_or("").to_string();
        return Err(match code {
            1357001 | 1357053 => FbError::LoggedOut(format!("{summary} ({code})")),
            _ => FbError::Other(format!("Facebook error {code}: {summary}")),
        });
    }
    let data_missing = v.get("data").is_none_or(Value::is_null);
    if let Some(errors) = v.get("errors").and_then(Value::as_array).filter(|e| !e.is_empty()) {
        if errors.iter().any(|e| e.get("requires_reauth").and_then(Value::as_bool) == Some(true)) {
            return Err(FbError::LoggedOut("Facebook asks to log in again".into()));
        }
        if data_missing {
            let msg = errors[0]
                .get("message")
                .or_else(|| errors[0].get("summary"))
                .and_then(Value::as_str)
                .unwrap_or("unknown error");
            return Err(FbError::Other(format!("GraphQL error: {msg}")));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cookies_parse_print_and_follow_set_cookie() {
        let mut c = Cookies::parse("c_user=1000; xs=12%3Aabc; datr=d; fr=f");
        assert_eq!(c.user_id(), "1000");
        assert!(c.missing().is_empty());
        assert_eq!(c.header(), "c_user=1000; datr=d; fr=f; xs=12%3Aabc");
        let mut h = HeaderMap::new();
        h.append("set-cookie", HeaderValue::from_static("fr=new; Max-Age=7776000; path=/; domain=.facebook.com"));
        h.append("set-cookie", HeaderValue::from_static("xs=deleted; expires=Thu, 01 Jan 1970 00:00:01 GMT; Max-Age=0"));
        assert!(c.update(&h));
        assert_eq!((c.get("fr"), c.get("xs")), ("new", ""));
        assert_eq!(c.missing(), vec!["xs"]);
    }

    #[test]
    fn redirects_and_errors_are_classified() {
        assert!(matches!(check_redirect("/checkpoint/1501092823525282/"), Err(FbError::Blocked(_))));
        assert!(matches!(check_redirect("/login.php"), Err(FbError::LoggedOut(_))));
        assert!(check_redirect("/messages/t/12345/").is_ok());
        assert!(matches!(check_graphql_error(&json!({"error":1357001,"errorSummary":"Please log in"})), Err(FbError::LoggedOut(_))));
        assert!(matches!(check_graphql_error(&json!({"errors":[{"message":"x"}],"data":null})), Err(FbError::Other(_))));
        assert!(check_graphql_error(&json!({"data":{"viewer":{}}})).is_ok());
    }

    #[test]
    fn counters_and_numbers_look_like_the_web_apps() {
        assert_eq!(radix36(2), "2");
        assert_eq!(radix36(10), "a");
        assert_eq!(radix36(36), "10");
        assert_eq!(format_dpr(1.0), "1");
        assert_eq!(format_dpr(2.625), "2.625");
        assert_eq!(strip_prefix("for (;;);{\"a\":1}"), "{\"a\":1}");
    }
}
