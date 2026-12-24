// SPDX-FileCopyrightText: 2026 Axolotl Team
// SPDX-License-Identifier: GPL-3.0-only

//! Public-client ChatGPT authorization. Credentials stay in native keyring storage.
use crate::util::oauth_credentials::{self, Store};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    sync::Mutex,
    task::JoinHandle,
};
use url::Url;
use uuid::Uuid;

const AUTH: &str = "https://auth.openai.com";
const TOKEN: &str = "https://auth.openai.com/api/accounts/oauth/token";
const RESOURCE: &str = "https://api.openai.com/v1";
const PLAN: &str = "chatgpt.tokens.use.direct";
static ACCOUNT: Mutex<()> = Mutex::const_new(());
static FLOW: Mutex<Option<Pending>> = Mutex::const_new(None);

fn failure(message: &str) -> crate::Error {
    super::input_error(message.to_string())
}
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
fn random() -> String {
    let mut bytes = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}
async fn client() -> crate::Result<reqwest::Client> {
    let state = crate::State::get().await?;
    let proxy = state.proxy_config().await?;
    proxy
        .apply(
            crate::util::http::client_builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(30)),
        )?
        .build()
        .map_err(|_| failure("Could not initialize ChatGPT connection"))
}

struct Credentials;
impl Store for Credentials {
    fn read(&self, name: &str) -> crate::Result<Option<String>> {
        let entry = entry(name)?;
        match entry.get_password() {
            Ok(value) => Ok(Some(value)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(_) => Err(failure(
                "Could not read ChatGPT credentials from the system credential store",
            )),
        }
    }
    fn write(&self, name: &str, value: Option<&str>) -> crate::Result<()> {
        let entry = entry(name)?;
        match value {
            Some(value) => entry
                .set_password(value)
                .map_err(|_| failure("Could not save ChatGPT credentials")),
            None => match entry.delete_credential() {
                Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
                Err(_) => Err(failure("Could not remove ChatGPT credentials")),
            },
        }
    }
}
fn entry(name: &str) -> crate::Result<keyring::Entry> {
    keyring::Entry::new(
        &crate::brand::app_data_dir_identifier(crate::brand::BUNDLE_IDENTIFIER),
        &format!("ai-chatgpt:{name}"),
    )
    .map_err(|_| failure("Could not open ChatGPT credential store"))
}
// Share a lease with other launcher processes before rotating refresh tokens.
async fn account_file_lock() -> crate::Result<tokio::fs::File> {
    use fs4::tokio::AsyncFileExt;
    let state = crate::State::get().await?;
    let file = tokio::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(state.directories.config_dir.join(".chatgpt-auth.lock"))
        .await?;
    if !file.try_lock_exclusive()? {
        return Err(failure(
            "Another launcher is updating the ChatGPT connection. Try again shortly.",
        ));
    }
    Ok(file)
}

#[derive(Default, Serialize, Deserialize)]
struct Record {
    host: String,
    client_id: Option<String>,
    subject: Option<String>,
    email: Option<String>,
    access_token: Option<String>,
    refresh_token: Option<String>,
    expires: u64,
    #[serde(default)]
    scopes: Vec<String>,
}
fn load() -> crate::Result<Record> {
    oauth_credentials::read(&Credentials)
        .or_else(|_| oauth_credentials::read(&Credentials))?
        .map(|s| {
            serde_json::from_str(&s)
                .map_err(|_| failure("Stored ChatGPT connection is unreadable"))
        })
        .transpose()
        .map(Option::unwrap_or_default)
}
fn save(record: &Record) -> crate::Result<()> {
    oauth_credentials::write(
        &Credentials,
        Some(&serde_json::to_string(record)?),
    )
}

#[derive(Serialize)]
pub struct AuthBegin {
    pub flow_id: Uuid,
    pub authorization_url: String,
}
#[derive(Serialize)]
pub struct AuthStatus {
    pub connected: bool,
    pub email: Option<String>,
    pub sharing: bool,
}
#[derive(Serialize)]
pub struct AuthPoll {
    pub status: String,
    pub message: Option<String>,
}
struct Pending {
    id: Uuid,
    task: JoinHandle<crate::Result<()>>,
}
pub fn status() -> crate::Result<AuthStatus> {
    let r = load()?;
    let connected = r.access_token.is_some()
        && (r.expires > now() || r.refresh_token.is_some());
    Ok(AuthStatus {
        connected,
        email: r.email,
        sharing: connected && r.scopes.iter().any(|s| s == PLAN),
    })
}
pub fn connected() -> crate::Result<bool> {
    Ok(status()?.sharing)
}

pub async fn begin() -> crate::Result<AuthBegin> {
    let mut flow = FLOW.lock().await;
    if flow
        .as_ref()
        .is_some_and(|pending| !pending.task.is_finished())
    {
        return Err(failure("A ChatGPT sign-in is already in progress"));
    }
    // A closed frontend may leave a completed attempt unpolled.
    *flow = None;
    let _account = ACCOUNT.lock().await;
    let _lease = account_file_lock().await?;
    let mut record = load()?;
    if record.host.is_empty() {
        record.host = format!("urn:uuid:{}", Uuid::new_v4());
        save(&record)?;
    }
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .await
        .map_err(|_| failure("Could not start ChatGPT sign-in callback"))?;
    let redirect = format!(
        "http://127.0.0.1:{}/auth/callback",
        listener
            .local_addr()
            .map_err(|_| failure("Could not read callback address"))?
            .port()
    );
    let state = random();
    let nonce = random();
    let verifier = random();
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let mut url = Url::parse(&format!("{AUTH}/api/accounts/authorize"))?;
    {
        let mut query = url.query_pairs_mut();
        query.append_pair("client_id",record.client_id.as_deref().unwrap_or("dynamic_agent_client"))
            .append_pair("ext_agent_host_id",&record.host).append_pair("response_type","code")
            .append_pair("redirect_uri",&redirect).append_pair("scope","openid profile email offline_access resource.invoke chatgpt.tokens.use.direct")
            .append_pair("resource",RESOURCE).append_pair("state",&state).append_pair("nonce",&nonce)
            .append_pair("code_challenge_method","S256").append_pair("code_challenge",&challenge);
        if record.client_id.is_none() {
            query.append_pair("agent_name_hint", "Axolotl Legacy");
        }
    }
    let id = Uuid::new_v4();
    let task = tokio::spawn(async move {
        tokio::time::timeout(
            Duration::from_secs(300),
            authorize(listener, record, state, nonce, verifier, redirect),
        )
        .await
        .map_err(|_| failure("ChatGPT sign-in timed out. Please try again."))?
    });
    *flow = Some(Pending { id, task });
    Ok(AuthBegin {
        flow_id: id,
        authorization_url: url.to_string(),
    })
}
pub async fn cancel(id: Uuid) -> crate::Result<()> {
    let mut flow = FLOW.lock().await;
    if flow.as_ref().is_some_and(|p| p.id == id) {
        if let Some(p) = flow.take() {
            p.task.abort();
        }
    }
    Ok(())
}
pub async fn poll(id: Uuid) -> crate::Result<AuthPoll> {
    let mut flow = FLOW.lock().await;
    let p = flow
        .as_ref()
        .filter(|p| p.id == id)
        .ok_or_else(|| failure("ChatGPT sign-in attempt no longer exists"))?;
    if !p.task.is_finished() {
        return Ok(AuthPoll {
            status: "pending".into(),
            message: None,
        });
    }
    let p = flow.take().unwrap();
    match p.task.await {
        Ok(Ok(())) => Ok(AuthPoll {
            status: "connected".into(),
            message: None,
        }),
        _ => Ok(AuthPoll {
            status: "failed".into(),
            message: Some(
                "ChatGPT sign-in failed or was declined. Please try again."
                    .into(),
            ),
        }),
    }
}

async fn authorize(
    listener: TcpListener,
    mut record: Record,
    state: String,
    nonce: String,
    verifier: String,
    redirect: String,
) -> crate::Result<()> {
    let (code, issued) = loop {
        let (mut socket, _) = listener
            .accept()
            .await
            .map_err(|_| failure("ChatGPT callback failed"))?;
        let request = tokio::time::timeout(Duration::from_secs(3), async {
            let mut data = Vec::new();
            let mut chunk = [0; 1024];
            while data.len() < 8192 {
                let n = socket.read(&mut chunk).await?;
                if n == 0 {
                    break;
                }
                data.extend_from_slice(&chunk[..n]);
                if data.windows(4).any(|w| w == b"\r\n\r\n") {
                    break;
                }
            }
            Ok::<_, std::io::Error>(data)
        })
        .await;
        let Ok(Ok(data)) = request else { continue };
        let parsed = parse_callback(&data, &state, record.client_id.as_deref());
        let valid = parsed.is_ok();
        let reply = if valid {
            "HTTP/1.1 200 OK\r\nContent-Length: 50\r\nCache-Control: no-store\r\nConnection: close\r\n\r\nAuthorization received. You can close this window."
        } else {
            "HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n"
        };
        let _ = tokio::time::timeout(
            Duration::from_secs(2),
            socket.write_all(reply.as_bytes()),
        )
        .await;
        // A matching denial ends this attempt promptly. Unrelated requests
        // must not cancel a pending login.
        if let Ok(text) = std::str::from_utf8(&data) {
            if let Some(target) = text.split_whitespace().nth(1) {
                if let Ok(url) =
                    Url::parse(&format!("http://127.0.0.1{target}"))
                {
                    let pairs = url
                        .query_pairs()
                        .collect::<std::collections::HashMap<_, _>>();
                    if url.path() == "/auth/callback"
                        && pairs.get("state").map(|s| s.as_ref())
                            == Some(state.as_str())
                        && pairs.contains_key("error")
                    {
                        return Err(failure(
                            "ChatGPT authorization was declined",
                        ));
                    }
                }
            }
        }
        if let Ok(value) = parsed {
            break value;
        }
    };
    // Retain registration even if the one-time code exchange later fails.
    let _guard = ACCOUNT.lock().await;
    let _lease = account_file_lock().await?;
    let current = load()?;
    if current.host != record.host
        || current.client_id != record.client_id
        || current.subject != record.subject
        || current.access_token != record.access_token
        || current.refresh_token != record.refresh_token
        || current.expires != record.expires
    {
        return Err(failure(
            "ChatGPT connection changed during sign-in. Please try again.",
        ));
    }
    record = current;
    record.client_id = Some(issued.clone());
    save(&record)?;
    let tokens = token_request(&[
        ("grant_type", "authorization_code"),
        ("client_id", &issued),
        ("code", &code),
        ("code_verifier", &verifier),
        ("redirect_uri", &redirect),
        ("resource", RESOURCE),
    ])
    .await?;
    let claims =
        verify_identity(
            tokens.get("id_token").and_then(Value::as_str).ok_or_else(
                || failure("ChatGPT did not return an identity token"),
            )?,
            &issued,
            &nonce,
        )
        .await?;
    if record.subject.as_ref().is_some_and(|s| s != &claims.sub) {
        return Err(failure(
            "ChatGPT account does not match the saved connection",
        ));
    }
    record.subject = Some(claims.sub);
    record.email = claims.email;
    update_tokens(&mut record, &tokens, false)?;
    save(&record)
}
fn parse_callback(
    data: &[u8],
    state: &str,
    saved: Option<&str>,
) -> crate::Result<(String, String)> {
    let line = std::str::from_utf8(data)
        .map_err(|_| failure("Invalid callback"))?
        .lines()
        .next()
        .unwrap_or("");
    let mut words = line.split_whitespace();
    if words.next() != Some("GET") {
        return Err(failure("Invalid callback method"));
    }
    let target = words.next().unwrap_or("");
    if !target.starts_with("/auth/callback?") {
        return Err(failure("Invalid callback path"));
    }
    let url = Url::parse(&format!("http://127.0.0.1{target}"))?;
    let mut fields = std::collections::HashMap::new();
    for (key, value) in url.query_pairs() {
        if fields.insert(key.to_string(), value.to_string()).is_some() {
            return Err(failure("Duplicate callback field"));
        }
    }
    if fields.get("state").map(String::as_str) != Some(state)
        || fields.contains_key("error")
    {
        return Err(failure("Authorization declined or invalid state"));
    }
    let issued = fields
        .get("client_id")
        .map(String::as_str)
        .or(saved)
        .ok_or_else(|| failure("Missing issued client ID"))?;
    if issued == "dynamic_agent_client"
        || issued.is_empty()
        || saved.is_some_and(|s| s != issued)
    {
        return Err(failure("Invalid issued client ID"));
    }
    Ok((
        fields
            .get("code")
            .filter(|s| !s.is_empty())
            .ok_or_else(|| failure("Missing authorization code"))?
            .clone(),
        issued.to_string(),
    ))
}
async fn token_request(form: &[(&str, &str)]) -> crate::Result<Value> {
    let response = client()
        .await?
        .post(TOKEN)
        .form(form)
        .send()
        .await
        .map_err(|_| {
            failure("Could not contact ChatGPT authorization service")
        })?;
    if !response.status().is_success() {
        return Err(failure(
            "ChatGPT authorization expired or was rejected. Reconnect your account.",
        ));
    }
    response
        .json()
        .await
        .map_err(|_| failure("Invalid ChatGPT authorization response"))
}
#[derive(Clone, Deserialize)]
struct Identity {
    sub: String,
    email: Option<String>,
    nonce: String,
}
async fn verify_identity(
    token: &str,
    client_id: &str,
    nonce: &str,
) -> crate::Result<Identity> {
    use jsonwebtoken::{
        Algorithm, DecodingKey, Validation, decode, decode_header, jwk::JwkSet,
    };
    let header = decode_header(token)
        .map_err(|_| failure("Invalid ChatGPT identity"))?;
    if header.alg != Algorithm::RS256 {
        return Err(failure("Unsupported ChatGPT identity signature"));
    }
    let discovery: Value = client()
        .await?
        .get(format!("{AUTH}/.well-known/openid-configuration"))
        .send()
        .await
        .map_err(|_| failure("Could not load ChatGPT identity configuration"))?
        .error_for_status()
        .map_err(|_| failure("ChatGPT identity configuration unavailable"))?
        .json()
        .await
        .map_err(|_| failure("Invalid identity configuration"))?;
    let jwks = discovery["jwks_uri"]
        .as_str()
        .ok_or_else(|| failure("Missing ChatGPT identity keys"))?;
    let u = Url::parse(jwks)?;
    if u.scheme() != "https" || u.host_str() != Some("auth.openai.com") {
        return Err(failure("Invalid ChatGPT identity key endpoint"));
    }
    let keys: JwkSet = client()
        .await?
        .get(u)
        .send()
        .await
        .map_err(|_| failure("Could not fetch ChatGPT identity keys"))?
        .error_for_status()
        .map_err(|_| failure("ChatGPT identity keys unavailable"))?
        .json()
        .await
        .map_err(|_| failure("Invalid ChatGPT identity keys"))?;
    let key = keys
        .find(
            header
                .kid
                .as_deref()
                .ok_or_else(|| failure("Missing identity key ID"))?,
        )
        .ok_or_else(|| failure("Unknown ChatGPT identity key"))?;
    let key = DecodingKey::from_jwk(key)
        .map_err(|_| failure("Invalid ChatGPT identity key"))?;
    let mut validation = Validation::new(Algorithm::RS256);
    validation.set_issuer(&[AUTH]);
    validation.set_audience(&[client_id]);
    validation.set_required_spec_claims(&["exp", "iss", "aud", "sub"]);
    let identity = decode::<Identity>(token, &key, &validation)
        .map_err(|_| failure("ChatGPT identity verification failed"))?
        .claims;
    if identity.nonce != nonce || identity.sub.is_empty() {
        return Err(failure("ChatGPT identity did not match this sign-in"));
    }
    Ok(identity)
}
fn update_tokens(
    record: &mut Record,
    tokens: &Value,
    refresh: bool,
) -> crate::Result<()> {
    let access = tokens["access_token"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| failure("Missing ChatGPT access token"))?;
    if tokens["token_type"]
        .as_str()
        .is_none_or(|s| !s.eq_ignore_ascii_case("bearer"))
    {
        return Err(failure("Invalid ChatGPT token type"));
    }
    let expiry = tokens["expires_in"]
        .as_u64()
        .filter(|n| *n > 0)
        .ok_or_else(|| failure("Missing ChatGPT token expiry"))?;
    let scopes = match tokens["scope"].as_str() {
        Some(s) => s.split_whitespace().map(str::to_string).collect(),
        None if refresh => record.scopes.clone(),
        _ => return Err(failure("ChatGPT did not return granted permissions")),
    };
    record.access_token = Some(access.to_string());
    if let Some(token) = tokens["refresh_token"].as_str() {
        record.refresh_token = Some(token.to_string());
    } else if !refresh {
        record.refresh_token = None;
    }
    record.expires = now().saturating_add(expiry);
    record.scopes = scopes;
    Ok(())
}
pub async fn access_token() -> crate::Result<String> {
    let _guard = ACCOUNT.lock().await;
    let _lease = account_file_lock().await?;
    let mut r = load()?;
    if !r.scopes.iter().any(|s| s == PLAN) {
        return Err(failure(
            "Authorize ChatGPT plan usage before making requests",
        ));
    }
    if r.expires <= now() + 60 {
        let tokens = token_request(&[
            ("grant_type", "refresh_token"),
            (
                "client_id",
                r.client_id
                    .as_deref()
                    .ok_or_else(|| failure("Reconnect ChatGPT"))?,
            ),
            (
                "refresh_token",
                r.refresh_token
                    .as_deref()
                    .ok_or_else(|| failure("Reconnect ChatGPT"))?,
            ),
            ("resource", RESOURCE),
        ])
        .await?;
        update_tokens(&mut r, &tokens, true)?;
        save(&r)?;
    }
    if !r.scopes.iter().any(|s| s == PLAN) {
        return Err(failure("ChatGPT plan permission is no longer available"));
    }
    r.access_token
        .ok_or_else(|| failure("Sign in to ChatGPT first"))
}
pub async fn disconnect() -> crate::Result<()> {
    if let Some(p) = FLOW.lock().await.take() {
        p.task.abort();
    }
    let _guard = ACCOUNT.lock().await;
    let _lease = account_file_lock().await?;
    let mut r = load()?;
    let mut revoked = true;
    if let (Some(token), Some(id)) = (&r.refresh_token, &r.client_id) {
        revoked = async {
            let d: Value = client()
                .await?
                .get(format!("{AUTH}/.well-known/openid-configuration"))
                .send()
                .await
                .map_err(|_| failure("Revocation unavailable"))?
                .json()
                .await
                .map_err(|_| failure("Revocation unavailable"))?;
            let url = Url::parse(
                d["revocation_endpoint"]
                    .as_str()
                    .ok_or_else(|| failure("Revocation unavailable"))?,
            )?;
            if url.scheme() != "https"
                || url.host_str() != Some("auth.openai.com")
            {
                return Err(failure("Revocation unavailable"));
            }
            Ok::<_, crate::Error>(
                client()
                    .await?
                    .post(url)
                    .form(&[
                        ("token", token.as_str()),
                        ("token_type_hint", "refresh_token"),
                        ("client_id", id.as_str()),
                    ])
                    .send()
                    .await
                    .map_err(|_| failure("Revocation unavailable"))?
                    .status()
                    == reqwest::StatusCode::OK,
            )
        }
        .await
        .unwrap_or(false);
    }
    r.access_token = None;
    r.refresh_token = None;
    r.scopes.clear();
    r.expires = 0;
    save(&r)?;
    if !revoked {
        return Err(failure(
            "Signed out locally. Remote revocation was not confirmed; disconnect the app in ChatGPT settings.",
        ));
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn callback_is_bound_to_attempt_and_registration() {
        let request=b"GET /auth/callback?code=ok&state=expected&client_id=oaiapp_one HTTP/1.1\r\n\r\n";
        assert!(parse_callback(request, "expected", None).is_ok());
        assert!(parse_callback(request, "wrong", None).is_err());
        assert!(
            parse_callback(request, "expected", Some("oaiapp_other")).is_err()
        );
        assert!(parse_callback(b"GET /auth/callback?code=x&state=s&state=s&client_id=x HTTP/1.1\r\n","s",None).is_err());
    }
    #[test]
    fn identity_login_does_not_enable_plan_usage() {
        let mut r = Record::default();
        update_tokens(&mut r,&serde_json::json!({"access_token":"x","token_type":"Bearer","expires_in":300,"scope":"openid"}),false).unwrap();
        assert!(!r.scopes.iter().any(|s| s == PLAN));
        assert!(update_tokens(&mut r,&serde_json::json!({"access_token":"x","token_type":"unknown","expires_in":300,"scope":PLAN}),false).is_err());
    }
}
