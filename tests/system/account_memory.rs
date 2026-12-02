//! Memory follows the account (doc/memory-spec.md § Accounts), on a real
//! engine: a row reaching memory while an account is signed in at this Mac
//! is stamped with it — through the plugin hosts' door (`/mcp`) and through
//! the door Linggen's own sessions use (`/mem/mcp`) alike; signed out, it
//! carries none. The home account reads its rows and the unstamped ones;
//! another account signed in here reads its own alone, and the status says
//! whose. The accounts are invented ids.

use crate::support::{Setup, World};
use serde_json::{json, Value};

fn sign_in(w: &World, id: Option<&str>) {
    let file = w.home.linggen_home().join("account.toml");
    match id {
        Some(id) => std::fs::write(
            file,
            format!(
                "api_token = \"test-token\"\nuser_id = \"{id}\"\nuser_name = \"name of {id}\"\n"
            ),
        )
        .expect("sign in"),
        None => {
            let _ = std::fs::remove_file(file);
        }
    }
}

/// A memory tool at `door`: its text, parsed.
async fn tool(w: &World, door: &str, name: &str, args: Value) -> Value {
    let rpc = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": name, "arguments": args}});
    let res = w.api.post(door, rpc).await;
    let text = res["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("{door} {name}: {res}"));
    serde_json::from_str(text).unwrap_or_else(|_| Value::String(text.to_string()))
}

async fn add(w: &World, door: &str, content: &str) -> Value {
    let answer = tool(w, door, "memory_add", json!({"content": content})).await;
    assert!(answer["fact"].is_object(), "{door}: {answer}");
    answer["fact"].clone()
}

/// What `memory_search op=list` shows the account signed in now.
async fn listed(w: &World) -> Vec<String> {
    let rows = tool(
        w,
        "/mcp",
        "memory_search",
        json!({"op": "list", "limit": 100}),
    )
    .await;
    let mut out: Vec<String> = rows
        .as_array()
        .unwrap_or_else(|| panic!("{rows}"))
        .iter()
        .map(|r| r["content"].as_str().unwrap().to_string())
        .collect();
    out.sort();
    out
}

#[tokio::test]
async fn memory_follows_the_account_signed_in_at_this_mac() {
    if !crate::support::memory::embedder_available() {
        crate::support::skipped(
            "memory_follows_the_account_signed_in_at_this_mac",
            "no embedding model",
        );
        return;
    }
    let w = World::start(Setup {
        embedder: true,
        ..Setup::default()
    })
    .await;

    // Signed out, never signed in: no account on the row.
    let old = add(&w, "/mcp", "an old row").await;
    assert!(old.get("account_id").is_none(), "{old}");
    let status = tool(&w, "/mcp", "memory_upkeep", json!({"op": "dream_status"})).await;
    assert_eq!(
        status["account"], "no account signed in; rows are this Mac's home account's",
        "{status}"
    );

    // The home account: the plugin hosts' door and the sessions' door both
    // stamp it, and it reads the old unstamped row too.
    sign_in(&w, Some("u-home"));
    let host = add(&w, "/mcp", "home via a plugin host").await;
    assert_eq!(host["account_id"], "u-home", "{host}");
    let session = add(&w, "/mem/mcp", "home via a session").await;
    assert_eq!(session["account_id"], "u-home", "{session}");
    assert_eq!(
        listed(&w).await,
        ["an old row", "home via a plugin host", "home via a session"]
    );
    let status = tool(&w, "/mcp", "memory_upkeep", json!({"op": "dream_status"})).await;
    assert_eq!(status["account"], "name of u-home", "{status}");

    // Another account at this Mac: its own rows alone; no upkeep.
    sign_in(&w, Some("u-b"));
    let theirs = add(&w, "/mcp", "b via a plugin host").await;
    assert_eq!(theirs["account_id"], "u-b", "{theirs}");
    assert_eq!(listed(&w).await, ["b via a plugin host"]);
    let hits = tool(
        &w,
        "/mcp",
        "memory_search",
        json!({"query": "home via a plugin host"}),
    )
    .await;
    assert!(!hits.to_string().contains("home via"), "{hits}");
    let got = tool(
        &w,
        "/mcp",
        "memory_search",
        json!({"op": "get", "id": host["id"]}),
    )
    .await;
    assert!(!got.to_string().contains("home via"), "{got}");
    let status = tool(&w, "/mcp", "memory_upkeep", json!({"op": "dream_status"})).await;
    assert_eq!(
        status["account"], "name of u-b (not this Mac's home account: its own rows only)",
        "{status}"
    );
    assert!(status.get("total_days").is_none(), "{status}");

    // Signed out with a home latched: the home account's rows again, and
    // a new row carries no account.
    sign_in(&w, None);
    let out = add(&w, "/mcp", "written signed out").await;
    assert!(out.get("account_id").is_none(), "{out}");
    assert_eq!(
        listed(&w).await,
        [
            "an old row",
            "home via a plugin host",
            "home via a session",
            "written signed out"
        ]
    );
}
