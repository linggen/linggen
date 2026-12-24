mod admission;
mod anthropic_gateway;
pub(crate) mod api;
pub(crate) mod app_pages;
pub(crate) mod background;
pub(crate) mod bridge;
pub(crate) mod chatgpt_sign_in;
mod chat;
pub(crate) mod day_session;
mod event_log;
mod facts;
pub(crate) mod local_network;
mod loopback_guard;
pub(crate) mod open_lan;
mod ling_events;
#[cfg(test)]
mod leave_alone_lock_tests;
mod left_alone;
pub(crate) mod live_talk;
#[cfg(test)]
mod lock_scan;
#[cfg(test)]
mod host_lock;
mod mac_tools;
mod mcp;
mod mcp_agent;
mod mcp_grants;
mod model_list;
#[cfg(test)]
mod model_locks;
mod met_watch;
pub(crate) mod old_claude;
pub(crate) mod milestones;
pub(crate) mod people;
pub(crate) mod person;
#[cfg(test)]
mod phone_facts;
mod push;
mod quests_watch;
mod resident;
mod restart;
mod rooms_switch;
mod routes;
pub(crate) mod rtc;
mod session_cost;
mod shared_pages;
mod state;
pub(crate) mod talk_view;
pub(crate) mod tasks;
mod ui_events;
mod welcome;
mod yinyue_moments;

pub use crate::engine::events::{AgentStatusKind, QueuedChatItem, ServerEvent};
pub use state::ServerState;
pub(crate) use ui_events::{map_server_event_to_ui_message, UI_PHASE_DOING, UI_PHASE_DONE};

use crate::engine::agent::AgentManager;
use std::collections::HashMap;
use std::sync::atomic::AtomicU64;
use std::sync::Arc;
use tokio::sync::Mutex;
use tracing::info;

struct ServerHandle {
    task: tokio::task::JoinHandle<anyhow::Result<()>>,
    port: u16,
}

async fn prepare_server(
    manager: Arc<AgentManager>,
    skills: Arc<crate::extensions::skills::SkillLoader>,
    missions: Arc<crate::extensions::missions::MissionLoader>,
    host: &str,
    port: u16,
    dev_mode: bool,
    idle_shutdown_secs: Option<u64>,
    agent_events_rx: background::AgentEvents,
) -> anyhow::Result<ServerHandle> {
    info!("linggen server starting on {}:{}...", host, port);

    // Events can be bursty (tool/status steps). Use a larger buffer to reduce lag drops.
    let events_tx =
        crate::engine::event_bus::EventBus::new(4096);

    // Pet/voice settings drive the TTS engine choice + whether to pre-warm it.
    let pet_cfg = manager.get_config_snapshot().await.pet;

    let assets = Arc::new(crate::assets::Assets::new(
        crate::assets::Store::in_home(),
        crate::assets::Tuning::default(),
    ));
    crate::extensions::skills::assets_link::spawn(assets.clone(), skills.clone());

    // Her voice and her hearing are two users of one sidecar process.
    let voice_sidecar = api::mlx_sidecar::VoiceSidecar::new();

    let state = Arc::new(ServerState {
        manager,
        dev_mode,
        port,
        bound_host: host.to_string(),
        active_peer_count: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        last_activity: Arc::new(AtomicU64::new(unix_secs_now())),
        last_user_turn_at: Arc::new(AtomicU64::new(unix_secs_now())),
        events_tx,
        skills,
        mac_tools_refresh: Default::default(),
        assets,
        missions,
        queued_chats: Arc::new(Mutex::new(HashMap::new())),
        admission: Default::default(),
        fold: Default::default(),
        tasks: Default::default(),
        pending_ask_user: Arc::new(Mutex::new(HashMap::new())),
        status_seq: AtomicU64::new(1),
        active_statuses: Arc::new(Mutex::new(HashMap::new())),
        queue_seq: AtomicU64::new(1),
        event_seq: AtomicU64::new(1),
        session_tokens: Arc::new(Mutex::new(HashMap::new())),
        whip_token: uuid::Uuid::new_v4().to_string(),
        user_bash_cwd: Arc::new(Mutex::new(HashMap::new())),
        proxy_connections: Arc::new(rtc::proxy_room::ProxyRoomConnections::new()),
        token_usage: Arc::new(tokio::sync::Mutex::new(
            rtc::token_store::TokenUsageStore::load(),
        )),
        chatgpt_sign_in: Default::default(),
        tts: Arc::new(api::tts_mlx::MlxTtsProvider::new(voice_sidecar.clone())),
        stt: api::stt::default_provider(voice_sidecar),
        live_rate: Default::default(),
        settings_write: Default::default(),
        provider_drafts: Default::default(),
        pulls: Default::default(),
        bridge: Arc::new(bridge::BridgeHub::new()),
        current_view: Arc::new(std::sync::Mutex::new(None)),
        yinyue_presenters: Arc::new(std::sync::Mutex::new(Vec::new())),
        next_peer_id: Arc::new(std::sync::atomic::AtomicU64::new(1)),
    });

    // Bound before the background tasks start: one of them connects the
    // built-in memory MCP server, which is this port (`memory_host`). Until
    // `axum::serve` runs, connections wait in the backlog.
    let listener = tokio::net::TcpListener::bind(format!("{}:{}", host, port))
        .await
        .inspect_err(|e| {
            let code = match e.kind() {
                std::io::ErrorKind::AddrInUse => "port_in_use",
                _ => "bind",
            };
            crate::telemetry::global().error("start", code);
        })?;

    // Who is met, settled before anything can ask or bind: an agent that
    // appears only once met is latched now when it already has history here
    // (an upgrade keeps her), or when its trigger already reads set.
    state.manager.settle_met().await;

    background::spawn_background_tasks(
        &state,
        pet_cfg.enabled,
        idle_shutdown_secs,
        agent_events_rx,
    );

    // LAN gate: outermost layer — see `lan_gate`.
    let actual_port = listener.local_addr()?.port();
    let open_lan = open_lan::Gate::new(actual_port, {
        let manager = state.manager.clone();
        move || manager.open_lan()
    });
    let app = routes::router(state.clone())
        .layer(axum::middleware::from_fn_with_state(open_lan, lan_gate));
    info!("Server running on http://{}:{}", host, actual_port);
    api::pair::advertise(actual_port, api::pair::is_lan_bound(host));

    // Anonymous usage telemetry. See src/telemetry/mod.rs for the field list
    // and opt-out paths. Fired here (after listener binds, before serve loop)
    // so a launch is only counted when the daemon is actually up.
    {
        let telemetry = crate::telemetry::global();
        telemetry.launch();
        let system_state = crate::telemetry::read_system_state(crate::paths::linggen_home());
        telemetry.command_with_payload(
            "engine.start",
            serde_json::json!({ "system_state": system_state }),
        );
        telemetry.bump("engine.start");
    }

    let task = tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await?;
        Ok(())
    });

    Ok(ServerHandle {
        task,
        port: actual_port,
    })
}

/// Why a loopback request is refused, if it is: a Host that isn't this machine
/// (DNS rebinding), a browser Origin from another site, or a browser request
/// another site made that no allowed Origin vouches for (a cross-site GET
/// sends none). See `loopback_guard`. `authority` is the request URI's
/// (HTTP/2 `:authority`, absolute-form); `route` its method and path.
fn loopback_rejection(
    headers: &axum::http::HeaderMap,
    authority: Option<&str>,
    (method, path): (&str, &str),
) -> Option<&'static str> {
    let header = |name| headers.get(name).and_then(|v| v.to_str().ok());
    let bad_host = |h: &str| !loopback_guard::host_is_loopback(h);
    if header(axum::http::header::HOST).is_some_and(bad_host) || authority.is_some_and(bad_host) {
        return Some("host_not_allowed");
    }
    let origin = header(axum::http::header::ORIGIN);
    if !loopback_guard::origin_allowed(origin) {
        return Some("origin_not_allowed");
    }
    let from_another_site = matches!(header(axum::http::HeaderName::from_static("sec-fetch-site")), Some("cross-site" | "same-site"));
    if from_another_site && origin.is_none() && !loopback_guard::lands_from_elsewhere(method, path) {
        return Some("fetch_site_not_allowed");
    }
    None
}

/// The LAN trust gate (see `api::pair`). Loopback callers — the local web UI,
/// app shells, skills, the simulator — pass, judged only for the app a
/// request names (`person::judge_at_this_mac`). Anything arriving over
/// the network must present a paired-device token; only the health check and
/// the two pairing handshakes stay open (they are the bootstrap): a phone's
/// code pairing, and a machine asking memory to connect
/// (`memory_host::is_open_path`). A request that comes in with a token is
/// sent as the person behind that device (`person::lan_request_as`), as the
/// channel sends a peer's. With the open-network switch on, any other caller
/// from a private network is let in as a caller on this machine
/// (`open_lan::Gate::let_in`), judged for an app as loopback is — the last
/// thing asked, so a device's token always wins.
async fn lan_gate(
    axum::extract::State(open_lan): axum::extract::State<open_lan::Gate>,
    axum::extract::ConnectInfo(addr): axum::extract::ConnectInfo<std::net::SocketAddr>,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    if addr.ip().is_loopback() {
        let authority = req.uri().authority().map(|a| a.as_str().to_string());
        let route = (req.method().as_str(), req.uri().path());
        return match loopback_rejection(req.headers(), authority.as_deref(), route) {
            // This Mac's own request: judged for the app it names.
            None => match person::judge_at_this_mac(req).await {
                Ok(req) => next.run(req).await,
                Err(answer) => answer,
            },
            Some(why) => {
                tracing::warn!(
                    "[gate] rejected loopback {} {}: {why}",
                    req.method(),
                    req.uri().path()
                );
                (
                    axum::http::StatusCode::FORBIDDEN,
                    axum::Json(serde_json::json!({ "error": why })),
                )
                    .into_response()
            }
        };
    }
    let path = req.uri().path();
    if matches!(
        path,
        "/api/health" | "/api/pair/request" | "/api/pair/confirm" | "/api/pair/qr-confirm"
    ) || crate::memory_host::is_open_path(path)
    {
        return next.run(req).await;
    }
    let token = crate::memory_host::caller::token_from_headers(req.headers());
    let device = token.as_deref().and_then(crate::state_fs::devices::device_by_token);
    if let Some(device) = device {
        // Sent as the device's person, as the channel sends a peer's.
        return match person::lan_request_as(req, &device.id).await {
            Ok(req) => next.run(req).await,
            Err(answer) => answer,
        };
    }
    let req = match open_lan.let_in(req, addr.ip()) {
        Ok(req) => {
            return match person::judge_at_this_mac(req).await {
                Ok(req) => next.run(req).await,
                Err(answer) => answer,
            }
        }
        Err(req) => req,
    };
    tracing::info!("[gate] rejected {} {} from {}", req.method(), req.uri().path(), addr);
    open_lan.refusal(wants_page(&req))
}

/// A browser loading a page: a GET that accepts HTML.
fn wants_page(req: &axum::extract::Request) -> bool {
    req.method() == axum::http::Method::GET
        && req
            .headers()
            .get(axum::http::header::ACCEPT)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|a| a.contains("text/html"))
}

pub async fn start_server(
    manager: Arc<AgentManager>,
    skills: Arc<crate::extensions::skills::SkillLoader>,
    missions: Arc<crate::extensions::missions::MissionLoader>,
    host: &str,
    port: u16,
    dev_mode: bool,
    idle_shutdown_secs: Option<u64>,
    agent_events_rx: background::AgentEvents,
) -> anyhow::Result<()> {
    // Every session settles on a folder; a plain chat's is this one.
    crate::paths::ensure_default_workspace();
    let handle = prepare_server(
        manager,
        skills,
        missions,
        host,
        port,
        dev_mode,
        idle_shutdown_secs,
        agent_events_rx,
    )
    .await?;
    handle.task.await??;
    Ok(())
}

/// Seconds since the Unix epoch (0 on the impossible clock-before-epoch error).
pub(crate) fn unix_secs_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod open_lan_gate_tests;

#[cfg(test)]
mod tests {
    use super::*;

    /// The gate's answer for an API call (`GET /api/status`).
    fn reject(headers: &axum::http::HeaderMap, authority: Option<&str>) -> Option<&'static str> {
        loopback_rejection(headers, authority, ("GET", "/api/status"))
    }

    #[test]
    fn loopback_gate_refuses_rebound_hosts_and_foreign_origins() {
        use axum::http::{header, HeaderMap, HeaderValue};
        let with = |pairs: &[(header::HeaderName, &'static str)]| {
            let mut h = HeaderMap::new();
            for (k, v) in pairs {
                h.insert(k.clone(), HeaderValue::from_static(v));
            }
            h
        };
        // Local UI, curl, app shells, the extension.
        assert_eq!(reject(&with(&[]), None), None);
        assert_eq!(
            reject(
                &with(&[
                    (header::HOST, "127.0.0.1:9527"),
                    (header::ORIGIN, "http://127.0.0.1:9527")
                ]),
                None
            ),
            None
        );
        assert_eq!(
            reject(&with(&[(header::HOST, "localhost:9527")]), None),
            None
        );
        assert_eq!(
            reject(
                &with(&[
                    (header::HOST, "127.0.0.1:9527"),
                    (header::ORIGIN, "chrome-extension://abc")
                ]),
                None
            ),
            None
        );
        // DNS rebinding: the browser says the page's own name.
        assert_eq!(
            reject(&with(&[(header::HOST, "evil.example:9527")]), None),
            Some("host_not_allowed")
        );
        assert_eq!(
            reject(&with(&[]), Some("evil.example:9527")),
            Some("host_not_allowed")
        );
        // Another site's page posting to 127.0.0.1.
        assert_eq!(
            reject(
                &with(&[
                    (header::HOST, "127.0.0.1:9527"),
                    (header::ORIGIN, "https://evil.example")
                ]),
                None
            ),
            Some("origin_not_allowed")
        );
    }

    #[test]
    fn a_browser_request_from_another_site_with_no_allowed_origin_is_refused() {
        use axum::http::{header, HeaderMap, HeaderValue};
        let mut headers = HeaderMap::new();
        headers.insert(header::HOST, HeaderValue::from_static("127.0.0.1:9527"));
        for site in ["cross-site", "same-site"] {
            headers.insert("sec-fetch-site", HeaderValue::from_static(site));
            assert_eq!(reject(&headers, None), Some("fetch_site_not_allowed"), "{site}");
        }
        for site in ["same-origin", "none"] {
            headers.insert("sec-fetch-site", HeaderValue::from_static(site));
            assert_eq!(reject(&headers, None), None, "{site}");
        }
        // A link from another site may open a page, and the sign-in returns
        // through its callback; nothing else is reached that way.
        headers.insert("sec-fetch-site", HeaderValue::from_static("cross-site"));
        let at = |route| loopback_rejection(&headers, None, route);
        assert_eq!(at(("GET", "/")), None);
        assert_eq!(at(("GET", "/settings")), None);
        assert_eq!(at(("GET", "/api/account/callback")), None);
        assert_eq!(at(("GET", "/pair")), Some("fetch_site_not_allowed"));
        assert_eq!(at(("POST", "/api/pair/request")), Some("fetch_site_not_allowed"));
        assert_eq!(at(("POST", "/api/account/callback")), Some("fetch_site_not_allowed"));
        // An allowed Origin still decides: an app shell's page is cross-site.
        headers.insert("sec-fetch-site", HeaderValue::from_static("cross-site"));
        headers.insert(header::ORIGIN, HeaderValue::from_static("tauri://localhost"));
        assert_eq!(reject(&headers, None), None);
    }

    /// Ensure every ServerEvent variant maps without panicking.
    /// Acts as a documentation checkpoint — if a new variant is added, this test
    /// will fail to compile until a mapping arm is provided.
    #[test]
    fn all_server_events_mapped() {
        let events: Vec<ServerEvent> = vec![
            ServerEvent::StateUpdated,
            ServerEvent::Message {
                from: "ling".into(),
                to: "user".into(),
                content: "hello".into(),
                session_id: None,
                run_id: None,
                parent_agent_id: None,
                client_id: None,
                via: None,
                via_note: None,
                images: Vec::new(),
                offers: Vec::new(),
            },
            ServerEvent::SubagentSpawned {
                parent_id: "ling".into(),
                subagent_id: "coder".into(),
                task: "fix bug".into(),
                session_id: None,
                subagent_run_id: None,
                parent_run_id: None,
            },
            ServerEvent::SubagentResult {
                parent_id: "ling".into(),
                subagent_id: "coder".into(),
                outcome: crate::engine::AgentOutcome::None,
                report: None,
                session_id: None,
                subagent_run_id: None,
                parent_run_id: None,
            },
            ServerEvent::AgentStatus {
                agent_id: "ling".into(),
                status: "thinking".into(),
                detail: Some("Analyzing code".into()),
                status_id: None,
                lifecycle: Some("doing".into()),
                parent_agent_id: None,
                session_id: None,
                run_id: None,
                parent_run_id: None,
            },
            ServerEvent::QueueUpdated {
                session_id: "s1".into(),
                agent_id: "ling".into(),
                items: vec![],
            },
            ServerEvent::ContextUsage {
                agent_id: "ling".into(),
                stage: "pre".into(),
                message_count: 10,
                char_count: 5000,
                estimated_tokens: 1500,
                token_limit: Some(200_000),
                actual_prompt_tokens: None,
                actual_completion_tokens: None,
                compressed: false,
                summary_count: 0,
                session_id: None,
                run_id: None,
            },
            ServerEvent::Outcome {
                agent_id: "ling".into(),
                outcome: crate::engine::AgentOutcome::None,
                session_id: None,
                run_id: None,
            },
            ServerEvent::Token {
                session_id: None,
                agent_id: "ling".into(),
                token: "Hello".into(),
                done: false,
                thinking: false,
                run_id: None,
            },
            ServerEvent::PlanUpdate {
                agent_id: "ling".into(),
                plan: crate::engine::Plan {
                    summary: "Test plan".into(),
                    status: crate::engine::PlanStatus::Planned,
                    plan_text: String::new(),
                    items: Vec::new(),
                },
                session_id: None,
            },
            ServerEvent::MissionTriggered {
                mission_id: "mission-1".into(),
                agent_id: "ling".into(),
                project_root: "/tmp".into(),
                session_id: None,
            },
            ServerEvent::TextSegment {
                agent_id: "ling".into(),
                text: "some text".into(),
                parent_id: None,
                session_id: None,
                run_id: None,
            },
            ServerEvent::AskUser {
                agent_id: "ling".into(),
                question_id: "q1".into(),
                questions: vec![],
                session_id: None,
            },
            ServerEvent::Followups {
                agent_id: "ling".into(),
                items: vec!["Show the details".into()],
                run_id: None,
                session_id: None,
            },
            ServerEvent::ModelFallback {
                agent_id: "ling".into(),
                preferred_model: "gpt-4".into(),
                actual_model: "gpt-3.5".into(),
                preferred_name: "gpt-4".into(),
                actual_name: "gpt-3.5".into(),
                reason: crate::engine::model_choice::FallbackReason::RateLimited,
                run_id: None,
                subagent: false,
                session_id: None,
            },
            ServerEvent::ToolProgress {
                agent_id: "ling".into(),
                tool: "Bash".into(),
                line: "building...".into(),
                stream: "stdout".into(),
                session_id: None,
                run_id: None,
            },
            ServerEvent::Resync {
                reason: "broadcast_lag".into(),
                lagged_count: Some(42),
            },
            ServerEvent::ContentBlockStart {
                agent_id: "ling".into(),
                block_id: "cb-1".into(),
                block_type: "tool_use".into(),
                tool: Some("Read".into()),
                args: Some("foo.rs".into()),
                parent_id: None,
                session_id: None,
                run_id: None,
                parent_run_id: None,
            },
            ServerEvent::ContentBlockUpdate {
                agent_id: "ling".into(),
                block_id: "cb-1".into(),
                status: Some("done".into()),
                summary: Some("Read 42 lines".into()),
                is_error: Some(false),
                parent_id: None,
                extra: None,
                session_id: None,
                run_id: None,
                parent_run_id: None,
            },
            ServerEvent::TurnComplete {
                agent_id: "ling".into(),
                duration_ms: Some(1200),
                context_tokens: Some(5000),
                parent_id: None,
                session_id: None,
                run_id: None,
                parent_run_id: None,
            },
            ServerEvent::RoomChat {
                sender_id: "user-1".into(),
                sender_name: "Alice".into(),
                avatar_url: None,
                text: "Hello room!".into(),
            },
        ];

        for (i, event) in events.into_iter().enumerate() {
            let result = map_server_event_to_ui_message(event, i as u64, &person::owner());
            // All variants should produce Some(...), except Message which may
            // return None if sanitization strips it. We just verify no panics.
            let _ = result;
        }
    }
}
