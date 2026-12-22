//! ChatGPT OAuth authentication for Codex API access.
//!
//! Uses the same OAuth flow as OpenAI's Codex CLI to authenticate with
//! a ChatGPT Plus/Pro subscription. Tokens are stored at `~/.linggen/codex_auth.json`.
//!
//! Two flows supported:
//! 1. Browser flow (Authorization Code + PKCE) — opens browser for login.
//! 2. Device code flow — for headless environments.

use anyhow::{Context, Result};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use rand::RngExt;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use tokio::sync::RwLock;
use tracing::{info, warn};

// ---------------------------------------------------------------------------
// Constants (from OpenAI Codex CLI source)
// ---------------------------------------------------------------------------

const AUTH_ISSUER: &str = "https://auth.openai.com";
const CLIENT_ID: &str = "app_EMoamEEZ73f0CkXaXp7hrann";
const CALLBACK_PORT: u16 = 1455;
const SCOPES: &str = "openid profile email offline_access";

/// ChatGPT backend API base URL for subscription-based access.
pub const CHATGPT_API_BASE: &str = "https://chatgpt.com/backend-api/codex";

// Token refresh interval in days.
const TOKEN_REFRESH_INTERVAL_DAYS: i64 = 8;

// ---------------------------------------------------------------------------
// Token storage format
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize, Deserialize, Clone, Default)]
pub struct CodexAuthTokens {
    pub access_token: Option<String>,
    pub refresh_token: Option<String>,
    pub id_token: Option<String>,
    pub account_id: Option<String>,
    pub last_refresh: Option<String>,
}

impl CodexAuthTokens {
    pub fn is_valid(&self) -> bool {
        self.access_token.is_some() && self.refresh_token.is_some()
    }

    /// Check if tokens need refresh (older than TOKEN_REFRESH_INTERVAL_DAYS).
    pub fn needs_refresh(&self) -> bool {
        let Some(ref last) = self.last_refresh else {
            return true;
        };
        let Ok(last_dt) = chrono::DateTime::parse_from_rfc3339(last) else {
            return true;
        };
        let age = chrono::Utc::now().signed_duration_since(last_dt);
        age.num_days() >= TOKEN_REFRESH_INTERVAL_DAYS
    }

    pub fn load(file: &Path) -> Self {
        if !file.exists() {
            return Self::default();
        }
        match std::fs::read_to_string(file) {
            Ok(content) => serde_json::from_str(&content).unwrap_or_default(),
            Err(_) => Self::default(),
        }
    }

    pub fn save(&self, file: &Path) -> Result<()> {
        if let Some(parent) = file.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_string_pretty(self)?;
        // A temp file beside it, created owner-only, then renamed over it: a
        // reader sees the old file or the new one, never a part.
        static SAVES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = SAVES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let tmp = file.with_extension(format!("json.{}.{n}.tmp", std::process::id()));
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let written = options.open(&tmp).and_then(|mut f| {
            use std::io::Write;
            f.write_all(json.as_bytes())?;
            f.sync_all()
        });
        if let Err(e) = written.and_then(|_| std::fs::rename(&tmp, file)) {
            let _ = std::fs::remove_file(&tmp);
            return Err(e.into());
        }
        Ok(())
    }
}

/// Signed in to ChatGPT: the stored tokens are usable.
pub fn chatgpt_signed_in() -> bool {
    CodexAuthTokens::load(&codex_auth_file()).is_valid()
}

/// Default auth file path: `~/.linggen/codex_auth.json`.
pub fn codex_auth_file() -> PathBuf {
    crate::paths::linggen_home().join("codex_auth.json")
}

// ---------------------------------------------------------------------------
// PKCE helpers
// ---------------------------------------------------------------------------

fn generate_code_verifier() -> String {
    let mut rng = rand::rng();
    let bytes: Vec<u8> = (0..64).map(|_| rng.random::<u8>()).collect();
    URL_SAFE_NO_PAD.encode(&bytes)
}

fn generate_code_challenge(verifier: &str) -> String {
    // SHA-256 of the verifier
    let digest = {
        // Use a simple SHA-256 implementation via ring-like approach
        // Since we don't have ring/sha2, compute via openssl command or use a manual approach.
        // Actually, reqwest pulls in rustls which has ring. Let's use base64 + manual sha256.
        // For simplicity, use the sha256 from the system.
        // Actually, let's compute it properly using std.
        // We can use the fact that reqwest's rustls-tls brings in ring.
        // But to keep it simple and dependency-free, let's shell out or use a basic approach.
        // Better approach: use the `Bash` to compute, or inline a minimal sha256.
        // Since this is build-time, let's use a subprocess approach for now.
        let output = std::process::Command::new("sh")
            .arg("-c")
            .arg(format!(
                "printf '%s' '{}' | shasum -a 256 | cut -d' ' -f1",
                verifier
            ))
            .output();
        match output {
            Ok(out) => {
                let hex = String::from_utf8_lossy(&out.stdout).trim().to_string();
                hex_to_bytes(&hex)
            }
            Err(_) => {
                // Fallback: return empty (will fail auth but won't crash)
                vec![]
            }
        }
    };
    URL_SAFE_NO_PAD.encode(&digest)
}

fn hex_to_bytes(hex: &str) -> Vec<u8> {
    (0..hex.len())
        .step_by(2)
        .filter_map(|i| u8::from_str_radix(&hex[i..i + 2], 16).ok())
        .collect()
}

fn generate_state() -> String {
    let mut rng = rand::rng();
    let bytes: Vec<u8> = (0..32).map(|_| rng.random::<u8>()).collect();
    URL_SAFE_NO_PAD.encode(&bytes)
}

// ---------------------------------------------------------------------------
// Extract account_id from JWT
// ---------------------------------------------------------------------------

fn extract_account_id(id_token: &str) -> Option<String> {
    let parts: Vec<&str> = id_token.split('.').collect();
    if parts.len() < 2 {
        return None;
    }
    let payload = URL_SAFE_NO_PAD.decode(parts[1]).ok()?;
    let claims: serde_json::Value = serde_json::from_slice(&payload).ok()?;
    // Account ID is in the nested auth claims
    claims
        .get("https://api.openai.com/auth")
        .and_then(|auth| auth.get("chatgpt_account_id"))
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
}

// ---------------------------------------------------------------------------
// Token exchange
// ---------------------------------------------------------------------------

async fn exchange_code_for_tokens(
    http: &reqwest::Client,
    code: &str,
    redirect_uri: &str,
    code_verifier: &str,
) -> Result<CodexAuthTokens> {
    let token_url = format!("{}/oauth/token", AUTH_ISSUER);
    let resp = http
        .post(&token_url)
        .form(&[
            ("grant_type", "authorization_code"),
            ("code", code),
            ("redirect_uri", redirect_uri),
            ("client_id", CLIENT_ID),
            ("code_verifier", code_verifier),
        ])
        .send()
        .await
        .context("Token exchange request failed")?;

    if !resp.status().is_success() {
        let text = resp.text().await.unwrap_or_default();
        anyhow::bail!("Token exchange failed: {}", text);
    }

    let body: serde_json::Value = resp.json().await?;
    let access_token = body["access_token"].as_str().map(|s| s.to_string());
    let refresh_token = body["refresh_token"].as_str().map(|s| s.to_string());
    let id_token = body["id_token"].as_str().map(|s| s.to_string());
    let account_id = id_token.as_deref().and_then(extract_account_id);

    Ok(CodexAuthTokens {
        access_token,
        refresh_token,
        id_token,
        account_id,
        last_refresh: Some(chrono::Utc::now().to_rfc3339()),
    })
}

// ---------------------------------------------------------------------------
// Token refresh
// ---------------------------------------------------------------------------

pub async fn refresh_tokens(
    http: &reqwest::Client,
    tokens: &CodexAuthTokens,
) -> Result<CodexAuthTokens> {
    let Some(ref refresh_token) = tokens.refresh_token else {
        anyhow::bail!("No refresh token available");
    };

    let token_url = format!("{}/oauth/token", AUTH_ISSUER);
    let resp = http
        .post(&token_url)
        .json(&serde_json::json!({
            "client_id": CLIENT_ID,
            "grant_type": "refresh_token",
            "refresh_token": refresh_token,
        }))
        .send()
        .await
        .context("Token refresh request failed")?;

    if !resp.status().is_success() {
        let text = resp.text().await.unwrap_or_default();
        anyhow::bail!("Token refresh failed: {}", text);
    }

    let body: serde_json::Value = resp.json().await?;
    let new_access = body["access_token"]
        .as_str()
        .map(|s| s.to_string())
        .or_else(|| tokens.access_token.clone());
    let new_refresh = body["refresh_token"]
        .as_str()
        .map(|s| s.to_string())
        .or_else(|| tokens.refresh_token.clone());
    let new_id = body["id_token"]
        .as_str()
        .map(|s| s.to_string())
        .or_else(|| tokens.id_token.clone());
    let account_id = new_id
        .as_deref()
        .and_then(extract_account_id)
        .or_else(|| tokens.account_id.clone());

    Ok(CodexAuthTokens {
        access_token: new_access,
        refresh_token: new_refresh,
        id_token: new_id,
        account_id,
        last_refresh: Some(chrono::Utc::now().to_rfc3339()),
    })
}

/// One refresh of the ChatGPT tokens at a time, process-wide.
static REFRESHING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// After the backend refused `rejected` (the access token a request sent),
/// bring the tokens in `file` up to date with `refresh` and save them. True
/// when the file now holds tokens worth retrying with. One refresh runs at a
/// time: a caller that waited finds the tokens another refresh saved and
/// uses them, so the refresh token is spent once.
pub(crate) async fn refresh_after_rejection<F, Fut>(
    file: &Path,
    rejected: Option<&str>,
    refresh: F,
) -> bool
where
    F: FnOnce(CodexAuthTokens) -> Fut,
    Fut: std::future::Future<Output = Result<CodexAuthTokens>>,
{
    let _one = REFRESHING.lock().await;
    let tokens = CodexAuthTokens::load(file);
    if tokens.is_valid() && tokens.access_token.as_deref() != rejected {
        return true;
    }
    if tokens.refresh_token.is_none() {
        return false;
    }
    match refresh(tokens).await {
        Ok(new) => match new.save(file) {
            Ok(()) => {
                info!("Refreshed expired ChatGPT OAuth token after 401.");
                true
            }
            Err(e) => {
                warn!("Failed to save refreshed ChatGPT tokens: {}", e);
                false
            }
        },
        Err(e) => {
            warn!("ChatGPT token refresh after 401 failed: {}", e);
            false
        }
    }
}

#[cfg(test)]
mod token_file_tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    fn signed_in(access: &str, refresh: &str) -> CodexAuthTokens {
        CodexAuthTokens {
            access_token: Some(access.into()),
            refresh_token: Some(refresh.into()),
            ..Default::default()
        }
    }

    /// A token endpoint whose refresh tokens are spent on use: each one
    /// works once and is replaced.
    struct Rotating {
        live_refresh: Mutex<String>,
        calls: AtomicUsize,
    }

    impl Rotating {
        async fn refresh(&self, t: CodexAuthTokens) -> Result<CodexAuthTokens> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            let mut live = self.live_refresh.lock().unwrap();
            anyhow::ensure!(t.refresh_token.as_deref() == Some(live.as_str()), "refresh token reused");
            let n = self.calls.load(Ordering::SeqCst);
            *live = format!("r{}", n + 1);
            Ok(signed_in(&format!("a{}", n + 1), &live))
        }
    }

    #[tokio::test]
    async fn concurrent_rejections_spend_the_refresh_token_once_and_share_its_result() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("codex_auth.json");
        signed_in("a1", "r1").save(&file).unwrap();
        let endpoint = Arc::new(Rotating {
            live_refresh: Mutex::new("r1".into()),
            calls: AtomicUsize::new(0),
        });
        let ask = |endpoint: Arc<Rotating>, file: std::path::PathBuf| async move {
            refresh_after_rejection(&file, Some("a1"), |t| async move { endpoint.refresh(t).await })
                .await
        };
        let (one, two) = tokio::join!(
            ask(endpoint.clone(), file.clone()),
            ask(endpoint.clone(), file.clone())
        );
        assert!(one && two, "both retry with the fresh token");
        assert_eq!(endpoint.calls.load(Ordering::SeqCst), 1, "one refresh");
        assert_eq!(CodexAuthTokens::load(&file).access_token.as_deref(), Some("a2"));
    }

    #[cfg(unix)]
    #[test]
    fn the_token_file_is_replaced_whole_and_private() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("codex_auth.json");
        std::fs::write(&file, "{}").unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
        let before = std::fs::metadata(&file).unwrap().ino();
        signed_in("a1", "r1").save(&file).unwrap();
        let meta = std::fs::metadata(&file).unwrap();
        assert_ne!(meta.ino(), before, "a new file renamed into place, never written over");
        assert_eq!(meta.permissions().mode() & 0o777, 0o600);
        assert_eq!(CodexAuthTokens::load(&file).access_token.as_deref(), Some("a1"));
        let left: Vec<_> = std::fs::read_dir(dir.path()).unwrap().collect();
        assert_eq!(left.len(), 1, "no temp file left behind");
    }
}

// ---------------------------------------------------------------------------
// Browser detection
// ---------------------------------------------------------------------------

/// Detect whether the current environment can open a browser.
/// Returns `false` for SSH sessions, missing displays, and non-interactive shells.
fn can_open_browser() -> bool {
    // SSH session — no local browser
    if std::env::var("SSH_CONNECTION").is_ok() || std::env::var("SSH_TTY").is_ok() {
        return false;
    }
    // Linux without a display server
    #[cfg(target_os = "linux")]
    if std::env::var("DISPLAY").is_err() && std::env::var("WAYLAND_DISPLAY").is_err() {
        return false;
    }
    // macOS and Windows always have a way to open a browser if we're not in SSH
    true
}

// ---------------------------------------------------------------------------
// Browser-based OAuth flow (Authorization Code + PKCE)
// ---------------------------------------------------------------------------

/// Start the browser OAuth flow. Opens a browser window for ChatGPT login.
/// Returns tokens on success.
pub async fn browser_login() -> Result<CodexAuthTokens> {
    let code_verifier = generate_code_verifier();
    let code_challenge = generate_code_challenge(&code_verifier);
    let state = generate_state();
    let redirect_uri = format!("http://localhost:{}/auth/callback", CALLBACK_PORT);

    let auth_url = format!(
        "{}/oauth/authorize?response_type=code&client_id={}&redirect_uri={}&scope={}&code_challenge={}&code_challenge_method=S256&state={}&codex_cli_simplified_flow=true",
        AUTH_ISSUER,
        CLIENT_ID,
        urlencoding::encode(&redirect_uri),
        urlencoding::encode(SCOPES),
        code_challenge,
        state,
    );

    // Open browser (auto-detect headless and fall back to device code flow)
    info!("Opening browser for ChatGPT OAuth login...");
    let can_open = can_open_browser();
    if !can_open {
        info!("Headless environment detected — switching to device code flow.");
        return device_code_login().await;
    }
    // Listening before the browser opens, so its answer finds us.
    let listener = tokio::net::TcpListener::bind(format!("127.0.0.1:{CALLBACK_PORT}"))
        .await
        .context("Login callback port is in use")?;
    let open_result = if cfg!(target_os = "macos") {
        std::process::Command::new("open").arg(&auth_url).spawn()
    } else if cfg!(target_os = "linux") {
        std::process::Command::new("xdg-open")
            .arg(&auth_url)
            .spawn()
    } else if cfg!(target_os = "windows") {
        std::process::Command::new("cmd")
            .args(["/C", "start", &auth_url])
            .spawn()
    } else {
        Err(std::io::Error::other("unsupported platform"))
    };
    if let Err(e) = open_result {
        warn!(
            "Failed to open browser: {} — falling back to device code flow.",
            e
        );
        return device_code_login().await;
    }

    let wait = wait_for_code(listener, state);
    let code = tokio::time::timeout(std::time::Duration::from_secs(300), wait)
        .await
        .context("Login timed out (5 minutes)")??;

    // Exchange code for tokens
    let http = auth_http();
    let tokens = exchange_code_for_tokens(&http, &code, &redirect_uri, &code_verifier).await?;

    // Save tokens
    let auth_file = codex_auth_file();
    tokens.save(&auth_file)?;
    info!(
        "ChatGPT OAuth login successful. Tokens saved to {:?}",
        auth_file
    );

    Ok(tokens)
}

/// The code the browser brings back to `listener`, its `state` checked. The
/// port is held only while this is awaited: a sign-in that is dropped
/// answers no browser.
async fn wait_for_code(listener: tokio::net::TcpListener, expected: String) -> Result<String> {
    use axum::{extract::Query, routing::get, Router};

    #[derive(Deserialize)]
    struct CallbackParams {
        code: String,
        state: String,
    }

    let (tx, mut rx) = tokio::sync::mpsc::channel::<String>(1);
    let app = Router::new().route(
        "/auth/callback",
        get(move |Query(params): Query<CallbackParams>| async move {
            if params.state != expected {
                return "State mismatch. Please try again.";
            }
            let _ = tx.try_send(params.code);
            "Login successful! You can close this tab and return to Linggen."
        }),
    );
    tokio::select! {
        code = rx.recv() => code.context("Login callback channel closed"),
        served = async { axum::serve(listener, app).await } => {
            served.context("Login callback server failed")?;
            anyhow::bail!("Login callback server stopped")
        }
    }
}

// ---------------------------------------------------------------------------
// Device code flow (for headless environments)
// ---------------------------------------------------------------------------

/// Small bounded client for auth/token calls — these are quick JSON POSTs
/// and must never hang a caller (a bare `Client::new()` has NO timeouts).
fn auth_http() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .connect_timeout(std::time::Duration::from_secs(10))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new())
}

/// Start device code flow. Returns a user code for the user to enter at
/// auth.openai.com/codex/device, then polls until authorized.
pub async fn device_code_login() -> Result<CodexAuthTokens> {
    let http = auth_http();

    // Step 1: Request user code
    let resp = http
        .post(format!("{}/api/accounts/deviceauth/usercode", AUTH_ISSUER))
        .json(&serde_json::json!({ "client_id": CLIENT_ID }))
        .send()
        .await?;

    if !resp.status().is_success() {
        anyhow::bail!(
            "Failed to get device code: {}",
            resp.text().await.unwrap_or_default()
        );
    }

    let body: serde_json::Value = resp.json().await?;
    let device_auth_id = body["device_auth_id"]
        .as_str()
        .context("Missing device_auth_id")?
        .to_string();
    let user_code = body["user_code"]
        .as_str()
        .context("Missing user_code")?
        .to_string();
    let interval: u64 = body["interval"]
        .as_str()
        .and_then(|s| s.parse().ok())
        .unwrap_or(5);

    info!(
        "Device code: {}. Go to https://auth.openai.com/codex/device and enter this code.",
        user_code
    );

    // Step 2: Poll for authorization
    let mut attempts = 0;
    let max_attempts = 60; // 5 minutes at 5s interval
    loop {
        attempts += 1;
        if attempts > max_attempts {
            anyhow::bail!("Device code login timed out");
        }
        tokio::time::sleep(std::time::Duration::from_secs(interval)).await;

        let resp = http
            .post(format!("{}/api/accounts/deviceauth/token", AUTH_ISSUER))
            .json(&serde_json::json!({
                "device_auth_id": device_auth_id,
                "user_code": user_code,
            }))
            .send()
            .await?;

        if resp.status().is_success() {
            let body: serde_json::Value = resp.json().await?;
            let auth_code = body["authorization_code"]
                .as_str()
                .context("Missing authorization_code")?;
            let code_verifier = body["code_verifier"]
                .as_str()
                .context("Missing code_verifier")?;

            let redirect_uri = format!("{}/deviceauth/callback", AUTH_ISSUER);
            let tokens =
                exchange_code_for_tokens(&http, auth_code, &redirect_uri, code_verifier).await?;

            let auth_file = codex_auth_file();
            tokens.save(&auth_file)?;
            info!("ChatGPT OAuth login successful via device code.");
            return Ok(tokens);
        }
        // 403/404 = still pending, continue polling
    }
}

// ---------------------------------------------------------------------------
// Auth manager — the stored token state, for `ling auth logout`
// (the OpenAI provider refreshes tokens itself)
// ---------------------------------------------------------------------------

pub struct CodexAuthManager {
    tokens: RwLock<CodexAuthTokens>,
}

impl CodexAuthManager {
    pub fn new() -> Self {
        let tokens = CodexAuthTokens::load(&codex_auth_file());
        Self {
            tokens: RwLock::new(tokens),
        }
    }

    /// Clear stored tokens (logout).
    pub async fn logout(&self) -> Result<()> {
        let mut tokens = self.tokens.write().await;
        *tokens = CodexAuthTokens::default();
        let auth_file = codex_auth_file();
        if auth_file.exists() {
            std::fs::remove_file(&auth_file)?;
        }
        info!("ChatGPT OAuth tokens cleared.");
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// URL encoding helper (lightweight, avoids adding `urlencoding` crate)
// ---------------------------------------------------------------------------

mod urlencoding {
    pub fn encode(input: &str) -> String {
        let mut result = String::with_capacity(input.len() * 3);
        for byte in input.bytes() {
            match byte {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                    result.push(byte as char);
                }
                _ => {
                    result.push('%');
                    result.push_str(&format!("{:02X}", byte));
                }
            }
        }
        result
    }
}

#[cfg(test)]
mod callback_tests {
    use super::*;

    async fn listener() -> (tokio::net::TcpListener, std::net::SocketAddr) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        (listener, addr)
    }

    async fn answer(addr: std::net::SocketAddr, query: &str) -> String {
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let url = format!("http://{addr}/auth/callback?{query}");
        client.get(url).send().await.unwrap().text().await.unwrap()
    }

    #[tokio::test]
    async fn the_browsers_code_is_taken_only_with_our_state() {
        let (listener, addr) = listener().await;
        let waiting = tokio::spawn(wait_for_code(listener, "ours".into()));
        assert!(answer(addr, "code=c0&state=theirs").await.starts_with("State mismatch"));
        assert!(answer(addr, "code=c1&state=ours").await.starts_with("Login successful"));
        assert_eq!(waiting.await.unwrap().unwrap(), "c1");
    }

    /// A sign-in that was ended answers no browser: its port is free at once.
    #[tokio::test]
    async fn an_ended_sign_in_lets_its_port_go() {
        let (listener, addr) = listener().await;
        let waiting = tokio::spawn(wait_for_code(listener, "ours".into()));
        tokio::task::yield_now().await;
        waiting.abort();
        let _ = waiting.await;
        assert!(tokio::net::TcpStream::connect(addr).await.is_err());
    }
}
