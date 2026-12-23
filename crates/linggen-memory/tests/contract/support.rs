//! One hosted memory per test: a scratch store in a temp dir, the real
//! router (`build_hosted_router`) served on a free loopback port, the
//! deterministic embedder. Requests go over real HTTP, as the engine's own
//! callers send them.

use ling_mem::http::state::SharedState;
use serde_json::{json, Value};
use std::net::SocketAddr;
use std::path::Path;
use tokio::net::TcpListener;
use tokio::task::JoinHandle;

pub struct Mem {
    /// Where the routes answer, e.g. `http://127.0.0.1:50123` (plus the
    /// prefix the store was started under).
    pub base: String,
    pub state: SharedState,
    pub dir: tempfile::TempDir,
    prefix: &'static str,
    addr: SocketAddr,
    server: Option<JoinHandle<()>>,
}

impl Mem {
    /// A store whose routes answer at the root of its port.
    pub async fn start() -> Self {
        Self::start_under("").await
    }

    /// A store whose routes answer under `prefix` (`/mem` — where a replica
    /// expects its primary's).
    pub async fn start_under(prefix: &'static str) -> Self {
        let dir = tempfile::tempdir().expect("temp dir");
        Self::open(dir, prefix).await
    }

    /// A store over `dir` as it already is — e.g. with a `.replica.json`
    /// written before it opens.
    pub async fn open(dir: tempfile::TempDir, prefix: &'static str) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().unwrap();
        let base = format!("http://{addr}{prefix}");
        let state = ling_mem::hosted::open_quiet_fake(dir.path(), base.clone())
            .await
            .expect("open the scratch store");
        let mut me = Self {
            base,
            state,
            dir,
            prefix,
            addr,
            server: None,
        };
        me.serve(listener);
        me
    }

    fn serve(&mut self, listener: TcpListener) {
        let mut app = ling_mem::http::build_hosted_router(self.state.clone());
        if !self.prefix.is_empty() {
            app = axum::Router::new().nest(self.prefix, app);
        }
        self.server = Some(tokio::spawn(async move {
            let _ = axum::serve(
                listener,
                app.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .await;
        }));
    }

    /// As if the row had been written `days` ago (no verb back-dates that:
    /// a staged row's life is counted from it).
    pub async fn written_ago(&self, row: &str, days: i64) {
        for store in [&self.state.episodic, &self.state.store] {
            if let Some(mut aged) = store.get(row).await.unwrap() {
                aged.created_at = chrono::Utc::now() - chrono::Duration::days(days);
                store.update_full_public(row, &aged).await.unwrap();
            }
        }
    }

    /// The address the routes are served on, `127.0.0.1:<port>`.
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn data_dir(&self) -> &Path {
        self.dir.path()
    }

    /// `POST <base><path>` with a JSON body: status and body (JSON, or the
    /// plain text as a JSON string when the body is not JSON).
    pub async fn post(&self, path: &str, body: Value) -> (u16, Value) {
        let res = client()
            .post(format!("{}{path}", self.base))
            .json(&body)
            .send()
            .await
            .expect("request");
        read(res).await
    }

    /// `POST` with raw bytes and a content type — for bodies JSON can't say.
    pub async fn post_raw(&self, path: &str, body: &str, content_type: &str) -> (u16, Value) {
        let res = client()
            .post(format!("{}{path}", self.base))
            .header("content-type", content_type)
            .body(body.to_string())
            .send()
            .await
            .expect("request");
        read(res).await
    }

    /// `POST` returning the response headers too.
    pub async fn post_with_headers(
        &self,
        path: &str,
        body: Value,
    ) -> (u16, reqwest::header::HeaderMap, Value) {
        let res = client()
            .post(format!("{}{path}", self.base))
            .json(&body)
            .send()
            .await
            .expect("request");
        let headers = res.headers().clone();
        let (status, body) = read(res).await;
        (status, headers, body)
    }

    pub async fn get(&self, path: &str) -> (u16, Value) {
        let res = client()
            .get(format!("{}{path}", self.base))
            .send()
            .await
            .expect("request");
        read(res).await
    }

    pub async fn put(&self, path: &str, body: Value) -> (u16, Value) {
        let res = client()
            .put(format!("{}{path}", self.base))
            .json(&body)
            .send()
            .await
            .expect("request");
        read(res).await
    }

    /// `POST /api/memory/<verb>`.
    pub async fn call(&self, verb: &str, body: Value) -> (u16, Value) {
        self.post(&format!("/api/memory/{verb}"), body).await
    }

    /// A verb that must succeed: its `data`.
    pub async fn ok(&self, verb: &str, body: Value) -> Value {
        let (status, env) = self.call(verb, body).await;
        assert_eq!(status, 200, "{verb}: {env}");
        assert_eq!(env["ok"], json!(true), "{verb}: {env}");
        assert_eq!(
            env.as_object().unwrap().len(),
            2,
            "{verb}: the envelope is ok + data: {env}"
        );
        env["data"].clone()
    }

    /// Add one row and return it (`data.fact`).
    pub async fn add(&self, body: Value) -> Value {
        self.ok("add", body).await["fact"].clone()
    }

    /// A verb whose body was fitted already — what an approved machine
    /// forwards for a phone's person — run as given (`Who::Fitted`),
    /// answered as its route answers.
    pub async fn given(&self, verb: &str, body: Value) -> (u16, Value) {
        let res =
            ling_mem::http::verb::answer(self.state.clone(), ling_mem::Who::Fitted, verb, body)
                .await;
        let status = res.status().as_u16();
        let bytes = axum::body::to_bytes(res.into_body(), usize::MAX)
            .await
            .unwrap();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    /// [`Self::given`] that must succeed: its `data`.
    pub async fn ok_given(&self, verb: &str, body: Value) -> Value {
        let (status, env) = self.given(verb, body).await;
        assert_eq!(status, 200, "{verb}: {env}");
        assert_eq!(env["ok"], json!(true), "{verb}: {env}");
        env["data"].clone()
    }

    /// Add one row as given and return it (`data.fact`).
    pub async fn add_given(&self, body: Value) -> Value {
        self.ok_given("add", body).await["fact"].clone()
    }

    /// One MCP JSON-RPC call to `/mcp`, memory's six tools (what the
    /// engine's own agents reach at `/mem/mcp`): the response's `result` or
    /// `error`.
    pub async fn mcp(&self, method: &str, params: Value) -> Value {
        let (status, env) = self
            .post(
                "/mcp",
                json!({ "jsonrpc": "2.0", "id": 7, "method": method, "params": params }),
            )
            .await;
        assert_eq!(status, 200, "{method}: {env}");
        assert_eq!(env["jsonrpc"], "2.0");
        assert_eq!(env["id"], 7);
        env
    }
}

fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .build()
        .unwrap()
}

async fn read(res: reqwest::Response) -> (u16, Value) {
    let status = res.status().as_u16();
    let text = res.text().await.unwrap_or_default();
    let body = serde_json::from_str(&text).unwrap_or(Value::String(text));
    (status, body)
}

/// The error envelope a refusal must be, whole: `{ok:false, error, code}`.
pub fn assert_refused(got: &(u16, Value), status: u16, code: &str, error: &str) {
    let (s, env) = got;
    assert_eq!(*s, status, "{env}");
    assert_eq!(
        env,
        &json!({ "ok": false, "error": error, "code": code }),
        "status {s}"
    );
}

/// Replace what differs between runs — ids, clock stamps — with
/// placeholders, so a whole answer can be compared with one literal.
pub fn scrub(v: &Value) -> Value {
    match v {
        Value::Object(o) => Value::Object(
            o.iter()
                .map(|(k, v)| (k.clone(), scrub_field(k, v)))
                .collect(),
        ),
        Value::Array(a) => Value::Array(a.iter().map(scrub).collect()),
        other => other.clone(),
    }
}

fn scrub_field(key: &str, v: &Value) -> Value {
    const STAMPS: &[&str] = &[
        "created_at",
        "updated_at",
        "expired_at",
        "resolved_at",
        "harvested_at",
        "remembered_at",
        "expires_at",
        "acquired_at",
        "applied_at",
        "last_sync",
    ];
    match v {
        Value::String(_) if key == "id" => json!("<id>"),
        Value::String(_) if STAMPS.contains(&key) => json!("<time>"),
        _ => scrub(v),
    }
}

/// A stored row as an answer shows it, scrubbed: the fields every row
/// carries, plus `extra`.
pub fn row(content: &str, r#type: &str, tier: &str, from: &str, extra: Value) -> Value {
    let mut v = json!({
        "id": "<id>",
        "content": content,
        "type": r#type,
        "tier": tier,
        "from": from,
        "created_at": "<time>",
    });
    for (k, x) in extra.as_object().unwrap() {
        v[k] = x.clone();
    }
    v
}

/// A past local day, `n` days ago.
pub fn days_ago(n: i64) -> String {
    (chrono::Local::now() - chrono::Duration::days(n))
        .format("%Y-%m-%d")
        .to_string()
}

/// A row's text with each log line's stamp (`[YYYY-MM-DD HH:MM]`, the minute
/// it was written) read as `[stamp]`: the minute is not a thing a test can
/// know, but that the line carries one — and today's date — it can.
pub fn unstamped(content: &serde_json::Value) -> String {
    let today = today();
    content
        .as_str()
        .unwrap()
        .lines()
        .map(|line| match line.strip_prefix(&format!("[{today} ")) {
            Some(rest) if rest.len() > 6 && rest.as_bytes()[2] == b':' && rest.as_bytes()[5] == b']' => {
                format!("[stamp]{}", &rest[6..])
            }
            _ => line.to_owned(),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn today() -> String {
    chrono::Local::now().format("%Y-%m-%d").to_string()
}

/// Local noon of `day` (`YYYY-MM-DD`) as RFC 3339 — a stamp that falls on
/// that local day in every time zone.
pub fn local_noon(day: &str) -> String {
    let d = chrono::NaiveDate::parse_from_str(day, "%Y-%m-%d").unwrap();
    let local = d.and_hms_opt(12, 0, 0).unwrap();
    chrono::TimeZone::from_local_datetime(&chrono::Local, &local)
        .earliest()
        .unwrap()
        .with_timezone(&chrono::Utc)
        .to_rfc3339()
}

/// A loopback port in front of another that can be "down": while down it
/// takes each connection and drops it at once, so a caller sees a failed
/// request (a transport error, never a 5xx); while up it pipes bytes
/// through. The port stays this test's the whole time — no other test can
/// take it between down and up.
pub struct Front {
    pub addr: SocketAddr,
    up: std::sync::Arc<std::sync::atomic::AtomicBool>,
    task: JoinHandle<()>,
}

impl Front {
    pub async fn to(target: SocketAddr) -> Self {
        use std::sync::atomic::{AtomicBool, Ordering};
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let up = std::sync::Arc::new(AtomicBool::new(true));
        let flag = up.clone();
        let task = tokio::spawn(async move {
            while let Ok((mut inbound, _)) = listener.accept().await {
                if !flag.load(Ordering::SeqCst) {
                    drop(inbound);
                    continue;
                }
                tokio::spawn(async move {
                    let Ok(mut outbound) = tokio::net::TcpStream::connect(target).await else {
                        return;
                    };
                    let _ = tokio::io::copy_bidirectional(&mut inbound, &mut outbound).await;
                });
            }
        });
        Self { addr, up, task }
    }

    pub fn set_up(&self, up: bool) {
        self.up.store(up, std::sync::atomic::Ordering::SeqCst);
    }
}

impl Drop for Front {
    fn drop(&mut self) {
        self.task.abort();
    }
}
