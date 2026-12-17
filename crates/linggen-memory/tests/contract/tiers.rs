//! Who may put a row in long-term memory: the person's "remember this"
//! (`user_directed`) and the nightly dream (`dream`, stamped by the engine
//! for its `memory` agent). Anything else lands episodic, whoever's words it
//! carries, and its answer says so without teaching a retry flag.

use crate::support::*;
use serde_json::{json, Value};

fn id(v: &Value) -> String {
    v["id"].as_str().unwrap().to_string()
}

async fn tier_of(m: &Mem, row: &Value) -> String {
    m.ok("get", json!({"id": id(row)})).await["tier"]
        .as_str()
        .unwrap()
        .to_string()
}

/// A release decision in the user's own words, an agent's note, a derived
/// guess: each asks for long-term and gets the staging tier, with the one
/// plain line. Nothing reaches the long-term table.
#[tokio::test]
async fn a_write_without_a_warrant_lands_episodic_and_says_so() {
    let m = Mem::start().await;
    for from in ["user", "agent", "derived"] {
        for tier in ["semantic", "core"] {
            let data = m
                .ok(
                    "add",
                    json!({"content": format!("go ahead with the plan {from} {tier}"), "from": from, "tier": tier}),
                )
                .await;
            assert_eq!(data["fact"]["tier"], "episodic", "{from} {tier}: {data}");
            let line = data["placed"].as_str().unwrap();
            assert_eq!(
                line,
                "episodic: the nightly dream decides what becomes long-term"
            );
            assert!(
                !line.contains("user_directed"),
                "teaches no retry flag: {line}"
            );
        }
    }
    assert_eq!(m.state.store.count().await.unwrap(), 0);
}

#[tokio::test]
async fn the_persons_remember_this_and_the_dream_go_straight_in() {
    let m = Mem::start().await;
    for (flag, tier) in [
        ("user_directed", "semantic"),
        ("user_directed", "core"),
        ("dream", "semantic"),
        ("dream", "core"),
    ] {
        let data = m
            .ok("add", json!({"content": format!("Alex keeps bees ({flag} {tier})"), "from": "user", "tier": tier, flag: true}))
            .await;
        assert_eq!(data["fact"]["tier"], tier, "{flag}: {data}");
        assert!(data.get("placed").is_none(), "{data}");
    }
    assert_eq!(m.state.store.count().await.unwrap(), 4);
    // A flag that is false is no warrant.
    let data = m
        .ok("add", json!({"content": "Alex keeps ducks", "tier": "semantic", "user_directed": false, "dream": false}))
        .await;
    assert_eq!(data["fact"]["tier"], "episodic");
}

/// The plugin's door is memory's MCP door: the person's "remember this"
/// reaches long-term through it, an agent's plain ask does not, and no
/// model is shown the dream's field.
#[tokio::test]
async fn the_mcp_door_takes_the_persons_remember_this_and_hides_the_dreams_field() {
    let m = Mem::start().await;
    let call = |args: Value| {
        let m = &m;
        async move {
            let env = m
                .mcp(
                    "tools/call",
                    json!({"name": "memory_add", "arguments": args}),
                )
                .await;
            let text = env["result"]["content"][0]["text"]
                .as_str()
                .unwrap_or_else(|| panic!("{env}"))
                .to_string();
            serde_json::from_str::<Value>(&text).unwrap_or_else(|_| panic!("{text}"))
        }
    };
    let said = call(json!({"content": "Alex takes tea black", "from": "user", "tier": "semantic", "user_directed": true})).await;
    assert_eq!(said["fact"]["tier"], "semantic", "{said}");
    let asked =
        call(json!({"content": "Ship 3.0 on Friday", "from": "user", "tier": "semantic"})).await;
    assert_eq!(asked["fact"]["tier"], "episodic", "{asked}");
    assert!(asked["placed"].is_string());

    let listed = m.mcp("tools/list", json!({})).await;
    for tool in listed["result"]["tools"].as_array().unwrap() {
        let props = &tool["inputSchema"]["properties"];
        assert!(props.get("dream").is_none(), "{} shows dream", tool["name"]);
    }
}

#[tokio::test]
async fn a_summary_alone_does_not_raise_a_row() {
    let m = Mem::start().await;
    let rule = m
        .ok("add", json!({"content": "Always run the tests first", "summary": "tests first", "from": "user"}))
        .await;
    assert_eq!(rule["fact"]["tier"], "episodic", "{rule}");
    // A short-term row takes no index line, and the answer says why.
    assert!(rule["fact"].get("summary").is_none(), "{rule}");
    assert_eq!(rule["summary_note"], "summary not taken: only a long-term row has an index line");
    assert!(
        rule.get("placed").is_none(),
        "nothing asked, nothing moved: {rule}"
    );
    assert_eq!(m.state.store.count().await.unwrap(), 0);
}

#[tokio::test]
async fn a_raise_by_update_needs_the_same_warrant() {
    let m = Mem::start().await;
    let staged = m.add(json!({"content": "Alex prefers tea"})).await;
    let refused = m
        .call("update", json!({"id": id(&staged), "tier": "semantic"}))
        .await;
    assert_eq!(refused.0, 400, "{refused:?}");
    let why = refused.1["error"].as_str().unwrap();
    assert!(
        why.contains("the nightly dream decides what becomes long-term"),
        "{why}"
    );
    assert!(!why.contains("user_directed"), "{why}");
    assert_eq!(tier_of(&m, &staged).await, "episodic");
    // A lie about the flag's value is no warrant either.
    let refused = m
        .call(
            "update",
            json!({"id": id(&staged), "tier": "core", "user_directed": false}),
        )
        .await;
    assert_eq!(refused.0, 400);

    for flag in ["user_directed", "dream"] {
        let row = m
            .add(json!({"content": format!("Alex prefers tea ({flag})")}))
            .await;
        let up = m
            .ok(
                "update",
                json!({"id": id(&row), "tier": "semantic", flag: true}),
            )
            .await;
        assert_eq!(up["tier"], "semantic", "{flag}");
        assert_eq!(tier_of(&m, &row).await, "semantic");
    }
    // Moving down, and edits that raise nothing, need none.
    let long_term = m
        .add(json!({"content": "Alex keeps bees", "tier": "semantic", "user_directed": true}))
        .await;
    let down = m
        .ok("update", json!({"id": id(&long_term), "tier": "episodic"}))
        .await;
    assert_eq!(down["tier"], "episodic");
    let note = m
        .ok("update", json!({"id": id(&staged), "type": "preference"}))
        .await;
    assert_eq!(note["type"], "preference");
    // A raise still meets the cap.
    let over = m.add(json!({"content": "x".repeat(601)})).await;
    let capped = m
        .call(
            "update",
            json!({"id": id(&over), "tier": "semantic", "dream": true}),
        )
        .await;
    assert_eq!(capped.0, 400);
    assert!(capped.1["error"]
        .as_str()
        .unwrap()
        .contains("too long for semantic: 601 characters, the limit is 600."));
}

#[tokio::test]
async fn an_import_stages_every_row_it_has_no_warrant_for() {
    let m = Mem::start().await;
    let out = m
        .ok(
            "add_batch",
            json!({"facts": [
                {"content": "imported plan", "tier": "semantic"},
                {"content": "imported core", "tier": "core", "from": "user"},
                {"content": "told to keep this", "tier": "semantic", "user_directed": true},
            ]}),
        )
        .await;
    let tiers: Vec<&str> = out["facts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["tier"].as_str().unwrap())
        .collect();
    assert_eq!(
        tiers,
        ["semantic", "episodic", "episodic"],
        "long-term first, then staged: {out}"
    );
    assert_eq!(m.state.store.count().await.unwrap(), 1);
}

/// A merge into long-term rows keeps their tier with no warrant; asking for
/// more than they had gets what they had.
#[tokio::test]
async fn a_replacement_keeps_its_losers_tier_and_cannot_raise_it() {
    let m = Mem::start().await;
    let old = m
        .add(json!({"content": "Alex uses vim", "tier": "semantic", "dream": true}))
        .await;
    let kept = m
        .ok(
            "add",
            json!({"content": "Alex edits in helix", "replace_ids": [id(&old)]}),
        )
        .await;
    assert_eq!(kept["fact"]["tier"], "semantic", "{kept}");
    assert!(kept.get("placed").is_none(), "{kept}");
    let asked_more = m
        .ok("add", json!({"content": "Alex edits in zed", "replace_ids": [id(&kept["fact"])], "tier": "core"}))
        .await;
    assert_eq!(asked_more["fact"]["tier"], "semantic", "{asked_more}");
    assert!(asked_more["placed"].is_string());
    // Moving down stays one explicit word.
    let down = m
        .ok("add", json!({"content": "Alex edits in vim again", "replace_ids": [id(&asked_more["fact"])], "tier": "episodic"}))
        .await;
    assert_eq!(down["fact"]["tier"], "episodic");
}

/// The dream's own work, end to end through the verbs it uses: it opens a
/// page, promotes the row it judged durable (as `agents/memory.md` writes
/// it), checkpoints, and the row IS long-term and counted. The same
/// promotion without the dream's warrant leaves the row short-term and the
/// day's promoted count at nothing — what a missing engine stamp would do.
#[tokio::test]
async fn a_dream_page_promotes_a_row_and_it_is_long_term() {
    for stamped in [true, false] {
        let m = Mem::start().await;
        let old = days_ago(40);
        let row = m
            .add(json!({"content": "Alex keeps bees", "from": "user", "occurred_at": local_noon(&old)}))
            .await;
        let page = m
            .ok("remember_day", json!({"date": old, "page": "open"}))
            .await;
        assert_eq!(page["rows"][0]["id"], json!(id(&row)));
        let mut promote = json!({"content": "Alex keeps bees", "type": "fact", "from": "user", "tier": "semantic",
            "occurred_at": local_noon(&old)});
        if stamped {
            promote["dream"] = json!(true);
        }
        let data = m.ok("add", promote).await;
        let done = m
            .ok(
                "remember_day",
                json!({"date": old, "page": "done", "page_no": page["page_no"]}),
            )
            .await;
        if stamped {
            assert_eq!(data["fact"]["tier"], "semantic", "{data}");
            assert_eq!(done["promoted"], 1, "{done}");
            assert_eq!(m.state.store.count().await.unwrap(), 1);
        } else {
            assert!(data["placed"].is_string(), "{data}");
            assert_eq!(done["promoted"], 0, "{done}");
            assert_eq!(
                m.state.store.count().await.unwrap(),
                0,
                "nothing reached long-term"
            );
        }
    }
}
