//! Signing in to Clone Hero, as the official launcher does.
//!
//! 1. `POST /v2/auth/start?clientType=launcher` gives a request id and a link to Clone Hero's
//!    own sign-in page (leaderboards.clonehero.net), opened in the browser. The player signs in
//!    there with Discord or Google; no password ever passes through Truss Launcher.
//! 2. `GET /v2/auth/status?authRequestId=…` is asked every few seconds until they've approved.
//! 3. `POST /v2/auth/complete?authRequestId=…` gives the session.
//! 4. Play passes it to the game as `--lbsToken <token>`, which signs the game in.
//!
//! Confirmed with a real sign-in (2026-12-10): `status` replies `status="pending"` (with null
//! `errorCode`/`errorMessage`) while waiting; `complete` replies `sessionToken` and
//! `sessionTokenExpirationDate` (no separate game token), and the game accepts that session token
//! as `--lbsToken` (its log shows `GetAccountCoroutine`). Replies are still read leniently, and
//! the sign-in reply's field names (never values) are kept in case the form changes.
//!
//! Several accounts can be signed in at once, as in the official launcher; one is active and is
//! what Play uses (or none, to play without an account). They're saved together, encrypted with
//! Windows DPAPI for this Windows user only (`accounts.dat`), and never written in plain text or
//! shown. A single sign-in saved by an earlier version (`session.dat`) is moved over.

use futures::{SinkExt, Stream};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::PathBuf;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

const API: &str = "https://api.clonehero.net";

static HTTP: LazyLock<reqwest::Client> = LazyLock::new(|| {
    // ring, as in Truss: builds without a C toolchain (it lacks only post-quantum key exchange).
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
    reqwest::Client::builder()
        .user_agent(concat!("truss-launcher/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(30))
        .build()
        .expect("HTTP client")
});

// ---- The session ----

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Session {
    pub session_token: String,
    /// A separate token for the game, if the sign-in reply has one.
    pub lbs_token: Option<String>,
    pub expires: Option<String>,
    pub username: Option<String>,
    pub account_id: Option<u64>,
    /// The sign-in reply's form: field names and types, no values.
    pub reply_shape: String,
}

/// Never prints the tokens.
impl std::fmt::Debug for Session {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Session").field("username", &self.username).field("account_id", &self.account_id).field("expires", &self.expires).finish_non_exhaustive()
    }
}

impl Session {
    fn from_reply(v: &Value) -> Option<Session> {
        Some(Session {
            session_token: find_str(v, &["sessionToken", "accessToken", "token"])?,
            lbs_token: find_str(v, &["lbsToken"]),
            expires: find_str(v, &["sessionTokenExpirationDate", "expiresAt", "expirationDate"]),
            username: find_str(v, &["username"]),
            account_id: find_u64(v, &["accountId", "id"]),
            reply_shape: shape(v),
        })
    }

    /// What the game is given with `--lbsToken`.
    pub fn game_token(&self) -> &str {
        self.lbs_token.as_deref().unwrap_or(&self.session_token)
    }

    pub fn expired(&self) -> bool {
        self.expires
            .as_deref()
            .and_then(|e| chrono::DateTime::parse_from_rfc3339(e).ok())
            .is_some_and(|e| e < chrono::Utc::now())
    }

    pub fn name(&self) -> String {
        match (&self.username, self.account_id) {
            (Some(n), _) => n.clone(),
            (None, Some(id)) => format!("account {id}"),
            (None, None) => "your account".into(),
        }
    }
}

fn data_dir() -> Option<PathBuf> {
    directories::ProjectDirs::from("", "", "Truss Launcher").map(|d| d.data_dir().to_path_buf())
}

/// Every signed-in account, and which one Play uses.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Accounts {
    pub list: Vec<Session>,
    /// `Session::key` of the account Play uses; none to play without one.
    pub active: Option<String>,
}

impl Session {
    /// Tells accounts apart: the account id, else the name, else the token's start.
    pub fn key(&self) -> String {
        match (self.account_id, &self.username) {
            (Some(id), _) => format!("id:{id}"),
            (None, Some(n)) => format!("name:{n}"),
            (None, None) => format!("token:{}", self.session_token.chars().take(6).collect::<String>()),
        }
    }
}

impl Accounts {
    pub fn active(&self) -> Option<&Session> {
        let k = self.active.as_deref()?;
        self.list.iter().find(|s| s.key() == k)
    }

    pub fn get_mut(&mut self, key: &str) -> Option<&mut Session> {
        self.list.iter_mut().find(|s| s.key() == key)
    }

    /// Adds a sign-in (replacing an older one of the same account) and makes it the active one.
    pub fn add(&mut self, s: Session) {
        let k = s.key();
        match self.list.iter_mut().find(|x| x.key() == k) {
            Some(old) => *old = s,
            None => self.list.push(s),
        }
        self.active = Some(k);
    }

    /// Takes an account off; if it was active, the next one (if any) becomes active.
    pub fn remove(&mut self, key: &str) -> Option<Session> {
        let i = self.list.iter().position(|s| s.key() == key)?;
        let s = self.list.remove(i);
        if self.active.as_deref() == Some(key) {
            self.active = self.list.first().map(Session::key);
        }
        Some(s)
    }

    /// Plays as `key`, or without an account for None. Unknown keys change nothing.
    pub fn set_active(&mut self, key: Option<String>) {
        if key.as_ref().is_none_or(|k| self.list.iter().any(|s| &s.key() == k)) {
            self.active = key;
        }
    }

    /// Reads the saved accounts (moving over a single sign-in saved by an earlier version).
    pub fn load() -> Accounts {
        let Some(dir) = data_dir() else { return Accounts::default() };
        if let Some(a) = std::fs::read(dir.join("accounts.dat")).ok().and_then(|b| unprotect(&b)).and_then(|p| serde_json::from_slice::<Accounts>(&p).ok()) {
            return a;
        }
        let old = dir.join("session.dat");
        let Some(s) = std::fs::read(&old).ok().and_then(|b| unprotect(&b)).and_then(|p| serde_json::from_slice::<Session>(&p).ok()) else {
            return Accounts::default();
        };
        let mut a = Accounts::default();
        a.add(s);
        if a.save().is_ok() {
            let _ = std::fs::remove_file(old);
        }
        a
    }

    pub fn save(&self) -> Result<(), String> {
        let dir = data_dir().ok_or("No folder to save sign-ins in")?;
        let path = dir.join("accounts.dat");
        if self.list.is_empty() {
            let _ = std::fs::remove_file(&path);
            return Ok(());
        }
        let plain = serde_json::to_vec(self).map_err(|e| e.to_string())?;
        // Never written unencrypted: if encryption fails, nothing is saved.
        let sealed = protect(&plain).ok_or("Windows couldn't encrypt the sign-ins, so they weren't saved")?;
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let tmp = dir.join("accounts.dat.tmp");
        std::fs::write(&tmp, sealed).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, &path).map_err(|e| e.to_string())
    }
}

#[cfg(windows)]
fn protect(b: &[u8]) -> Option<Vec<u8>> {
    windows_dpapi::encrypt_data(b, windows_dpapi::Scope::User, None).ok()
}

#[cfg(windows)]
fn unprotect(b: &[u8]) -> Option<Vec<u8>> {
    windows_dpapi::decrypt_data(b, windows_dpapi::Scope::User, None).ok()
}

#[cfg(not(windows))]
fn protect(_: &[u8]) -> Option<Vec<u8>> {
    None
}

#[cfg(not(windows))]
fn unprotect(_: &[u8]) -> Option<Vec<u8>> {
    None
}

// ---- Talking to the server ----

async fn call(req: reqwest::RequestBuilder) -> Result<(reqwest::StatusCode, Value), String> {
    let r = req.send().await.map_err(|e| format!("Couldn't reach Clone Hero's servers: {e}"))?;
    let status = r.status();
    Ok((status, r.json::<Value>().await.unwrap_or(Value::Null)))
}

fn server_says(v: &Value) -> String {
    v.get("message").and_then(Value::as_str).unwrap_or("no details").to_string()
}

/// Only Clone Hero's own pages are opened.
fn on_clonehero(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else { return false };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("").to_lowercase();
    host == "clonehero.net" || host.ends_with(".clonehero.net")
}

#[derive(Debug, Clone)]
pub enum Event {
    /// Open this link so they can sign in.
    Opened(String),
    /// Still waiting; the status reply's form.
    Waiting(String),
    Done(Result<Session, String>),
}

/// The whole sign-in, as it happens.
pub fn sign_in() -> impl Stream<Item = Event> {
    iced::stream::channel(8, async move |mut tx: futures::channel::mpsc::Sender<Event>| {
        let result = run_sign_in(&mut tx).await;
        let _ = tx.send(Event::Done(result)).await;
    })
}

async fn run_sign_in(tx: &mut futures::channel::mpsc::Sender<Event>) -> Result<Session, String> {
    let (s, v) = call(HTTP.post(format!("{API}/v2/auth/start")).query(&[("clientType", "launcher")]).json(&serde_json::json!({}))).await?;
    if !s.is_success() {
        return Err(format!("Clone Hero's servers didn't start the sign-in ({s}): {}", server_says(&v)));
    }
    let id = find_str(&v, &["authRequestId"]).ok_or("The sign-in reply had no request id")?;
    let url = find_str(&v, &["authorizationUrl"]).ok_or("The sign-in reply had no sign-in link")?;
    if !on_clonehero(&url) {
        return Err("The sign-in link wasn't on clonehero.net, so it wasn't opened".into());
    }
    let _ = tx.send(Event::Opened(url)).await;

    let deadline = Instant::now() + Duration::from_secs(15 * 60);
    let mut last_shape = String::new();
    let challenge = loop {
        tokio::time::sleep(Duration::from_secs(2)).await;
        if Instant::now() > deadline {
            return Err("Sign-in timed out. Try again.".into());
        }
        // A dropped connection now and then shouldn't end the sign-in.
        let Ok((s, v)) = call(HTTP.get(format!("{API}/v2/auth/status")).query(&[("authRequestId", id.as_str())])).await else { continue };
        match s.as_u16() {
            200..=299 => {}
            404 | 410 => return Err("The sign-in request expired. Try again.".into()),
            429 => {
                tokio::time::sleep(Duration::from_secs(5)).await;
                continue;
            }
            _ => return Err(format!("Checking the sign-in failed ({s}): {}", server_says(&v))),
        }
        let sh = shape(&v);
        if sh != last_shape {
            last_shape = sh.clone();
            let _ = tx.send(Event::Waiting(sh)).await;
        }
        match progress(&v) {
            Progress::Waiting => {}
            Progress::Failed(why) => return Err(format!("The sign-in didn't go through ({why})")),
            Progress::Ready => break find_str(&v, &["authChallenge"]),
        }
    };

    let mut q = vec![("authRequestId", id)];
    if let Some(c) = challenge {
        q.push(("authChallenge", c));
    }
    let (s, v) = call(HTTP.post(format!("{API}/v2/auth/complete")).query(&q).json(&serde_json::json!({}))).await?;
    if !s.is_success() {
        return Err(format!("Couldn't finish signing in ({s}): {}", server_says(&v)));
    }
    let mut session = Session::from_reply(&v).ok_or_else(|| format!("Signed in, but the reply wasn't in a form Truss Launcher knows: {}", shape(&v)))?;
    // Fill in the name if the reply didn't have it.
    if session.username.is_none()
        && let Ok(a) = me(session.session_token.clone()).await
    {
        session.username = a.username;
        session.account_id = session.account_id.or(a.account_id);
    }
    Ok(session)
}

enum Progress {
    Waiting,
    Ready,
    Failed(String),
}

/// Reads the status reply without knowing its exact form.
fn progress(v: &Value) -> Progress {
    // The status reply has errorCode/errorMessage (null while all's well).
    if let Some(e) = find_str(v, &["errorMessage", "errorCode"]) {
        return Progress::Failed(e);
    }
    for k in ["authorized", "isAuthorized", "completed", "isCompleted", "ready"] {
        if find_bool(v, k) == Some(true) {
            return Progress::Ready;
        }
    }
    for k in ["status", "state"] {
        if let Some(s) = find_str(v, &[k]) {
            let l = s.to_lowercase();
            if ["expire", "denied", "cancel", "fail", "reject", "error"].iter().any(|w| l.contains(w)) {
                return Progress::Failed(s);
            }
            let not = l.contains("unauthoriz") || l.contains("not") || l.contains("pending") || l.contains("wait");
            if !not && ["authoriz", "approv", "complete", "success", "ready", "done"].iter().any(|w| l.contains(w)) {
                return Progress::Ready;
            }
        }
    }
    Progress::Waiting
}

#[derive(Debug, Clone)]
pub struct Account {
    pub username: Option<String>,
    pub account_id: Option<u64>,
}

#[derive(Debug, Clone)]
pub enum Problem {
    /// The server no longer accepts the session.
    SignedOut,
    /// Offline, or the server had trouble: the session may still be fine.
    Unknown,
}

/// Who the session belongs to; also tells whether it still works.
pub async fn me(token: String) -> Result<Account, Problem> {
    let (s, v) = call(HTTP.get(format!("{API}/v1/account/@me")).bearer_auth(token)).await.map_err(|_| Problem::Unknown)?;
    match s.as_u16() {
        200..=299 => Ok(Account { username: find_str(&v, &["username"]), account_id: find_u64(&v, &["accountId", "id"]) }),
        401 | 403 => Err(Problem::SignedOut),
        _ => Err(Problem::Unknown),
    }
}

/// Ends the session on the server too, if it answers (signing out works either way).
pub async fn sign_out(token: String) {
    let _ = HTTP.post(format!("{API}/v2/auth/logout")).bearer_auth(token).json(&serde_json::json!({})).send().await;
}

// ---- Checking the game picked it up ----

/// After the game starts: did it load the account? The game logs `GetAccountCoroutine` when it
/// does (seen with the official launcher, missing when started without a sign-in). `None` if
/// its log wasn't written since `since`.
pub async fn game_loaded_account(since: std::time::SystemTime) -> Option<bool> {
    tokio::time::sleep(Duration::from_secs(30)).await;
    let log = directories::BaseDirs::new()?.home_dir().join("AppData").join("LocalLow").join("srylain Inc_").join("Clone Hero").join("Player.log");
    let fresh = std::fs::metadata(&log).ok()?.modified().ok()? >= since;
    if !fresh {
        return None;
    }
    let text = std::fs::read_to_string(&log).ok()?;
    Some(text.contains("GetAccountCoroutine"))
}

// ---- Reading replies of unknown form ----

/// The first string under any of `keys`, at any depth.
fn find_str(v: &Value, keys: &[&str]) -> Option<String> {
    find(v, &|k, x| keys.contains(&k).then(|| x.as_str().map(str::to_string)).flatten())
}

fn find_u64(v: &Value, keys: &[&str]) -> Option<u64> {
    find(v, &|k, x| keys.contains(&k).then(|| x.as_u64().or_else(|| x.as_str()?.parse().ok())).flatten())
}

fn find_bool(v: &Value, key: &str) -> Option<bool> {
    find(v, &|k, x| (k == key).then(|| x.as_bool()).flatten())
}

fn find<T>(v: &Value, pick: &dyn Fn(&str, &Value) -> Option<T>) -> Option<T> {
    match v {
        Value::Object(m) => m.iter().find_map(|(k, x)| pick(k, x)).or_else(|| m.values().find_map(|x| find(x, pick))),
        Value::Array(a) => a.iter().find_map(|x| find(x, pick)),
        _ => None,
    }
}

/// A reply's form for messages: field names with types; values only for `status`/`state`.
pub fn shape(v: &Value) -> String {
    match v {
        Value::Object(m) => {
            let parts: Vec<String> = m
                .iter()
                .map(|(k, x)| match x {
                    Value::String(s) if matches!(k.as_str(), "status" | "state") && s.len() <= 24 => format!("{k}=\"{s}\""),
                    Value::String(s) => format!("{k}: text({})", s.len()),
                    Value::Bool(b) => format!("{k}={b}"),
                    Value::Number(_) => format!("{k}: number"),
                    Value::Null => format!("{k}: null"),
                    x @ Value::Object(_) => format!("{k}: {}", shape(x)),
                    Value::Array(a) => format!("{k}: list({})", a.len()),
                })
                .collect();
            format!("{{{}}}", parts.join(", "))
        }
        Value::Null => "empty".into(),
        _ => "not an object".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Starts a sign-in nobody finishes and asks its status once: shows the forms, no values.
    /// `cargo test -- --ignored --nocapture live_status`
    #[test]
    #[ignore]
    fn live_status() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let (s, v) = call(HTTP.post(format!("{API}/v2/auth/start")).query(&[("clientType", "launcher")]).json(&json!({}))).await.unwrap();
            println!("start {s}: {}", shape(&v));
            let id = find_str(&v, &["authRequestId"]).unwrap();
            assert!(on_clonehero(&find_str(&v, &["authorizationUrl"]).unwrap()));
            let (s, v) = call(HTTP.get(format!("{API}/v2/auth/status")).query(&[("authRequestId", id.as_str())])).await.unwrap();
            let p = match progress(&v) {
                Progress::Waiting => "waiting".to_string(),
                Progress::Ready => "READY (wrong: nobody signed in)".to_string(),
                Progress::Failed(w) => format!("failed: {w}"),
            };
            println!("status {s}: {} -> read as {p}", shape(&v));
        });
    }

    /// The saved sign-in's reply form and which token the game gets. Prints no values.
    /// `cargo test -- --ignored --nocapture saved_form`
    #[test]
    #[ignore]
    fn saved_form() {
        let s = Accounts::load().active().cloned().expect("no saved sign-in");
        println!("reply: {}", s.reply_shape);
        println!("game gets: {}", if s.lbs_token.is_some() { "lbsToken" } else { "sessionToken" });
        println!("expires set: {}, expired: {}, has name: {}, has id: {}", s.expires.is_some(), s.expired(), s.username.is_some(), s.account_id.is_some());
    }

    /// A reply with signatures and tokens taken out, for reading what the server sent: links
    /// lose their query string (where signatures go), long or token-like text is replaced by its
    /// length, and lists show their first two items.
    fn unsigned(v: &Value) -> Value {
        match v {
            Value::String(s) if s.starts_with("http") => Value::String(format!("{} [query removed]", s.split('?').next().unwrap_or(""))),
            Value::String(s) if s.len() > 120 || s.to_lowercase().contains("token") => Value::String(format!("text({})", s.len())),
            Value::Array(a) => Value::Array(a.iter().take(2).map(unsigned).chain((a.len() > 2).then(|| Value::String(format!("...{} items", a.len())))).collect()),
            Value::Object(m) => Value::Object(m.iter().map(|(k, x)| (k.clone(), if k.to_lowercase().contains("token") { Value::String("hidden".into()) } else { unsigned(x) })).collect()),
            x => x.clone(),
        }
    }

    /// Asks `sign-build-urls` with the saved sign-in and the bodies in `PROBE` (one JSON per
    /// line), printing replies without signatures or tokens (see `unsigned`).
    /// `PROBE='{}' cargo test -- --ignored --nocapture probe_build_urls`
    #[test]
    #[ignore]
    fn probe_build_urls() {
        let s = Accounts::load().active().cloned().expect("no saved sign-in");
        let bodies = std::env::var("PROBE").unwrap_or_else(|_| "{}".into());
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            for body in bodies.lines().filter(|l| !l.trim().is_empty()) {
                let body: Value = serde_json::from_str(body).unwrap();
                let req = HTTP.post(format!("{API}/v2/auth/sign-build-urls")).bearer_auth(&s.session_token).json(&body);
                let (st, v) = call(req).await.unwrap();
                println!("POST {body} -> {st}: {}", unsigned(&v));
            }
        });
    }

    /// Shows the saved accounts' keys and which is active (no tokens).
    /// `cargo test -- --ignored --nocapture saved_accounts`
    #[test]
    #[ignore]
    fn saved_accounts() {
        let a = Accounts::load();
        for s in &a.list {
            println!("key {:?}, name set: {}, id set: {}, expired: {}", s.key().split(':').next(), s.username.is_some(), s.account_id.is_some(), s.expired());
        }
        println!("active matches one: {}, active is set: {}", a.active().is_some(), a.active.is_some());
    }

    #[test]
    fn accounts_switch_and_remove() {
        let s = |id: u64, name: &str| Session { session_token: format!("t{id}"), account_id: Some(id), username: Some(name.into()), ..Default::default() };
        let mut a = Accounts::default();
        a.add(s(1, "one"));
        a.add(s(2, "two"));
        assert_eq!(a.active().unwrap().name(), "two", "a new sign-in becomes active");
        a.set_active(Some("id:1".into()));
        assert_eq!(a.active().unwrap().name(), "one");
        a.set_active(Some("id:9".into()));
        assert_eq!(a.active().unwrap().name(), "one", "unknown accounts are ignored");
        a.add(Session { session_token: "new".into(), ..s(1, "one renamed") });
        assert_eq!(a.list.len(), 2, "signing in again replaces the old sign-in");
        assert_eq!(a.active().unwrap().session_token, "new");
        a.set_active(None);
        assert!(a.active().is_none(), "playing without an account");
        a.set_active(Some("id:1".into()));
        a.remove("id:1");
        assert_eq!(a.active().unwrap().name(), "two", "removing the active one moves to the next");
        a.remove("id:2");
        assert!(a.active().is_none() && a.list.is_empty());
    }

    #[test]
    fn unsigned_hides_signatures() {
        let v = unsigned(&json!({"url": "https://dl.clonehero.net/a/b.json?sig=SECRET", "sessionToken": "x", "list": [1, 2, 3, 4]}));
        let t = v.to_string();
        assert!(!t.contains("SECRET") && !t.contains("\"x\""), "{t}");
        assert!(t.contains("https://dl.clonehero.net/a/b.json"));
        assert!(t.contains("...4 items"));
    }

    #[test]
    fn only_clonehero_links() {
        assert!(on_clonehero("https://leaderboards.clonehero.net/login?authRequestId=1"));
        assert!(on_clonehero("https://clonehero.net/x"));
        assert!(!on_clonehero("http://leaderboards.clonehero.net/login"));
        assert!(!on_clonehero("https://clonehero.net.evil.com/login"));
        assert!(!on_clonehero("https://evilclonehero.net/"));
    }

    #[test]
    fn reads_progress() {
        assert!(matches!(progress(&json!({"status": "pending"})), Progress::Waiting));
        assert!(matches!(progress(&json!({"status": "authorized"})), Progress::Ready));
        assert!(matches!(progress(&json!({"status": "unauthorized"})), Progress::Waiting));
        assert!(matches!(progress(&json!({"authorized": true})), Progress::Ready));
        assert!(matches!(progress(&json!({"data": {"status": "expired"}})), Progress::Failed(_)));
        assert!(matches!(progress(&json!({})), Progress::Waiting));
        // As the server sends it while waiting.
        assert!(matches!(progress(&json!({"status": "pending", "errorCode": null, "errorMessage": null, "provider": null})), Progress::Waiting));
        assert!(matches!(progress(&json!({"status": "pending", "errorCode": "ACCESS_DENIED", "errorMessage": null})), Progress::Failed(_)));
    }

    #[test]
    fn reads_session_and_hides_values() {
        let v = json!({"sessionToken": "secret-abc", "sessionTokenExpirationDate": "2027-01-01T00:00:00.000Z", "account": {"accountId": 1234, "username": "example-player"}});
        let s = Session::from_reply(&v).unwrap();
        assert_eq!(s.game_token(), "secret-abc");
        assert_eq!(s.account_id, Some(1234));
        assert_eq!(s.name(), "example-player");
        assert!(!s.expired());
        assert!(!format!("{s:?}").contains("secret"));
        assert!(!s.reply_shape.contains("secret"));
        let lbs = Session::from_reply(&json!({"sessionToken": "a", "lbsToken": "b"})).unwrap();
        assert_eq!(lbs.game_token(), "b");
    }
}
