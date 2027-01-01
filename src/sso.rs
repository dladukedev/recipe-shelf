// All provider I/O runs outside the database lock. Only verified identity data crosses
// the process boundary. The client has no listener or access to application sessions.
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::PathBuf,
    process::{Command, Stdio},
    sync::{LazyLock, Mutex, OnceLock},
    time::Instant,
};
use topcoat::{
    context::Cx,
    router::{
        Body,
        request::{headers, uri},
        response::Response,
        route,
    },
};
use url::{Url, form_urlencoded};

const COOKIE: &str = "recipe_session";
const FLOW: &str = "__Host-recipe_session_flow";
static CONFIG: OnceLock<Config> = OnceLock::new();
struct Config {
    proxies: Vec<std::net::IpAddr>,
    mode: String,
    name: String,
    auto: bool,
    provision: bool,
    allowed: Vec<String>,
    admins: Vec<String>,
    origin: String,
    ttl: i64,
    input: Value,
    binary: PathBuf,
}
fn cfg() -> &'static Config {
    CONFIG.get().expect("authentication initialized")
}
pub fn only() -> bool {
    cfg().mode == "oidc"
}
pub fn proxies() -> topcoat::router::TrustedProxies {
    topcoat::router::TrustedProxies::new().networks(cfg().proxies.iter().copied())
}
pub fn enabled() -> bool {
    cfg().mode != "local"
}
pub fn provider() -> &'static str {
    &cfg().name
}
pub fn ttl() -> i64 {
    cfg().ttl
}
fn parse(get: impl Fn(&str) -> String) -> Result<Config> {
    let value = |k: &str, d: &str| {
        let v = get(k);
        if v.is_empty() { d.to_owned() } else { v }
    };
    let boolean = |k: &str| {
        value(k, "false")
            .parse::<bool>()
            .with_context(|| format!("{k} must be true or false"))
    };
    let mode = value("AUTH_MODE", "local");
    ensure!(
        matches!(mode.as_str(), "local" | "hybrid" | "oidc"),
        "AUTH_MODE must be local, hybrid or oidc"
    );
    let ttl = value("AUTH_SESSION_SECONDS", &crate::core::TOKEN_TTL.to_string())
        .parse::<i64>()
        .context("invalid AUTH_SESSION_SECONDS")?;
    ensure!(
        (1..=31536000).contains(&ttl),
        "AUTH_SESSION_SECONDS must be 1 through 31536000"
    );
    let proxies = get("AUTH_TRUSTED_PROXIES");
    let proxies = if proxies.is_empty() {
        Vec::new()
    } else {
        proxies
            .split(',')
            .map(|p| p.trim().parse())
            .collect::<std::result::Result<Vec<_>, _>>()
            .context("AUTH_TRUSTED_PROXIES requires comma-separated proxy IP addresses")?
    };
    let mut c = Config {
        proxies,
        mode,
        ttl,
        name: String::new(),
        auto: false,
        provision: false,
        allowed: vec![],
        admins: vec![],
        origin: String::new(),
        input: Value::Null,
        binary: PathBuf::new(),
    };
    if c.mode == "local" {
        return Ok(c);
    }
    let secure = |k: &str| -> Result<Url> {
        let u =
            Url::parse(&get(k)).with_context(|| format!("{k} must be an absolute HTTPS URL"))?;
        ensure!(
            u.scheme() == "https"
                && u.username().is_empty()
                && u.password().is_none()
                && u.query().is_none()
                && u.fragment().is_none(),
            "{k} must use HTTPS without credentials, query or fragment"
        );
        Ok(u)
    };
    secure("OIDC_ISSUER")?;
    let redirect = secure("OIDC_REDIRECT_URI")?;
    ensure!(
        redirect.path() == "/auth/oidc/callback",
        "OIDC_REDIRECT_URI must end in /auth/oidc/callback"
    );
    c.origin = redirect.origin().ascii_serialization();
    if !get("OIDC_POST_LOGOUT_REDIRECT_URI").is_empty() {
        ensure!(
            secure("OIDC_POST_LOGOUT_REDIRECT_URI")?.origin() == redirect.origin(),
            "logout URL must use the application origin"
        );
    }
    ensure!(
        !get("OIDC_CLIENT_ID").trim().is_empty(),
        "OIDC_CLIENT_ID required"
    );
    let mut secret = get("OIDC_CLIENT_SECRET");
    let file = get("OIDC_CLIENT_SECRET_FILE");
    if !file.is_empty() {
        ensure!(secret.is_empty(), "set only one OIDC client secret source");
        secret = std::fs::read_to_string(file)
            .context("could not read OIDC_CLIENT_SECRET_FILE")?
            .trim_end()
            .to_owned();
    }
    ensure!(
        !secret.trim().is_empty(),
        "set OIDC_CLIENT_SECRET or OIDC_CLIENT_SECRET_FILE"
    );
    let scopes = value("OIDC_SCOPES", "openid profile email");
    ensure!(
        scopes.split_ascii_whitespace().any(|s| s == "openid"),
        "OIDC_SCOPES requires openid"
    );
    let list = |k: &str| -> Result<Vec<String>> {
        let s = get(k);
        if s.is_empty() {
            return Ok(vec![]);
        }
        s.split(',')
            .map(|g| {
                ensure!(!g.trim().is_empty(), "empty group in {k}");
                Ok(g.trim().to_string())
            })
            .collect()
    };
    c.allowed = list("OIDC_ALLOWED_GROUPS")?;
    c.admins = list("OIDC_ADMIN_GROUPS")?;
    c.name = value("OIDC_PROVIDER_NAME", "Single Sign-On");
    c.provision = boolean("OIDC_AUTO_PROVISION")?;
    c.auto = boolean("OIDC_AUTO_REDIRECT")? && c.mode == "oidc";
    c.binary = std::env::current_exe()?.with_file_name("oidc-client");
    c.input = json!({
        "issuer":get("OIDC_ISSUER"),
        "client":get("OIDC_CLIENT_ID"),
        "secret":secret,
        "redirect":redirect.as_str(),
        "scopes":scopes,
        "claim":value("OIDC_GROUPS_CLAIM","groups"),
        "groups_required":!c.allowed.is_empty() || !c.admins.is_empty(),
        "logout":get("OIDC_POST_LOGOUT_REDIRECT_URI")
    });
    Ok(c)
}

pub fn configure() -> Result<()> {
    if CONFIG.get().is_none() {
        let invalid = std::cell::RefCell::new(None);
        let c = parse(|k| match std::env::var(k) {
            Ok(v) => v,
            Err(std::env::VarError::NotPresent) => String::new(),
            Err(_) => {
                invalid.replace(Some(k.to_owned()));
                String::new()
            }
        })?;
        if let Some(key) = invalid.into_inner() {
            anyhow::bail!("{key} must be UTF-8")
        }
        ensure!(
            c.mode == "local" || c.binary.is_file(),
            "build oidc-client next to the application binary before enabling SSO"
        );
        let _ = CONFIG.set(c);
    }
    Ok(())
}
pub fn initialize(db: &Connection) -> Result<()> {
    configure()?;
    migrate(db, cfg())
}

fn migrate(db: &Connection, c: &Config) -> Result<()> {
    let tx = db.unchecked_transaction()?;
    tx.execute_batch("CREATE TABLE IF NOT EXISTS external_identities(
 id INTEGER PRIMARY KEY,user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
 issuer TEXT NOT NULL,subject TEXT NOT NULL,created_at INTEGER NOT NULL DEFAULT(unixepoch()),
 updated_at INTEGER NOT NULL DEFAULT(unixepoch()),last_login_at INTEGER NOT NULL DEFAULT(unixepoch()),
 UNIQUE(issuer,subject), UNIQUE(user_id,issuer));
 CREATE TABLE IF NOT EXISTS disabled_accounts(user_id INTEGER PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE);
 CREATE TRIGGER IF NOT EXISTS suspend_account AFTER INSERT ON disabled_accounts BEGIN
 DELETE FROM sessions WHERE user_id=NEW.user_id; END;
 CREATE TRIGGER IF NOT EXISTS reject_suspended_session BEFORE INSERT ON sessions
 WHEN EXISTS(SELECT 1 FROM disabled_accounts WHERE user_id=NEW.user_id)
 BEGIN SELECT RAISE(ABORT,'account disabled'); END;
 CREATE TRIGGER IF NOT EXISTS revoke_external_session BEFORE DELETE ON external_identities BEGIN
 DELETE FROM sessions WHERE token_hash IN (SELECT token FROM session_auth WHERE external_id=OLD.id); END;
 CREATE TABLE IF NOT EXISTS api_sessions(token_hash TEXT PRIMARY KEY REFERENCES sessions(token_hash) ON DELETE CASCADE);
 CREATE TABLE IF NOT EXISTS session_auth(
 token PRIMARY KEY REFERENCES sessions(token_hash) ON DELETE CASCADE,
 started INTEGER NOT NULL DEFAULT(unixepoch()), external_id INTEGER REFERENCES external_identities(id) ON DELETE CASCADE,
 derived_admin INTEGER NOT NULL DEFAULT 0, policy TEXT);
 CREATE TRIGGER IF NOT EXISTS session_started AFTER INSERT ON sessions BEGIN
 INSERT INTO session_auth(token) VALUES(NEW.token_hash); END;
 CREATE VIEW IF NOT EXISTS active_oidc_admins AS SELECT s.user_id FROM sessions s JOIN session_auth a ON s.token_hash=a.token WHERE a.derived_admin=1 AND s.expires_at>unixepoch();")?;
    // A policy change cannot leave a stale privileged browser session behind.
    tx.execute("DELETE FROM sessions WHERE token_hash IN (SELECT token FROM session_auth WHERE external_id IS NOT NULL AND policy IS NOT ?1)",[policy(c)])?;
    if c.mode == "oidc" {
        tx.execute("DELETE FROM sessions WHERE token_hash NOT IN (SELECT token_hash FROM api_sessions) AND NOT EXISTS(SELECT 1 FROM session_auth WHERE token=sessions.token_hash AND external_id IS NOT NULL)",[])?;
    }
    tx.commit()?;
    Ok(())
}
fn policy(c: &Config) -> String {
    json!([
        c.mode,
        c.input["issuer"],
        c.input["client"],
        c.input["claim"],
        c.allowed,
        c.admins,
        c.ttl
    ])
    .to_string()
}
fn random() -> String {
    {
        use rand::RngCore;
        let mut b = [0u8; 32];
        rand::rngs::OsRng.fill_bytes(&mut b);
        hex::encode(b)
    }
}
fn digest(token: &str) -> String {
    use sha2::Digest;
    hex::encode(sha2::Sha256::digest(token.as_bytes()))
}
fn db(cx: &Cx) -> Result<std::sync::MutexGuard<'_, Connection>> {
    topcoat::context::app_context::<crate::core::App>(cx).conn()
}

fn role(c: &Config, groups: &Value) -> Result<bool> {
    if c.allowed.is_empty() && c.admins.is_empty() {
        return Ok(false);
    }
    let groups = groups.as_array().context("groups required")?;
    ensure!(
        groups
            .iter()
            .all(|g| g.as_str().is_some_and(|s| !s.trim().is_empty()))
    );
    let member = |list: &[String]| list.iter().any(|g| groups.iter().any(|v| v == g));
    ensure!(c.allowed.is_empty() || member(&c.allowed));
    Ok(member(&c.admins))
}
fn recent(db: &Connection, token: &str) -> Result<i64> {
    Ok(db.query_row("SELECT s.user_id FROM sessions s JOIN session_auth a ON a.token=s.token_hash WHERE a.token=?1 AND a.started>unixepoch()-300 AND a.external_id IS NULL AND s.token_hash NOT IN (SELECT token_hash FROM api_sessions) AND s.expires_at>unixepoch()",[digest(token)],|r|r.get(0))?)
}
fn account(
    db: &Connection,
    c: &Config,
    identity: &Value,
    previous: &str,
    link: Option<i64>,
    password: &str,
) -> Result<String> {
    let subject = identity["sub"].as_str().context("subject required")?;
    ensure!(!subject.is_empty() && subject.len() <= 255);
    let issuer = c.input["issuer"].as_str().context("issuer")?;
    let tx = db.unchecked_transaction()?;
    let known = tx
        .query_row(
            "SELECT user_id FROM external_identities WHERE issuer=?1 AND subject=?2",
            params![issuer, subject],
            |r| r.get::<_, i64>(0),
        )
        .optional()?;
    // Invalidate previous grants even when the new login is denied.
    if let Some(id) = known {
        tx.execute("DELETE FROM sessions WHERE user_id=?1 AND token_hash IN(SELECT token FROM session_auth WHERE external_id IS NOT NULL)",[id])?;
    }
    let Ok(admin) = role(c, &identity["groups"]) else {
        tx.commit()?;
        anyhow::bail!("access denied")
    };
    let uid = if let Some(id) = link {
        ensure!(known.is_none() && c.mode == "hybrid" && recent(&tx, previous)? == id);
        id
    } else if let Some(id) = known {
        id
    } else {
        ensure!(c.provision);
        let base: String = identity["username"]
            .as_str()
            .unwrap_or("")
            .chars()
            .filter(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.'))
            .take(45)
            .collect();
        let mut name = if base.is_empty() {
            format!("user-{}", &random()[..16])
        } else {
            base.clone()
        };
        while tx.execute(
            "INSERT INTO users(username,password_hash,is_admin) VALUES(?1,?2,0) ON CONFLICT(username) DO NOTHING",
            params![name,password],
        )? == 0 {
            name=format!("{base}-{}",&random()[..16]);
        }
        tx.last_insert_rowid()
    };
    let external: i64 = tx.query_row(
        "INSERT INTO external_identities(user_id,issuer,subject) VALUES(?1,?2,?3)
         ON CONFLICT(issuer,subject) DO UPDATE SET updated_at=unixepoch(),last_login_at=unixepoch()
         RETURNING id",
        params![uid, issuer, subject],
        |r| r.get(0),
    )?;
    let token = random();
    tx.execute(
        "DELETE FROM sessions WHERE token_hash=?1 OR expires_at<=unixepoch()",
        [digest(previous)],
    )?;
    tx.execute(
        "INSERT INTO sessions(token_hash,user_id,expires_at) VALUES(?1,?2,unixepoch()+?3)",
        params![digest(&token), uid, c.ttl],
    )?;
    ensure!(
        tx.execute(
            "UPDATE session_auth SET external_id=?1,derived_admin=?2,policy=?3 WHERE token=?4",
            params![external, admin, policy(c), digest(&token)]
        )? == 1
    );
    tx.commit()?;
    Ok(token)
}

static WORKERS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(6);
async fn provider_request(action: Value) -> Result<Value> {
    let permit = WORKERS.try_acquire()?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let mut input = cfg().input.clone();
        input["action"] = action;
        let mut child = Command::new(&cfg().binary)
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let write = serde_json::to_writer(child.stdin.take().context("pipe")?, &input);
        let result = child.wait_with_output()?;
        write?;
        ensure!(result.status.success());
        Ok(serde_json::from_slice(&result.stdout)?)
    })
    .await?
}

struct Flow {
    started: Instant,
    request: Value,
    destination: String,
    link: Option<i64>,
    identity: Option<Value>,
}
static FLOWS: LazyLock<Mutex<HashMap<String, Flow>>> = LazyLock::new(Default::default);
fn save(flow: Flow) -> Result<String> {
    let mut flows = FLOWS.lock().unwrap();
    flows.retain(|_, f| f.started.elapsed().as_secs() < 300);
    ensure!(flows.len() < 1024);
    let id = random();
    flows.insert(id.clone(), flow);
    Ok(id)
}
fn consume(browser: &str, state: Option<&str>) -> Result<Flow> {
    let flow = FLOWS.lock().unwrap().remove(browser).context("expired")?;
    ensure!(flow.started.elapsed().as_secs() < 300);
    match state {
        Some(s) => ensure!(!s.is_empty() && flow.identity.is_none() && flow.request["state"] == s),
        None => ensure!(flow.identity.is_some()),
    }
    Ok(flow)
}
fn safe(path: &str) -> &str {
    if path.starts_with('/')
        && !path.starts_with("//")
        && !path.contains(['\\', '#'])
        && path.bytes().all(|b| b.is_ascii_graphic())
        && !path
            .split('?')
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase()
            .replace("%2e", ".")
            .split('/')
            .any(|p| matches!(p, "." | ".."))
        && !path.starts_with("/auth/")
        && !path.starts_with("/login")
        && !path.starts_with("/setup")
    {
        path
    } else {
        "/"
    }
}
fn param(cx: &Cx, key: &str) -> Option<String> {
    let mut values = form_urlencoded::parse(uri(cx).query()?.as_bytes()).filter(|(k, _)| k == key);
    let result = values.next()?.1.into_owned();
    values.next().is_none().then_some(result)
}
fn destination(cx: &Cx) -> String {
    safe(&param(cx, "return_to").unwrap_or_default()).to_string()
}
fn with_return(route: &str, path: &str) -> String {
    let path = safe(path);
    if path == "/" {
        return route.to_owned();
    }
    format!(
        "{route}?{}",
        form_urlencoded::Serializer::new(String::new())
            .append_pair("return_to", path)
            .finish()
    )
}
pub fn login_url(path: &str) -> String {
    if enabled() {
        with_return("/login", path)
    } else {
        "/login".into()
    }
}
pub fn start_url(cx: &Cx) -> String {
    with_return("/auth/oidc/login", &destination(cx))
}
pub fn auto(cx: &Cx) -> bool {
    cfg().auto && cookie(cx, FLOW).is_empty() && param(cx, "manual").is_none()
}
fn cookie<'a>(cx: &'a Cx, name: &str) -> &'a str {
    headers(cx)
        .get_all("cookie")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|p| p.trim().split_once('='))
        .find(|(k, _)| *k == name)
        .map_or("", |(_, v)| v)
}
pub(crate) fn origin_ok(cx: &Cx) -> bool {
    let Some(origin) = headers(cx).get("origin").and_then(|v| v.to_str().ok()) else {
        return false;
    };
    if enabled() {
        return origin == cfg().origin;
    }
    headers(cx)
        .get("host")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|h| origin == format!("https://{h}") || origin == format!("http://{h}"))
}
fn html(status: u16, body: &str) -> Response {
    Response::builder().status(status).header("content-type","text/html; charset=utf-8").header("cache-control","no-store").header("referrer-policy","no-referrer").body(Body::from(format!(r#"<!doctype html><html lang="en"><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1"><title>Sign in</title><link rel="stylesheet" href="/assets/graphite.css" /><link rel="stylesheet" href="/assets/site.css" /><main class="shell main-content"><section class="panel auth-panel stack">{body}</section></main></html>"#))).unwrap()
}
fn denied() -> Response {
    html(
        403,
        r#"<h1>Access denied</h1><p>Ask your administrator to check your group membership and account link. To link, sign in locally again and open Account settings within five minutes.</p><a class="button" href="/login?manual=1">Retry sign-in</a>"#,
    )
}
fn failed() -> Response {
    html(
        400,
        r#"<h1>Sign-in failed</h1><p>The request expired, was cancelled or could not be verified. Check the provider and try again.</p><a class="button" href="/login?manual=1">Retry sign-in</a>"#,
    )
}
fn redirect(url: &str, name: &str, value: &str, age: i64) -> Response {
    Response::builder()
        .status(303)
        .header("location", url)
        .header("cache-control", "no-store")
        .header("referrer-policy", "no-referrer")
        .header(
            "set-cookie",
            format!(
                "{name}={value}; Path=/; HttpOnly; SameSite=Lax; Max-Age={age}{}",
                if enabled() { "; Secure" } else { "" }
            ),
        )
        .body(Body::from(""))
        .unwrap_or_else(|_| failed())
}
fn json_response(status: u16, value: Value) -> Response {
    Response::builder()
        .status(status)
        .header("content-type", "application/json")
        .header("cache-control", "no-store")
        .body(Body::from(value.to_string()))
        .unwrap()
}

#[route(GET "/api/auth/config")]
async fn capabilities(_cx: &Cx) -> topcoat::Result<Response> {
    Ok(json_response(
        200,
        json!({"mode":cfg().mode,"local":!only(),"oidc":enabled(),"provider_name":provider(),"auto_redirect":cfg().auto}),
    ))
}
#[route(GET "/api/auth/me")]
async fn me(cx: &Cx) -> topcoat::Result<Response> {
    let token = headers(cx)
        .get("authorization")
        .map(|h| {
            h.to_str()
                .ok()
                .and_then(|s| s.strip_prefix("Bearer "))
                .unwrap_or("")
        })
        .unwrap_or_else(|| cookie(cx, COOKIE));
    let user=db(cx).and_then(|db|{
        Ok(db.query_row(
            "SELECT u.id,u.username,u.is_admin,coalesce(a.derived_admin,0),a.external_id IS NOT NULL FROM users u JOIN sessions s ON s.user_id=u.id LEFT JOIN session_auth a ON s.token_hash=a.token WHERE s.token_hash=?1 AND s.expires_at>unixepoch() AND (?2 OR s.token_hash NOT IN (SELECT token_hash FROM api_sessions))",params![digest(token),headers(cx).contains_key("authorization")],|r|{
                let local=r.get::<_,bool>(2)?;
                let derived=r.get::<_,bool>(3)?;
                Ok(json!({
                    "id":r.get::<_,i64>(0)?,
                    "username":r.get::<_,String>(1)?,
                    "admin":local||derived,
                    "oidc_admin":derived,
                    "oidc":r.get::<_,bool>(4)?
                }))
            }
        )?)
    });
    Ok(match user {
        Ok(u) => json_response(200, u),
        Err(_) => json_response(401, json!({"error":"unauthorized"})),
    })
}
pub fn linked(cx: &Cx) -> bool {
    enabled() && db(cx).and_then(|db|Ok(db.query_row("SELECT EXISTS(SELECT 1 FROM external_identities e JOIN sessions s ON s.user_id=e.user_id WHERE s.token_hash=?1 AND e.issuer=?2 AND s.expires_at>unixepoch())",params![digest(cookie(cx,COOKIE)),cfg().input["issuer"].as_str()],|r|r.get(0))?)).unwrap_or(false)
}
#[route(GET "/auth/oidc/login")]
async fn start(cx: &Cx) -> topcoat::Result<Response> {
    if !enabled() {
        return Ok(html(404, "SSO disabled"));
    }
    let link = if param(cx, "link").as_deref() == Some("1") {
        let Ok(id) = db(cx).and_then(|db| recent(&db, cookie(cx, COOKIE))) else {
            return Ok(denied());
        };
        if only() {
            return Ok(denied());
        }
        Some(id)
    } else {
        None
    };
    let Ok(request) = provider_request(json!("start")).await else {
        return Ok(failed());
    };
    let url = request["url"].as_str().unwrap_or_default().to_owned();
    let Ok(id) = save(Flow {
        started: Instant::now(),
        request,
        destination: destination(cx),
        link,
        identity: None,
    }) else {
        return Ok(failed());
    };
    Ok(redirect(&url, FLOW, &id, 300))
}

async fn finish(cx: &Cx, flow: Flow, identity: Value) -> Response {
    let previous = cookie(cx, COOKIE);
    // Use an unguessable discarded password for new SSO users. Existing password
    // verification, including its timing and error handling, stays unchanged.
    let hash = if cfg().provision && flow.link.is_none() && role(cfg(), &identity["groups"]).is_ok()
    {
        let Ok(Ok(hash)) = tokio::task::spawn_blocking(|| {
            use argon2::{
                Argon2,
                password_hash::{PasswordHasher, SaltString},
            };
            let salt = SaltString::encode_b64(&random().as_bytes()[..16])?;
            Argon2::default()
                .hash_password(random().as_bytes(), &salt)
                .map(|h| h.to_string())
        })
        .await
        else {
            return failed();
        };
        hash
    } else {
        String::new()
    };
    match db(cx).and_then(|db| account(&db, cfg(), &identity, previous, flow.link, &hash)) {
        Ok(token) => redirect(&flow.destination, COOKIE, &token, ttl()),
        Err(_) => denied(),
    }
}
#[route(GET "/auth/oidc/callback")]
async fn callback(cx: &Cx) -> topcoat::Result<Response> {
    if !enabled() {
        return Ok(html(404, "SSO disabled"));
    }
    let Some(state) = param(cx, "state") else {
        return Ok(failed());
    };
    let Ok(mut flow) = consume(cookie(cx, FLOW), Some(&state)) else {
        return Ok(failed());
    };
    let Some(code) = param(cx, "code") else {
        return Ok(failed());
    };
    if param(cx, "iss").is_some_and(|iss| cfg().input["issuer"] != iss)
        || param(cx, "error").is_some()
    {
        return Ok(failed());
    }
    let Ok(identity) = provider_request(
        json!({"code":code,"nonce":flow.request["nonce"],"verifier":flow.request["verifier"]}),
    )
    .await
    else {
        return Ok(failed());
    };
    if flow.link.is_some() {
        let Some(sub) = identity["sub"].as_str() else {
            return Ok(failed());
        };
        let escaped = sub
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        let mut page = html(
            200,
            &format!(
                r#"<h1>Link this identity?</h1><p>Confirm that provider account <bdi>{escaped}</bdi> belongs to you. It will be able to sign in to your current account.</p><form action="/auth/oidc/link" method="post"><button class="button button-primary">Confirm link</button></form><a href="/settings">Cancel</a>"#
            ),
        );
        flow.identity = Some(identity);
        flow.destination = "/settings".into();
        let Ok(id) = save(flow) else {
            return Ok(failed());
        };
        page.headers_mut().insert(
            "set-cookie",
            format!("{FLOW}={id}; Path=/; HttpOnly; Secure; SameSite=Lax; Max-Age=300")
                .parse()
                .unwrap(),
        );
        return Ok(page);
    }
    Ok(finish(cx, flow, identity).await)
}
#[route(POST "/auth/oidc/link")]
async fn confirm(cx: &Cx) -> topcoat::Result<Response> {
    if !origin_ok(cx) || !enabled() || only() {
        return Ok(denied());
    }
    let Ok(mut flow) = consume(cookie(cx, FLOW), None) else {
        return Ok(failed());
    };
    let Some(identity) = flow.identity.take() else {
        return Ok(failed());
    };
    Ok(finish(cx, flow, identity).await)
}
#[route(POST "/auth/logout")]
async fn logout(cx: &Cx) -> topcoat::Result<Response> {
    if !origin_ok(cx) {
        return Ok(json_response(403, json!({"error":"forbidden"})));
    }
    FLOWS.lock().unwrap().remove(cookie(cx, FLOW));
    let token = digest(cookie(cx, COOKIE));
    let result = db(cx).and_then(|db| {
        let external: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM session_auth WHERE token=?1 AND external_id IS NOT NULL)",
            [&token],
            |r| r.get(0),
        )?;
        db.execute("DELETE FROM sessions WHERE token_hash=?1", [&token])?;
        Ok(external)
    });
    let Ok(external) = result else {
        return Ok(json_response(500, json!({"error":"logout failed"})));
    };
    let mut response = redirect("/login?manual=1", COOKIE, "", 0);
    if external
        && enabled()
        && cfg().input["logout"] != ""
        && let Ok(output) = provider_request(json!("logout")).await
        && let Some(url) = output["url"].as_str()
    {
        // Leave the same-origin form submission before navigating to the
        // provider. Browsers can enforce form-action on POST redirects.
        let escaped = url
            .replace('&', "&amp;")
            .replace('"', "&quot;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        let mut page = html(
            200,
            &format!(
                r#"<h1>Signed out</h1><a class="button" href="{escaped}">Continue to provider logout</a>"#
            ),
        );
        if let Ok(refresh) = format!("0; url={url}").parse() {
            page.headers_mut().insert("refresh", refresh);
        }
        page.headers_mut()
            .insert("set-cookie", response.headers()["set-cookie"].clone());
        response = page;
    }
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;
    pub(super) fn config() -> Config {
        parse(|k| {
            match k {
                "AUTH_MODE" => "hybrid",
                "OIDC_ISSUER" => "https://auth.test",
                "OIDC_REDIRECT_URI" => "https://app.test/auth/oidc/callback",
                "OIDC_CLIENT_ID" => "test",
                "OIDC_CLIENT_SECRET" => "fake",
                "OIDC_ALLOWED_GROUPS" => "member, admin",
                "OIDC_ADMIN_GROUPS" => "admin",
                _ => "",
            }
            .into()
        })
        .unwrap()
    }
    #[test]
    fn settings_and_destinations_fail_closed() {
        assert_eq!(parse(|_| String::new()).unwrap().mode, "local");
        assert!(
            parse(|k| if k == "AUTH_MODE" {
                "oidc".into()
            } else {
                String::new()
            })
            .is_err()
        );
        for path in [
            "https://evil.test",
            "//evil.test",
            "/\\evil.test",
            "/\n/evil.test",
            "/auth/oidc/login",
            "/login",
        ] {
            assert_eq!(safe(path), "/")
        }
        assert_eq!(safe("/settings?tab=1"), "/settings?tab=1");
        let c = config();
        for groups in [
            json!(null),
            json!("admin"),
            json!(["admin", 5]),
            json!(["other"]),
        ] {
            assert!(role(&c, &groups).is_err())
        }
    }
    #[test]
    fn browser_bound_state_is_single_use() {
        let make = || {
            save(Flow {
                started: Instant::now(),
                request: json!({"state":"correct"}),
                link: None,
                destination: "/".to_owned(),
                identity: None,
            })
            .unwrap()
        };
        let id = make();
        assert!(consume("other", Some("correct")).is_err());
        assert!(consume(&make(), Some("incorrect")).is_err());
        assert!(consume(&id, Some("correct")).is_ok());
        assert!(consume(&id, Some("correct")).is_err());
    }
    #[test]
    fn migration_linking_provisioning_and_revocation() -> Result<()> {
        let db = Connection::open_in_memory()?;
        db.execute_batch("PRAGMA foreign_keys=ON;CREATE TABLE users(id INTEGER PRIMARY KEY,username TEXT UNIQUE COLLATE NOCASE,is_admin INTEGER,password_hash TEXT);CREATE TABLE sessions(token_hash PRIMARY KEY,user_id INTEGER REFERENCES users(id) ON DELETE CASCADE,expires_at INTEGER);INSERT INTO users VALUES(12,'alex',1,'local');")?;
        let mut c = config();
        migrate(&db, &c)?;
        migrate(&db, &c)?;
        db.execute(
            "INSERT INTO sessions VALUES(?1,12,unixepoch()+600)",
            [digest("local")],
        )?;
        let login = |c: &Config, subject: &str, group: &str, link| {
            account(
                &db,
                c,
                &json!({"sub":subject,"username":"alex","email":"alex@test","groups":[group]}),
                "local",
                link,
                "random",
            )
        };
        assert!(login(&c, "one", "member", None).is_err());
        assert!(login(&c, "one", "member", Some(99)).is_err());
        let token = login(&c, "one", "member", Some(12))?;
        assert!(recent(&db, "local").is_err());
        assert_eq!(
            db.query_row(
                "SELECT user_id FROM sessions WHERE token_hash=?1",
                [digest(&token)],
                |r| r.get::<_, i64>(0)
            )?,
            12
        );
        c.provision = true;
        assert!(login(&c, "two", "other", None).is_err());
        let admin = login(&c, "two", "admin", None)?;
        let count = |sql: &str| db.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap();
        assert_eq!(count("SELECT count(*) FROM users"), 2);
        assert_eq!(count("SELECT count(*) FROM users WHERE is_admin"), 1);
        assert_eq!(count("SELECT count(*) FROM active_oidc_admins"), 1);
        login(&c, "two", "member", None)?;
        assert_eq!(count("SELECT count(*) FROM active_oidc_admins"), 0);
        assert!(!db.query_row(
            "SELECT EXISTS(SELECT 1 FROM sessions WHERE token_hash=?1)",
            [digest(&admin)],
            |r| r.get::<_, bool>(0)
        )?);
        assert!(login(&c, "two", "other", None).is_err());
        assert_eq!(count("SELECT count(*) FROM sessions"), 1);
        db.execute("INSERT INTO disabled_accounts VALUES(12)", [])?;
        assert!(login(&c, "one", "admin", None).is_err());
        assert_eq!(count("SELECT count(*) FROM sessions"), 0);
        db.execute("DELETE FROM disabled_accounts", [])?;
        login(&c, "one", "member", None)?;
        c.mode = "local".into();
        migrate(&db, &c)?;
        assert_eq!(count("SELECT count(*) FROM sessions"), 0);
        assert_eq!(count("SELECT count(*) FROM external_identities"), 2);
        db.execute(
            "INSERT INTO sessions VALUES(?1,12,unixepoch()+600)",
            [digest("api")],
        )?;
        db.execute("INSERT INTO api_sessions VALUES(?1)", [digest("api")])?;
        db.execute(
            "INSERT INTO sessions VALUES(?1,12,unixepoch()+600)",
            [digest("browser")],
        )?;
        c.mode = "oidc".into();
        migrate(&db, &c)?;
        assert_eq!(count("SELECT count(*) FROM sessions"), 1);
        assert!(recent(&db, "api").is_err());
        assert!(recent(&db, "browser").is_err());
        Ok(())
    }
}

#[cfg(all(test, unix))]
#[tokio::test]
async fn browser_roundtrip() {
    use std::os::unix::fs::PermissionsExt;
    // Isolate the process-wide startup configuration from the local-mode suite.
    if std::env::var_os("TEST_SSO_CHILD").is_none() {
        assert!(
            Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "sso::browser_roundtrip", "--nocapture"])
                .env("TEST_SSO_CHILD", "1")
                .status()
                .unwrap()
                .success()
        );
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let mut c = tests::config();
    c.mode = "oidc".into();
    c.origin = "https://localhost".into();
    c.provision = true;
    c.binary = dir.path().join("mock");
    std::fs::write(&c.binary,r#"#!/bin/sh
read -r input
case "$input" in
 *'"action":"start"'*) echo '{"url":"https://auth.test/start","state":"opaque","verifier":"random","nonce":"challenge"}';;
 *'"code":"ok"'*) echo '{"sub":"one","username":"member","groups":["admin"]}';;
 *) exit 1;;
esac
"#).unwrap();
    std::fs::set_permissions(&c.binary, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(CONFIG.set(c).is_ok());
    let router = crate::web::router(crate::core::App::open(&dir.path().join("test.db")).unwrap());
    let request = async |method: &str, path: &str, cookie: &str, origin: &str| {
        let response = router
            .handle(
                topcoat::router::request::Request::builder()
                    .uri(path)
                    .method(method)
                    .header("host", "localhost")
                    .header("origin", origin)
                    .header("cookie", cookie)
                    .header("x-forwarded-proto", "http")
                    .body(Body::from(""))
                    .unwrap(),
            )
            .await;
        let status = response.status().as_u16();
        let head = response
            .headers()
            .iter()
            .map(|(k, v)| format!("{k}: {}\n", v.to_str().unwrap()))
            .collect::<String>();
        let bytes = topcoat::router::to_bytes(response.into_body(), 1024 * 1024)
            .await
            .unwrap();
        (status, head, String::from_utf8_lossy(&bytes).into_owned())
    };
    let get =
        async |path: &str, cookie: &str| request("GET", path, cookie, "https://localhost").await;
    let read_cookie = |headers: &str| {
        headers
            .lines()
            .find_map(|line| line.strip_prefix("set-cookie: "))
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_owned()
    };
    let (status, _, body) = get("/api/auth/config", "").await;
    assert_eq!(status, 200);
    assert!(!body.contains("fake"));
    assert_eq!(get("/api/auth/me", "").await.0, 401);
    let (_, _, page) = get("/login", "").await;
    assert!(
        page.contains("Sign in with") && !page.contains("type=\"password\""),
        "{page}"
    );
    let (status, headers, _) = get("/auth/oidc/login?return_to=%2Fsettings", "").await;
    assert_eq!(status, 303, "{headers}");
    assert!(headers.contains("Secure") && headers.contains("HttpOnly"));
    let flow = read_cookie(&headers);
    let return_uri = "/auth/oidc/callback?code=ok&state=opaque";
    assert_eq!(get(return_uri, "").await.0, 400);
    let (status, headers, body) = get(return_uri, &flow).await;
    assert_eq!(status, 303, "{body}");
    assert!(headers.contains("location: /settings"));
    assert_eq!(get(return_uri, &flow).await.0, 400);
    let session = read_cookie(&headers);
    assert!(
        get("/api/auth/me", &session)
            .await
            .2
            .contains("\"oidc_admin\":true")
    );
    assert_eq!(get("/settings", &session).await.0, 200);
    assert_eq!(
        request("POST", "/auth/logout", &session, "https://wrong.test")
            .await
            .0,
        403
    );
    assert_eq!(
        request("POST", "/auth/logout", &session, "https://localhost")
            .await
            .0,
        303
    );
    assert_eq!(get("/api/auth/me", &session).await.0, 401);
    std::fs::remove_file(dir.path().join("mock")).unwrap();
    assert_eq!(get("/auth/oidc/login", "").await.0, 400);
}
