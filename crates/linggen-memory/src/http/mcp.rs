//! MCP (Model Context Protocol) Streamable-HTTP endpoint of the store.
//!
//! `POST /mcp` (JSON-RPC 2.0) publishes memory's six tools
//! (`memory_search`, `memory_add`, `memory_update`, `memory_delete`,
//! `memory_upkeep`, `task_get`) from the one catalogue. Its caller is the engine's own
//! agents, at `/mem/mcp` on the engine's port; a host (Claude Code, Codex,
//! …) reaches memory through the engine's one door, `/mcp`, which composes
//! these same branches with its own. Methods:
//! - `initialize` — protocol handshake, returns server capabilities.
//! - `tools/list` — enumerate tools with their input schemas.
//! - `tools/call` — execute a tool. The verb is answered as its route
//!   `/api/memory/<verb>` answers it (`http::verb::answer`, through
//!   `Memory::call`, no request made), so MCP calls share the routes'
//!   dispatch and refusals.
//!
//! Notifications (no `id`, no response expected) return HTTP 204.
//!
//! Tool schemas are deliberately narrow — only fields each verb actually
//! consumes — to defend against models that over-fill optional fields
//! with hallucinated defaults (see the past_ttl-sweep guard below and
//! the gpt-5.5 case in DESIGN.md).

use super::state::SharedState;
use crate::catalog::memory::{self, catalog};
use crate::catalog::{Resolved, View};
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use serde_json::{json, Value};

const MCP_PROTOCOL_VERSION: &str = "2024-11-05";
const SERVER_NAME: &str = "memory";

/// Always-on primer injected into the client's system prompt at session
/// start. The MCP spec's `instructions` field is the daemon's way to teach
/// every connected host (Claude Code, Codex, Cursor, …) the ling-mem
/// doctrine without per-host CLAUDE.md edits.
///
/// HARD CAP: 2048 characters. Claude Code cuts server instructions there and
/// drops the rest silently — the old 9356-character protocol reached CC
/// sessions only through its tier definitions, so the routing rules (role →
/// core, search first, the merge law) never arrived. Only rules that decide
/// a save live here; the long form, with examples and the cleanup taxonomy,
/// is the memory skill. `instructions_fit_claude_codes_cap` holds the line.
const INSTRUCTIONS: &str = concat!(
    r#"The user's memory, shared by all their agents. Save the person, not the task.

# Tiers
- core (their profile) — always loaded: name, role/job, location, timezone, languages, family/pets.
- semantic — long-term: preferences (type=preference, from=user; never core), measured results, gotchas; one conclusion + a file path, max 600 chars.
"#,
    crate::tier_rule!(),
    r#"

# Saving
- Before a core/semantic add, memory_search the subject; same claim in other words = conflict.
- Your own rows (from=agent): merge into one current-truth row via memory_add + replace_ids, never add then delete.
- The user's rows (from=user): ask first, showing each row's full text and date; then replace_ids + user_directed:true. Never from your own inference.
- The user's words are from=user. A status row is episodic, even when it replaces a semantic one.
- "remember / forget / update X", in any language: search, act, user_directed:true.
- Anchor relative time to dates ("last month" → "2026-08").
- A row's scope is the directory it is about (default: the host's cwd); pass scope (one of "Memory scopes here") otherwise, global:true when it is about the person.
- A standing rule the user states ("always…", "以后都…"): tier=semantic, user_directed:true and a one-line summary (≤ 80 chars); the index loads it at start.
- Never save secrets or file bodies you can re-read.

# Recall
Search when the question may touch past preferences, decisions or gotchas. Show each fact you use: "From memory (3 months ago): …". Never pass type or from to memory_search unless asked.

Full rules: the memory skill."#,
);

pub fn router() -> Router<SharedState> {
    Router::new().route("/mcp", post(handler))
}

// ── JSON-RPC dispatch ───────────────────────────────────────────────────────

/// Single entrypoint. Parses the JSON-RPC envelope, routes by `method`,
/// and returns either a JSON-RPC response (200) or 204 for notifications.
async fn handler(State(state): State<SharedState>, Json(req): Json<Value>) -> Response {
    let id = req.get("id").cloned();
    let method = req.get("method").and_then(|v| v.as_str()).unwrap_or("");
    let params = req.get("params").cloned().unwrap_or(Value::Null);

    // Notifications: no `id` → no response, just 204. The most common is
    // `notifications/initialized` from the client after the handshake.
    if id.is_none() {
        return StatusCode::NO_CONTENT.into_response();
    }

    let result = match method {
        "initialize" => Ok(handle_initialize()),
        "tools/list" => Ok(json!({ "tools": tool_defs() })),
        "tools/call" => handle_tools_call(&state, params).await,
        other => Err(rpc_error(-32601, format!("method not found: {other}"))),
    };

    let envelope = match result {
        Ok(value) => json!({ "jsonrpc": "2.0", "id": id, "result": value }),
        Err(err) => json!({ "jsonrpc": "2.0", "id": id, "error": err }),
    };
    Json(envelope).into_response()
}

fn rpc_error(code: i32, message: impl Into<String>) -> Value {
    json!({ "code": code, "message": message.into() })
}

// ── initialize ──────────────────────────────────────────────────────────────

fn handle_initialize() -> Value {
    json!({
        "protocolVersion": MCP_PROTOCOL_VERSION,
        "capabilities": { "tools": {} },
        "serverInfo": {
            "name": SERVER_NAME,
            "version": env!("CARGO_PKG_VERSION"),
        },
        "instructions": INSTRUCTIONS,
    })
}

// ── tools/list ──────────────────────────────────────────────────────────────

/// The tools this server publishes: memory's own branches only — the
/// store's work. The engine's dream branches, its agents and its browser
/// are in the engine's catalogue, never in this one.
fn tool_defs() -> Vec<Value> {
    catalog().tools_list(View::Local)
}

// ── tools/call ──────────────────────────────────────────────────────────────

/// A call: resolved and checked by the catalogue — a refusal is the tool's
/// answer (`isError`), with the form that works — then run as the branch
/// runs. A name the catalogue does not have, a retired one included, is
/// unknown: no alias.
async fn handle_tools_call(state: &SharedState, params: Value) -> Result<Value, Value> {
    let name = params
        .get("name")
        .and_then(|v| v.as_str())
        .ok_or_else(|| rpc_error(-32602, "tools/call requires `name`"))?;
    let args = params.get("arguments").cloned().unwrap_or(json!({}));
    match catalog().resolve(View::Local, name, args) {
        Resolved::Unknown => Err(rpc_error(-32602, format!("unknown tool: {name}"))),
        Resolved::Retired(gone) => Ok(json!({
            "content": [{ "type": "text", "text": format!("{} is gone and nothing ran; now: {}", gone.name, gone.now) }],
            "isError": true,
        })),
        Resolved::Refused(why) => Ok(json!({
            "content": [{ "type": "text", "text": why }],
            "isError": true,
        })),
        Resolved::Call { branch, args } => match memory::run(state, branch, args).await {
            Ok(data) => Ok(memory::text_content(&data)),
            Err(err) => Err(rpc_error(err.code.mcp_status(), err.message)),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::memory::read_answer;
    use crate::http::envelope::ApiError;

    #[tokio::test]
    async fn a_warmup_refusal_keeps_its_code_and_elapsed_time() {
        let message = "Memory is warming up (2.4s elapsed).";
        let response = ApiError {
            code: crate::ErrorCode::WarmingUp,
            message: message.into(),
        }
        .into_response();
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        let branch = catalog()
            .branch_of(View::Local, "memory_add", &json!({"content": "retry"}))
            .unwrap();
        let error = read_answer(branch.dispatch, response).await.unwrap_err();
        assert_eq!(error.code.mcp_status(), -32001);
        assert_eq!(error.message, message);
    }

    /// During the warm-up (past its bound, a short one here) a search with
    /// a query answers that memory is getting ready; a write answers at
    /// once that it is kept — what Ling reads, so she may say it is saved;
    /// reads that do not embed answer as usual.
    #[tokio::test]
    async fn the_internal_door_reports_warmup_and_keeps_writes() {
        use crate::hosted::{hold_embedding_warmup, open_quiet_fake};
        use tower::ServiceExt;

        let dir = tempfile::tempdir().unwrap();
        let state = open_quiet_fake(dir.path(), String::new()).await.unwrap();
        let bound = std::time::Duration::from_millis(50);
        let (release, warmup) = hold_embedding_warmup(&state, bound).await;
        let app = router().with_state(state.clone());
        enum Then { Warming, Kept, Answers }
        for (name, args, then) in [
            ("memory_search", json!({"query": "retry"}), Then::Warming),
            ("memory_search", json!({"op": "semantic", "query": "retry"}), Then::Warming),
            ("memory_add", json!({"content": "Alex was born in Chengdu"}), Then::Kept),
            ("memory_update", json!({"id": "missing", "content": "retry"}), Then::Kept),
            ("memory_search", json!({"op": "list"}), Then::Answers),
            ("memory_upkeep", json!({"op": "role"}), Then::Answers),
        ] {
            let body = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": {"name": name, "arguments": args}});
            let request = axum::http::Request::post("/mcp")
                .header("content-type", "application/json")
                .body(axum::body::Body::from(body.to_string()))
                .unwrap();
            let response = tokio::time::timeout(std::time::Duration::from_secs(1), app.clone().oneshot(request))
                .await.unwrap().unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            let bytes = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
            let answer: Value = serde_json::from_slice(&bytes).unwrap();
            match then {
                Then::Warming => {
                    assert_ne!(answer["result"]["isError"], true, "{body}: {answer}");
                    let text = answer["result"]["content"][0]["text"].as_str().unwrap();
                    let said: Value = serde_json::from_str(text).unwrap();
                    assert_eq!(said, crate::call::getting_ready::answer(), "{text}");
                }
                Then::Kept => {
                    assert_ne!(answer["result"]["isError"], true, "{body}: {answer}");
                    let text = answer["result"]["content"][0]["text"].as_str().unwrap();
                    let said: Value = serde_json::from_str(text).unwrap();
                    let note = crate::call::kept::KEPT_NOTE;
                    assert_eq!(said, json!({"action": "kept", "note": note}), "{text}");
                }
                Then::Answers => {
                    assert!(answer["result"]["content"].is_array(), "{body}: {answer}");
                    assert_ne!(answer["result"]["isError"], true, "{body}: {answer}");
                }
            }
        }
        release.send(()).unwrap();
        warmup.await.unwrap();
        let count = state.call(&crate::Who::Owner, "count", json!({})).await.unwrap();
        assert_eq!(count.into_result().unwrap()["count"], 1, "the kept add landed");
    }

    /// During the warm-up, a search with a query and an add through the
    /// folded tools wait for it and then run.
    #[tokio::test]
    async fn the_internal_door_waits_for_the_warmup_then_runs() {
        use crate::hosted::{hold_embedding_warmup, open_quiet_fake};
        use tower::ServiceExt;

        let dir = tempfile::tempdir().unwrap();
        let state = open_quiet_fake(dir.path(), String::new()).await.unwrap();
        let (release, warmup) = hold_embedding_warmup(&state, crate::embed::WARM_WAIT).await;
        let app = router().with_state(state.clone());
        let send = |name: &str, args: Value| {
            let body = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": {"name": name, "arguments": args}});
            let request = axum::http::Request::post("/mcp")
                .header("content-type", "application/json")
                .body(axum::body::Body::from(body.to_string()))
                .unwrap();
            let app = app.clone();
            tokio::spawn(async move {
                let response = app.oneshot(request).await.unwrap();
                let bytes = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
                serde_json::from_slice::<Value>(&bytes).unwrap()
            })
        };
        let add = send("memory_add", json!({"content": "Alex drinks green tea", "tier": "semantic"}));
        let search = send("memory_search", json!({"query": "green tea"}));
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        assert!(!add.is_finished(), "the add must wait for the warm-up");
        assert!(!search.is_finished(), "the search must wait for the warm-up");
        release.send(()).unwrap();
        warmup.await.unwrap();
        let (added, found) = (add.await.unwrap(), search.await.unwrap());
        assert!(added["result"]["content"].is_array(), "{added}");
        assert!(found["result"]["content"].is_array(), "{found}");
        let count = state.call(&crate::Who::Owner, "count", json!({})).await.unwrap();
        assert_eq!(count.into_result().unwrap()["count"], 1);
    }

    fn timed_out(verb: &str) -> ApiError {
        let wait = std::time::Duration::from_millis(memory::CALL_TIMEOUT_MS);
        memory::timed_out(verb, wait)
    }
    /// The arguments a call runs with, after the catalogue repaired them.
    fn ran(tool: &str, args: Value) -> Value {
        match catalog().resolve(View::Local, tool, args.clone()) {
            Resolved::Call { args, .. } => args,
            Resolved::Refused(why) => panic!("{tool} {args}: refused: {why}"),
            Resolved::Unknown | Resolved::Retired(_) => panic!("{tool}: unknown"),
        }
    }
    fn refused(tool: &str, args: Value) -> String {
        match catalog().resolve(View::Local, tool, args.clone()) {
            Resolved::Refused(why) => why,
            _ => panic!("{tool} {args}: not refused"),
        }
    }
    fn apply_dispatch_fixes(args: &mut Value) {
        memory::prepare(args);
    }
    fn apply_response_fixes(verb: &str, value: &mut Value) {
        memory::finish(verb, value);
    }
    fn tool_names() -> Vec<String> {
        tool_defs()
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_string())
            .collect()
    }

    /// A verb that outlives the wait: the caller is told its write may
    /// have landed.
    #[test]
    fn a_timed_out_call_says_the_write_may_have_landed() {
        let message = timed_out("add").message;
        assert!(message.starts_with("add timed out after 25s"), "{message}");
        assert!(message.contains("may still have landed"), "{message}");
    }

    /// The 2026-10-04 Claude Code call: string-typed booleans, numbers and
    /// a lone id must reach the daemon as the schema's types.
    #[test]
    fn string_typed_args_take_the_schemas_types() {
        let args = ran(
            "memory_add",
            json!({
                "content": "x",
                "scope": "~/workspace/linggen/linggen",
                "summary": "s",
                "global": "TRUE",
                "replace_ids": "abc123"
            }),
        );
        assert_eq!(args["global"], json!(true));
        assert_eq!(args["replace_ids"], json!(["abc123"]));
        assert_eq!(args["scope"], json!("~/workspace/linggen/linggen"));
        assert_eq!(args["summary"], json!("s"));
        // Not a boolean in any spelling: refused, naming the field.
        let why = refused("memory_add", json!({"content": "x", "user_directed": "maybe"}));
        assert!(why.contains("`user_directed` must be a boolean"), "{why}");

        let search = ran("memory_search", json!({"query": "q", "limit": "5"}));
        assert_eq!(search["limit"], json!(5));
        let list = ran("memory_search", json!({"op": "list", "has_summary": "true", "offset": "10"}));
        assert_eq!(list["has_summary"], json!(true));
        assert_eq!(list["offset"], json!(10));

        let ids = ran("memory_add", json!({"content": "x", "replace_ids": "[\"a\",\"b\"]"}));
        assert_eq!(ids["replace_ids"], json!(["a", "b"]));
    }

    /// Params the REST DTO takes but the schema does not show (2026-10-05:
    /// `skip_dedup: "true"` was a 422): a boolean spelled as a string is
    /// a boolean; an advertised string stays as sent.
    #[test]
    fn unadvertised_string_booleans_become_booleans() {
        let args = ran(
            "memory_add",
            json!({
                "content": "true",
                "skip_dedup": "true",
                "force": "FALSE",
                "host": "codex",
                "source_session": "abc"
            }),
        );
        assert_eq!(args["skip_dedup"], json!(true));
        assert_eq!(args["force"], json!(false));
        assert_eq!(args["content"], json!("true"));
        assert_eq!(args["host"], json!("codex"));
        assert_eq!(args["source_session"], json!("abc"));
        let sent = ran("memory_add", json!({"content": "x", "skip_dedup": "true"}));
        let req: crate::http::memory::AddRequest = serde_json::from_value(sent).unwrap();
        assert!(req.skip_dedup);
    }

    /// A plain-text refusal from the route reaches the caller verbatim.
    #[tokio::test]
    async fn a_plain_text_refusal_is_reported_as_said() {
        let refusal = (
            StatusCode::UNPROCESSABLE_ENTITY,
            "Failed to deserialize the JSON body: global: invalid type",
        )
            .into_response();
        let err = read_answer("add", refusal).await.unwrap_err();
        assert!(err.message.contains("HTTP 422"), "{}", err.message);
        assert!(
            err.message.contains("global: invalid type"),
            "{}",
            err.message
        );
    }

    /// `until: ""` used to reach the RFC-3339 parser and crash it; empty
    /// arrays silently narrowed a query to nothing.
    #[test]
    fn soft_empty_fields_never_reach_the_daemon() {
        let mut args = json!({
            "query": "real",
            "until": "",
            "types": [],
            "tier": null,
            "limit": 5
        });
        apply_dispatch_fixes(&mut args);
        // Key order is serde_json's: sorted, or as inserted where a crate in
        // the build turns on `preserve_order` (the engine does; lancedb 0.41
        // does too). Which keys are left is what counts.
        let mut keys: Vec<_> = args.as_object().unwrap().keys().collect();
        keys.sort();
        assert_eq!(keys, ["limit", "query"]);
    }

    /// The episodic store is a separate table, so the tier is a routing
    /// decision on the wire, not a filter value.
    #[test]
    fn episodic_tier_becomes_a_routing_flag() {
        let mut args = json!({"content": "x", "tier": "episodic"});
        apply_dispatch_fixes(&mut args);
        assert_eq!(args["episodic"], json!(true));
        assert!(args.get("tier").is_none());

        // Any other tier stays a filter within the semantic store.
        let mut semantic = json!({"content": "x", "tier": "core"});
        apply_dispatch_fixes(&mut semantic);
        assert_eq!(semantic["tier"], json!("core"));
        assert!(semantic.get("episodic").is_none());
    }

    /// A sweep wants every past-TTL row. gpt-5.5 was observed filling these
    /// with hallucinated defaults, narrowing it to zero.
    #[test]
    fn a_ttl_sweep_is_not_narrowed_by_invented_filters() {
        let mut args = json!({
            "past_ttl": true,
            "type": "fact",
            "from": "user",
            "scope_root": "/keep/me"
        });
        apply_dispatch_fixes(&mut args);
        assert!(args.get("type").is_none());
        assert!(args.get("from").is_none());
        // A caller legitimately scoping by path keeps it.
        assert_eq!(args["scope_root"], json!("/keep/me"));

        // Not gated on the verb: the same shape on the wrong one is stripped.
        let mut wrong_verb = json!({"past_ttl": true, "type": "fact"});
        apply_dispatch_fixes(&mut wrong_verb);
        assert!(wrong_verb.get("type").is_none());
    }

    /// Three dream runs aborted claiming "store inconsistency" over a bare
    /// `removed:false`. The row is gone either way.
    #[test]
    fn deleting_an_absent_row_reads_as_success() {
        let mut resp = json!({"id": "abc", "removed": false});
        apply_response_fixes("delete", &mut resp);
        assert_eq!(resp["already_gone"], json!(true));
        assert!(resp["note"].as_str().unwrap().contains("treat as success"));

        // A real delete is left alone…
        let mut real = json!({"id": "abc", "removed": true});
        apply_response_fixes("delete", &mut real);
        assert!(real.get("already_gone").is_none());

        // …and so is every other verb's response.
        let mut search = json!({"removed": false});
        apply_response_fixes("search", &mut search);
        assert!(search.get("already_gone").is_none());
    }

    /// A verb nobody can reach is a capability the model cannot use — which
    /// is exactly how a verb once went missing while every other verb
    /// had a tool. Every verb the store routes is one branch of a published
    /// tool, and every branch runs a verb.
    #[test]
    fn every_route_is_a_branch_of_a_published_tool() {
        let names = tool_names();
        let reached: Vec<&str> = names
            .iter()
            .flat_map(|n| catalog().visible(View::Local, n))
            .map(|b| b.dispatch)
            .collect();
        for verb in [
            "search",
            "list",
            "session_start",
            "get",
            "add",
            "update",
            "delete",
            "days",
            "remember_day",
            "harvest_day",
            "sweep",
            "role",
            "chains",
            "cues",
            "tasks",
            "recall",
            "task_commit",
        ] {
            assert!(reached.contains(&verb), "verb `{verb}` is routable but no tool reaches it");
        }
        assert_eq!(reached.len(), 17, "{reached:?}");
    }

    /// One line added to a row, with its status: a field the tool's text
    /// shows for an update, and no other tool takes.
    #[test]
    fn an_update_takes_one_line_with_its_status() {
        let sent = json!({"id": "a", "status": "todo", "log_line": "is it still so?"});
        assert_eq!(ran("memory_update", sent.clone()), sent);
        let shows = |tool: &Value| tool["inputSchema"]["properties"].get("log_line").is_some();
        let with: Vec<Value> = tool_defs().into_iter().filter(shows).collect();
        assert_eq!(with.len(), 1);
        assert_eq!(with[0]["name"], "memory_update");
        let why = refused("memory_add", json!({"content": "x", "log_line": "y"}));
        assert!(why.contains("unknown field `log_line`"), "{why}");
    }

    /// An update answers which row and how it stands, never its whole text.
    #[test]
    fn an_updates_answer_leaves_the_rows_text_out() {
        let mut row = json!({"id": "a", "status": "active", "content": "Title\nlong\n[2026-12-30 10:00] a",
            "log": {"restored": ["[2026-12-30 10:00] a"], "top_changed": false}});
        apply_response_fixes("update", &mut row);
        assert_eq!(row, json!({"id": "a", "status": "active", "title": "Title",
            "log": {"restored": 1, "top_changed": false}}));
        let mut read = json!({"content": "Title\nlong"});
        apply_response_fixes("get", &mut read);
        assert_eq!(read["content"], "Title\nlong");
    }

    /// An op the review queue had: nothing runs, the agent is told what to
    /// call now.
    #[tokio::test]
    async fn a_gone_op_tells_the_agent_what_replaced_it() {
        let dir = tempfile::tempdir().unwrap();
        let state = crate::hosted::open_quiet_fake(dir.path(), String::new()).await.unwrap();
        let params = json!({"name": "memory_upkeep", "arguments": {"op": "issues"}});
        let said = handle_tools_call(&state, params).await.unwrap();
        assert_eq!(said["isError"], true);
        let text = said["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("memory_upkeep op=chains kind=solve"), "{text}");
    }

    /// Claude Code cuts server instructions at 2048 characters and drops the
    /// rest without a word. Past the cap, the rules at the end are the ones
    /// a CC session never sees.
    #[test]
    fn instructions_fit_claude_codes_cap() {
        let n = INSTRUCTIONS.chars().count();
        assert!(
            n <= 2048,
            "instructions are {n} characters; Claude Code keeps 2048"
        );
    }

    /// The tier rule is one constant (`ops::reminders::TIER_RULE`), said by
    /// this server's text and by the `tier` field a model fills; the repo
    /// check in the engine holds the rest of the surfaces to the same words.
    #[test]
    fn the_tier_rule_is_one_constant() {
        let rule = crate::ops::reminders::TIER_RULE;
        assert!(INSTRUCTIONS.contains(rule));
        let add = tool_defs().into_iter().find(|t| t["name"] == json!("memory_add")).unwrap();
        let tier = add["inputSchema"]["properties"]["tier"]["description"].as_str().unwrap().to_string();
        assert!(tier.contains(rule), "{tier}");
    }

    /// `from` was missing from the add schema, so every row a model wrote
    /// defaulted to the agent's — the user's own words included. `summary`
    /// is the agent's again (2026-12-17): shown on add and update.
    #[test]
    fn add_takes_from_scope_and_summary_and_no_retired_field() {
        let def = tool_defs()
            .into_iter()
            .find(|t| t["name"] == json!("memory_add"))
            .unwrap();
        let props = def["inputSchema"]["properties"].as_object().unwrap();
        for tool in ["memory_add", "memory_update"] {
            let def = tool_defs().into_iter().find(|t| t["name"] == json!(tool)).unwrap();
            assert!(def["inputSchema"]["properties"].as_object().unwrap().contains_key("summary"), "{tool}");
            assert!(def["description"].as_str().unwrap().contains("summary"), "{tool}");
        }
        for f in [
            "from",
            "scope",
            "summary",
            "cwd",
            "root",
            "source_session",
            "host",
            "occurred_at",
        ] {
            assert!(props.contains_key(f), "memory_add lacks {f}");
        }
        assert!(!props.contains_key("contexts"));
        // Gone 2026-12; a call naming one is refused (strict schemas).
        let texts = format!("{INSTRUCTIONS}{}", serde_json::to_string(&tool_defs()).unwrap());
        for gone in ["indexed", "outcome", "review_at", "derived (", "from=derived", "bump_"] {
            assert!(!texts.contains(gone), "an agent still reads `{gone}`");
        }
        let all = serde_json::to_string(&tool_defs()).unwrap();
        assert!(
            !all.contains("\"contexts\""),
            "a tool still advertises contexts"
        );
        assert!(!all.contains("\"tags\""), "a tool still advertises tags");
        assert!(!all.contains("\"hook\""), "a tool still advertises hook");
    }

    /// JSON with every object's keys sorted, so a fingerprint does not depend
    /// on whether a build preserves insertion order.
    fn canonical(v: &Value) -> String {
        match v {
            Value::Object(map) => {
                let mut keys: Vec<&String> = map.keys().collect();
                keys.sort();
                let fields: Vec<String> = keys
                    .iter()
                    .map(|k| format!("{}:{}", Value::String((*k).clone()), canonical(&map[*k])))
                    .collect();
                format!("{{{}}}", fields.join(","))
            }
            Value::Array(items) => {
                let items: Vec<String> = items.iter().map(canonical).collect();
                format!("[{}]", items.join(","))
            }
            other => other.to_string(),
        }
    }

    fn fingerprint(v: &Value) -> String {
        let mut h = crate::hash::Sha256::new();
        h.update(canonical(v).as_bytes());
        h.hex()[..16].to_string()
    }

    /// The six tools this server publishes to the engine's own agents,
    /// each with its whole definition (name, description, input schema)
    /// fingerprinted, and the server text: a change here is a change every
    /// agent of the engine sees.
    #[test]
    fn the_published_surface_is_locked() {
        let actual: Vec<(String, String)> = tool_defs()
            .iter()
            .map(|t| (t["name"].as_str().unwrap().to_string(), fingerprint(t)))
            .collect();
        let expected: &[(&str, &str)] = &[
            ("memory_search", "35ab37bbce64ac47"),
            ("memory_add", "f0d213dd4e9fd5ee"),
            ("memory_update", "235b1ddc9863d306"),
            ("memory_delete", "1237fd6a0622faa7"),
            ("memory_upkeep", "92efa39fb334f3a7"),
            ("task_get", "f27e4e113b742352"),
        ];
        let shown: Vec<String> = actual
            .iter()
            .map(|(n, f)| format!("(\"{n}\", \"{f}\"),"))
            .collect();
        let want: Vec<(String, String)> = expected
            .iter()
            .map(|(n, f)| (n.to_string(), f.to_string()))
            .collect();
        assert_eq!(actual, want, "actual:\n{}", shown.join("\n"));
        let text = fingerprint(&Value::String(INSTRUCTIONS.to_string()));
        assert_eq!(text, "22502aa8411e2dc1", "instructions changed: {text}");
    }

    /// `/mcp` publishes memory's six tools and nothing of the engine: no
    /// dream branch (a dream run from inside a run would delegate itself),
    /// no agent and no browser tool; `memory_upkeep` names the ten ops
    /// this server runs and no other.
    #[test]
    fn the_surface_is_memory_alone() {
        let defs = tool_defs();
        let names: Vec<&str> = defs.iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert_eq!(
            names,
            ["memory_search", "memory_add", "memory_update", "memory_delete", "memory_upkeep", "task_get"]
        );
        let upkeep = &defs[4]["inputSchema"]["properties"]["op"]["enum"];
        let ops: Vec<&str> = upkeep.as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
        assert_eq!(ops.len(), 10, "{ops:?}");
        let text = defs[4]["description"].as_str().unwrap();
        assert!(text.contains(&format!("Ops here: {}.", ops.join(", "))), "{text}");
        let all = serde_json::to_string(&defs).unwrap();
        for engine_only in ["dream_run", "dream_status", "agent_run", "browser_"] {
            assert!(!all.contains(engine_only), "the surface names {engine_only}");
        }
        for retired in catalog().retired() {
            let named = all.match_indices(retired.name).any(|(at, _)| {
                let next = all[at + retired.name.len()..].chars().next();
                !next.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
            });
            assert!(!named, "the surface names retired {}", retired.name);
        }
    }

    /// The catalogue's entry is the only place a tool's name decides
    /// anything: this server's dispatch keeps no name → verb list of its own.
    #[test]
    fn nothing_outside_the_catalogue_matches_on_a_tool_name() {
        let code = include_str!("mcp.rs").split("#[cfg(test)]").next().unwrap();
        let retired = catalog().retired().iter().map(|r| r.name.to_string());
        for name in tool_names().into_iter().chain(retired) {
            let arm = format!("\"{name}\" =>");
            assert!(!code.contains(&arm), "http/mcp.rs matches on {name}");
            let def = format!("\"name\": \"{name}\"");
            assert!(!code.contains(&def), "http/mcp.rs defines {name} itself");
        }
    }

    /// The routing rule whose loss started this: a role reaches core.
    #[test]
    fn instructions_route_a_role_to_core() {
        let core = INSTRUCTIONS
            .lines()
            .find(|l| l.starts_with("- core ("))
            .expect("a core tier line");
        assert!(core.contains("role/job"), "{core}");
    }
}
