//! Memory's MCP endpoint on the router (`/mcp`, the engine's own agents at
//! `/mem/mcp`). Its `tools/call` answers a verb as the store's own
//! `/api/memory/<verb>` route answers it, in-process.

use crate::support::*;
use serde_json::{json, Value};

/// A `tools/call`'s answer: the parsed JSON of its single text item.
async fn call(m: &Mem, tool: &str, args: Value) -> Value {
    let env = m
        .mcp("tools/call", json!({"name": tool, "arguments": args}))
        .await;
    let content = env["result"]["content"]
        .as_array()
        .unwrap_or_else(|| panic!("{env}"));
    assert_eq!(content.len(), 1, "{env}");
    assert_eq!(content[0]["type"], "text");
    serde_json::from_str(content[0]["text"].as_str().unwrap()).unwrap()
}

#[tokio::test]
async fn initialize_and_tools_list() {
    let m = Mem::start().await;
    let init = m.mcp("initialize", json!({})).await["result"].clone();
    assert_eq!(init["protocolVersion"], "2024-11-05");
    assert_eq!(init["capabilities"], json!({"tools": {}}));
    assert_eq!(
        init["serverInfo"],
        json!({"name": "memory", "version": env!("CARGO_PKG_VERSION")})
    );
    let n = init["instructions"].as_str().unwrap().chars().count();
    assert!(n > 500 && n <= 2048, "instructions are {n} chars");

    let tools = m.mcp("tools/list", json!({})).await["result"]["tools"].clone();
    let names: Vec<&str> = tools
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        ["memory_search", "memory_add", "memory_update", "memory_delete", "memory_upkeep", "task_get"]
    );
    for t in tools.as_array().unwrap() {
        assert!(
            t["description"].as_str().is_some_and(|d| !d.is_empty()),
            "{}",
            t["name"]
        );
        assert_eq!(t["inputSchema"]["type"], "object", "{}", t["name"]);
    }
}

/// The words of the releases before 2026-12 are no call's any more: the
/// door refuses each (no real users yet: no shims).
#[tokio::test]
async fn the_old_words_are_refused_at_the_door() {
    let m = Mem::start().await;
    for (tool, args) in [
        ("memory_add", json!({"content": "x", "indexed": true})),
        ("memory_add", json!({"content": "x", "from": "derived"})),
        ("memory_add", json!({"content": "x", "outcome": "positive"})),
        ("memory_update", json!({"id": "a", "bump_recalled": 1})),
        ("memory_update", json!({"id": "a", "review_at": "2027-01-01"})),
        ("memory_update", json!({"id": "a", "status": "solved"})),
        ("memory_search", json!({"op": "list", "indexed": true})),
    ] {
        let env = m.mcp("tools/call", json!({"name": tool, "arguments": args})).await;
        let refused = env["result"]["isError"] == json!(true) || env.get("error").is_some();
        assert!(refused, "{tool} {args}: {env}");
    }
}

/// Out of the index the way the tool's own text says it, and not by an
/// empty field a model filled in beside a real change.
#[tokio::test]
async fn an_empty_summary_takes_a_row_out_of_the_index() {
    let m = Mem::start().await;
    let rule = call(&m, "memory_add", json!({"content": "Alex signs commits", "summary": "sign commits", "tier": "semantic", "user_directed": true})).await;
    let id = &rule["fact"]["id"];
    let kept = call(&m, "memory_update", json!({"id": id, "type": "preference", "summary": "", "status": ""})).await;
    assert_eq!(kept["summary"], "sign commits");
    let out = call(&m, "memory_update", json!({"id": id, "summary": "", "content": ""})).await;
    assert!(out.get("summary").is_none(), "{out}");
    let row = call(&m, "memory_search", json!({"op": "get", "id": id})).await;
    assert_eq!(row["content"], "Alex signs commits", "{row}");
}

/// A task moved on by one line: the line is dated under the text, every
/// other word stays, the answer does not read the text back.
#[tokio::test]
async fn one_line_moves_a_task_on_and_keeps_every_word() {
    let m = Mem::start().await;
    let text = "Move the shop\nNow: plan written.\n[2026-12-09 10:00] Alex asked: \"to Wednesday\"";
    let task = call(&m, "memory_add", json!({"content": text, "status": "todo"})).await;
    let id = &task["fact"]["id"];
    let out = call(&m, "memory_update", json!({"id": id, "status": "active", "log_line": "the sign is up"})).await;
    assert_eq!((&out["title"], &out["status"]), (&json!("Move the shop"), &json!("active")), "{out}");
    assert!(out.get("content").is_none(), "{out}");
    let row = call(&m, "memory_search", json!({"op": "get", "id": id})).await;
    let (kept, line) = row["content"].as_str().unwrap().rsplit_once('\n').unwrap();
    assert_eq!(kept, text);
    assert!(line.starts_with("[20") && line.ends_with("] the sign is up"), "{line}");
    // The top corrected in the same call, without the older lines: they stay, the new one last.
    call(&m, "memory_update", json!({"id": id, "content": "Move the shop\nNow: open.", "log_line": "opened"})).await;
    let row = call(&m, "memory_search", json!({"op": "get", "id": id})).await;
    let lines: Vec<&str> = row["content"].as_str().unwrap().lines().collect();
    assert_eq!(lines[..3], ["Move the shop", "Now: open.", "[2026-12-09 10:00] Alex asked: \"to Wednesday\""], "{row}");
    assert!(lines.len() == 5 && lines[3].ends_with("] the sign is up") && lines[4].ends_with("] opened"), "{row}");
}

#[tokio::test]
async fn add_search_list_and_delete_through_tools_call() {
    let m = Mem::start().await;
    let added = call(
        &m,
        "memory_add",
        json!({"content": "Alex prefers green tea", "tier": "semantic", "user_directed": true}),
    )
    .await;
    assert_eq!(
        scrub(&added),
        json!({"action": "added", "fact": row("Alex prefers green tea", "fact", "semantic", "agent", json!({}))})
    );
    let id = added["fact"]["id"].clone();

    let hits = call(
        &m,
        "memory_search",
        json!({"query": "Alex prefers green tea"}),
    )
    .await;
    assert_eq!(hits.as_array().unwrap().len(), 1);
    assert_eq!(hits[0]["id"], id);
    assert!(hits[0].get("vector").is_none());

    let listed = call(&m, "memory_search", json!({"op": "list", "tier": "semantic", "limit": "5"})).await;
    assert_eq!(listed, json!([added["fact"]]));

    let removed = call(&m, "memory_delete", json!({"id": id})).await;
    assert_eq!(removed, json!({"id": id, "removed": true}));
    let again = call(&m, "memory_delete", json!({"id": id})).await;
    assert_eq!(
        again,
        json!({
            "id": id,
            "removed": false,
            "already_gone": true,
            "note": "row was already absent — treat as success; do not retry or verify",
        })
    );
}

/// `tier=episodic` is turned into the routing flag; on REST alone the
/// same body also lands episodic (the handler reads the tier too).
#[tokio::test]
async fn an_episodic_add_lands_in_the_staging_table() {
    let m = Mem::start().await;
    let added = call(
        &m,
        "memory_add",
        json!({"content": "Alex walked to the harbour", "tier": "episodic"}),
    )
    .await;
    assert_eq!(added["fact"]["tier"], "episodic");
    assert_eq!(m.ok("count", json!({"episodic": true})).await["count"], 1);
    let staged = call(
        &m,
        "memory_search",
        json!({"query": "Alex walked to the harbour", "tier": "episodic"}),
    )
    .await;
    assert_eq!(staged.as_array().unwrap().len(), 1);
    let curated = call(
        &m,
        "memory_search",
        json!({"query": "Alex walked to the harbour", "tier": "semantic"}),
    )
    .await;
    assert_eq!(curated, json!([]));
}

/// `memory_update {id, tier: "episodic"}` finds a semantic row wherever it
/// was written and moves it down, keeping its id (the tier is the
/// destination there, not a routing filter).
#[tokio::test]
async fn an_update_to_episodic_finds_a_semantic_row_and_moves_it() {
    let m = Mem::start().await;
    let added = call(
        &m,
        "memory_add",
        json!({"content": "Alex keeps bees", "tier": "semantic", "user_directed": true, "scope": "/opt/alex/bees"}),
    )
    .await;
    let id = added["fact"]["id"].clone();
    let moved = call(&m, "memory_update", json!({"id": id, "tier": "episodic"})).await;
    assert_eq!(moved["tier"], "episodic", "{moved}");
    assert_eq!(m.ok("count", json!({"episodic": true})).await["count"], 1);
}

/// Fields a model fills with "" or [] are dropped before the verb sees
/// them (a bare `until: ""` would otherwise be a date error).
#[tokio::test]
async fn a_soft_empty_search_is_a_plain_search() {
    let m = Mem::start().await;
    call(
        &m,
        "memory_add",
        json!({"content": "Alex keeps bees", "tier": "semantic", "user_directed": true}),
    )
    .await;
    let hits = call(
        &m,
        "memory_search",
        json!({"query": "Alex keeps bees", "type": "", "from": "", "until": "", "since": "", "apps": [], "tier": null}),
    )
    .await;
    assert_eq!(hits.as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn refusals_are_json_rpc_errors() {
    let m = Mem::start().await;
    let env = m
        .mcp(
            "tools/call",
            json!({"name": "memory_add", "arguments": {"content": " "}}),
        )
        .await;
    assert_eq!(
        env["error"],
        json!({"code": -32603, "message": "content must not be empty"})
    );
    let env = m
        .mcp(
            "tools/call",
            json!({"name": "memory_forget", "arguments": {}}),
        )
        .await;
    assert_eq!(
        env["error"],
        json!({"code": -32602, "message": "unknown tool: memory_forget"})
    );
    let env = m.mcp("tools/call", json!({})).await;
    assert_eq!(
        env["error"],
        json!({"code": -32602, "message": "tools/call requires `name`"})
    );
    let env = m.mcp("resources/list", json!({})).await;
    assert_eq!(
        env["error"],
        json!({"code": -32601, "message": "method not found: resources/list"})
    );
    // A notification (no id) is answered 204, no body.
    let note = m
        .post(
            "/mcp",
            json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        )
        .await;
    assert_eq!(note, (204, json!("")));
}

/// A folded `tools/call`: its parsed text, or the refusal it answered with
/// (`isError`), or its JSON-RPC error message.
async fn folded(m: &Mem, tool: &str, args: Value) -> Result<Value, String> {
    let env = m
        .mcp("tools/call", json!({"name": tool, "arguments": args}))
        .await;
    if let Some(message) = env["error"]["message"].as_str() {
        return Err(message.to_string());
    }
    let text = env["result"]["content"][0]["text"].as_str().unwrap_or_else(|| panic!("{env}"));
    if env["result"]["isError"] == json!(true) {
        return Err(format!("refused: {text}"));
    }
    Ok(serde_json::from_str(text).unwrap())
}

/// `/mcp`: the six tools, the server text, and the store's
/// work through them; a retired name is unknown (no alias), and nothing of
/// the engine — its dream branches, its agents — is reachable.
#[tokio::test]
async fn the_folded_surface_is_six_tools_and_memory_alone() {
    let m = Mem::start().await;
    let init = m.mcp("initialize", json!({})).await["result"].clone();
    assert!(init["instructions"].as_str().unwrap().contains("memory_search"), "{init}");
    let tools = m.mcp("tools/list", json!({})).await["result"]["tools"].clone();
    let names: Vec<&str> = tools.as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(
        names,
        ["memory_search", "memory_add", "memory_update", "memory_delete", "memory_upkeep", "task_get"]
    );

    let added = folded(&m, "memory_add", json!({"content": "Alex keeps bees", "tier": "semantic", "user_directed": true}))
        .await
        .unwrap();
    let id = added["fact"]["id"].clone();
    let hits = folded(&m, "memory_search", json!({"query": "Alex keeps bees"})).await.unwrap();
    assert_eq!(hits[0]["id"], id);
    let got = folded(&m, "memory_search", json!({"op": "get", "id": id})).await.unwrap();
    assert_eq!(got["content"], "Alex keeps bees");
    let listed = folded(&m, "memory_search", json!({"op": "list", "tier": "semantic"})).await.unwrap();
    assert_eq!(listed.as_array().unwrap().len(), 1);
    let days = folded(&m, "memory_upkeep", json!({"op": "days"})).await.unwrap();
    assert!(days.get("days").is_some(), "{days}");

    for retired in ["memory_get", "memory_list", "memory_days", "memory_sweep", "memory_dream_status"] {
        let why = folded(&m, retired, json!({"id": "x"})).await.unwrap_err();
        assert_eq!(why, format!("unknown tool: {retired}"));
    }
    for engine_only in ["agent_run", "browser_open", "memory_dream_run"] {
        let why = folded(&m, engine_only, json!({})).await.unwrap_err();
        assert_eq!(why, format!("unknown tool: {engine_only}"));
    }
    for op in ["dream_run", "dream_status"] {
        let why = folded(&m, "memory_upkeep", json!({"op": op})).await.unwrap_err();
        assert!(why.starts_with("refused:") && why.contains("is not one of"), "{why}");
    }
    let why = folded(&m, "memory_search", json!({"id": id})).await.unwrap_err();
    assert!(why.contains("op=\"get\""), "{why}");
    let why = folded(&m, "memory_add", json!({"content": " "})).await.unwrap_err();
    assert_eq!(why, "content must not be empty", "the store's own refusal");
}

/// The hooks and the engine's recall read `status` off a `memory_search`
/// answer: an open row arrives with `status: "todo"`, an ordinary one
/// without the field.
#[tokio::test]
async fn a_searched_row_carries_its_status() {
    let m = Mem::start().await;
    call(
        &m,
        "memory_add",
        json!({"content": "move the vet visit to Wednesday\n[2026-12-01] asked on Monday", "status": "todo"}),
    )
    .await;
    call(&m, "memory_add", json!({"content": "Alex keeps goats"})).await;
    let hits = call(&m, "memory_search", json!({"query": "Alex keeps goats; move the vet visit to Wednesday", "limit": 10, "min_score": 0})).await;
    let hit = |word: &str| {
        hits.as_array()
            .unwrap()
            .iter()
            .find(|h| h["content"].as_str().unwrap().contains(word))
            .unwrap_or_else(|| panic!("{word} not in {hits}"))
            .clone()
    };
    assert_eq!(hit("vet visit")["status"], "todo", "{hits}");
    assert!(hit("goats").get("status").is_none(), "{hits}");
}
