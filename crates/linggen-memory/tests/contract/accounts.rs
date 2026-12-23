//! Memory follows the account. A row written while an account is signed in
//! at this machine is stamped with it — through the routes (the CLI, the
//! engine's door) and through memory's own MCP server (Linggen's sessions)
//! alike; a row written signed out carries none and is the home account's.
//! The home account reads its own rows and the unstamped ones; any other
//! account signed in here reads its own alone; upkeep is the home account's.

use crate::support::*;
use ling_mem::{Home, Machine, Person};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};

const HOME: &str = "u-home";
const OTHER: &str = "u-b";

/// Who this store's machine says is signed in, switchable mid-test.
struct At(Arc<Mutex<Machine>>);

impl At {
    fn on(m: &Mem) -> Self {
        let now = Arc::new(Mutex::new(Machine::default()));
        let answer = Arc::clone(&now);
        m.state
            .set_machine(Arc::new(move || answer.lock().unwrap().clone()));
        Self(now)
    }

    /// Signed in to `id` (none: signed out), with `HOME` latched as home.
    fn signed_in(&self, id: Option<&str>) {
        *self.0.lock().unwrap() = Machine {
            signed_in: id.map(|id| Person {
                id: id.into(),
                name: Some(format!("name of {id}")),
            }),
            home: Home::Account(HOME.into()),
        };
    }
}

fn id(v: &Value) -> String {
    v["id"].as_str().unwrap().to_string()
}

fn contents(rows: &Value) -> Vec<String> {
    let mut out: Vec<String> = rows
        .as_array()
        .unwrap_or_else(|| panic!("{rows}"))
        .iter()
        .map(|r| r["content"].as_str().unwrap().to_string())
        .collect();
    out.sort();
    out
}

/// A row added through memory's own MCP server — the door Linggen's
/// sessions reach memory by.
async fn mcp_add(m: &Mem, content: &str) -> Value {
    let env = m
        .mcp(
            "tools/call",
            json!({"name": "memory_add", "arguments": {"content": content}}),
        )
        .await;
    let text = env["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("{env}"));
    serde_json::from_str::<Value>(text).unwrap()["fact"].clone()
}

#[tokio::test]
async fn rows_are_stamped_with_the_account_signed_in_and_home_reads_old_ones() {
    let m = Mem::start().await;
    // A row from before accounts were stamped: no account.
    let old = m.add(json!({"content": "an old row"})).await;
    assert!(old.get("account_id").is_none(), "{old}");

    let at = At::on(&m);
    at.signed_in(Some(HOME));
    let routed = m
        .add(json!({"content": "written by a host", "account_id": "u-x"}))
        .await;
    assert_eq!(
        (routed["account_id"].clone(), routed["account_name"].clone()),
        (json!(HOME), json!("name of u-home"))
    );
    let session = mcp_add(&m, "written by a session").await;
    assert_eq!(session["account_id"], HOME, "{session}");

    at.signed_in(None);
    let signed_out = m.add(json!({"content": "written signed out"})).await;
    assert!(signed_out.get("account_id").is_none(), "{signed_out}");

    for who in [Some(HOME), None] {
        at.signed_in(who);
        let all = m.ok("list", json!({})).await;
        assert_eq!(
            contents(&all),
            [
                "an old row",
                "written by a host",
                "written by a session",
                "written signed out"
            ],
            "{who:?}"
        );
        assert_eq!(
            m.ok("get", json!({"id": id(&old)})).await["content"],
            "an old row"
        );
    }
}

#[tokio::test]
async fn another_account_and_home_never_see_each_others_rows() {
    let m = Mem::start().await;
    let at = At::on(&m);
    let old = m
        .add(json!({"content": "home keeps bees", "tier": "core", "user_directed": true}))
        .await;
    at.signed_in(Some(HOME));
    let homes = m
        .add(json!({"content": "home likes tea", "tier": "semantic", "user_directed": true}))
        .await;

    at.signed_in(Some(OTHER));
    let theirs = m
        .add(json!({"content": "b likes coffee", "tier": "core", "user_directed": true}))
        .await;
    assert_eq!(theirs["account_id"], OTHER);
    let staged = m.add(json!({"content": "b went running"})).await;
    assert_eq!(staged["account_id"], OTHER);

    // B: search, list, count, get, the session's core, stats — B's alone.
    let hits = m.ok("search", json!({"query": "home likes tea"})).await;
    assert!(
        contents(&hits).iter().all(|c| c.starts_with("b ")),
        "{hits}"
    );
    assert_eq!(
        contents(&m.ok("list", json!({})).await),
        ["b likes coffee", "b went running"]
    );
    assert_eq!(
        m.ok("count", json!({"all_accounts": true})).await["count"],
        2
    );
    assert_eq!(m.ok("count", json!({"episodic": true})).await["count"], 1);
    let start = m.ok("session_start", json!({})).await;
    assert_eq!(contents(&start["core"]), ["b likes coffee"]);
    let stats = m.ok("stats", json!({})).await;
    assert_eq!(stats["total"], 2, "{stats}");
    assert_eq!(
        stats["open_issues"],
        Value::Null,
        "the upkeep is home's: {stats}"
    );
    for row in [&old, &homes] {
        let (status, _) = m.call("get", json!({"id": id(row)})).await;
        assert_eq!(status, 404);
        let (status, _) = m
            .call("update", json!({"id": id(row), "summary": "s"}))
            .await;
        assert_eq!(status, 404);
        let gone = m.ok("delete", json!({"id": id(row)})).await;
        assert_eq!(gone["removed"], false);
        // Nor may B's write retire home's row.
        let (status, _) = m
            .call(
                "add",
                json!({"content": "b says tea", "replace_ids": [id(row)]}),
            )
            .await;
        assert_eq!(status, 404);
    }
    // Nor may B's forget reach home's rows.
    let forgot = m.ok("forget", json!({"tier": "semantic"})).await;
    assert_eq!(forgot["removed"], 0, "{forgot}");
    // A self-claimed scope is taken off.
    let claimed = m
        .ok(
            "list",
            json!({"account": HOME, "home": true, "all_accounts": true}),
        )
        .await;
    assert_eq!(contents(&claimed), ["b likes coffee", "b went running"]);

    // Back as home: none of B's.
    at.signed_in(Some(HOME));
    assert_eq!(
        contents(&m.ok("list", json!({})).await),
        ["home keeps bees", "home likes tea"]
    );
    let start = m.ok("session_start", json!({})).await;
    assert_eq!(contents(&start["core"]), ["home keeps bees"]);
    let hits = m.ok("search", json!({"query": "b likes coffee"})).await;
    assert!(
        contents(&hits).iter().all(|c| c.starts_with("home ")),
        "{hits}"
    );
    assert_eq!(m.ok("stats", json!({})).await["total"], 2);
    for row in [&theirs, &staged] {
        let (status, _) = m.call("get", json!({"id": id(row)})).await;
        assert_eq!(status, 404);
        let (status, _) = m
            .call("update", json!({"id": id(row), "summary": "s"}))
            .await;
        assert_eq!(status, 404);
        assert_eq!(
            m.ok("delete", json!({"id": id(row)})).await["removed"],
            false
        );
    }
    // Home's forget never reaches B's rows.
    let forgot = m
        .ok("forget", json!({"type": "fact", "episodic": true}))
        .await;
    assert_eq!(forgot["removed"], 0, "home has no staged rows: {forgot}");
    // The same words from home never merge into B's row.
    let again = m
        .ok(
            "add",
            json!({"content": "b likes coffee", "tier": "core", "user_directed": true}),
        )
        .await;
    assert_eq!(again["action"], "added", "{again}");
    // B's rows are all still there.
    at.signed_in(Some(OTHER));
    assert_eq!(m.ok("count", json!({})).await["count"], 2);
    assert_eq!(m.ok("count", json!({"episodic": true})).await["count"], 1);
}

#[tokio::test]
async fn upkeep_stays_with_the_home_account() {
    let m = Mem::start().await;
    let at = At::on(&m);
    let day = days_ago(3);
    at.signed_in(Some(HOME));
    let homes = m
        .add(json!({"content": "home hiked", "occurred_at": local_noon(&day)}))
        .await;
    at.signed_in(Some(OTHER));
    m.add(json!({"content": "b swam", "occurred_at": local_noon(&day)}))
        .await;
    m.add(
        json!({"content": "b notes", "type": "learned", "tier": "semantic", "user_directed": true}),
    )
    .await;

    // Another account runs no upkeep verb: the records are home's.
    for (verb, body) in [
        ("days", json!({})),
        ("remember_day", json!({"date": day, "page": "open"})),
        ("harvest_day", json!({"date": day})),
        ("sweep", json!({"dry_run": true})),
        ("chains", json!({"kind": "subject"})),
        ("issue_add", json!({"row_ids": [id(&homes)], "note": "n"})),
        ("accounts", json!({})),
        ("restamp", json!({"from": "device:x"})),
    ] {
        let (status, env) = m.call(verb, body).await;
        assert_eq!(
            (status, env["code"].clone()),
            (403, json!("FORBIDDEN")),
            "{verb}: {env}"
        );
    }

    // Home's passes see home's rows alone.
    at.signed_in(Some(HOME));
    let days = m.ok("days", json!({})).await;
    let rec = days["days"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["date"] == day)
        .unwrap_or_else(|| panic!("{days}"))
        .clone();
    assert_eq!(
        (rec["rows"].clone(), rec["unjudged"].clone()),
        (json!(1), json!(1)),
        "{rec}"
    );
    let page = m
        .ok("remember_day", json!({"date": day, "page": "open"}))
        .await;
    let ids: Vec<String> = page["rows"].as_array().unwrap().iter().map(id).collect();
    assert_eq!(ids, [id(&homes)]);
    let chains = m.ok("chains", json!({"kind": "subject"})).await;
    assert!(!chains.to_string().contains("b notes"), "{chains}");
    // The accounts listing names B, never home.
    let accounts = m.ok("accounts", json!({})).await;
    assert_eq!(accounts.as_array().unwrap().len(), 1, "{accounts}");
    assert_eq!(accounts[0]["account_id"], OTHER);
}

/// A replica's unstamped rows are its primary's home account's: the home
/// the primary named on the last pull decides, whatever this machine's own.
#[tokio::test]
async fn a_replicas_home_is_its_primarys() {
    let dir = tempfile::tempdir().unwrap();
    let file = json!({"primary": "192.168.1.5:9527", "token": "t", "primary_home": HOME});
    let path = dir.path().join("memory").join(".replica.json");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, file.to_string()).unwrap();
    let m = Mem::open(dir, "").await;
    m.state
        .store
        .insert(&[
            stamped("home's row", Some(HOME)),
            stamped("an old row", None),
            stamped("b's row", Some(OTHER)),
        ])
        .await
        .unwrap();
    let at = At::on(&m);
    // This machine never signed in: the primary's home is still the home.
    *at.0.lock().unwrap() = Machine::default();
    assert_eq!(
        contents(&m.ok("list", json!({})).await),
        ["an old row", "home's row"]
    );
    at.signed_in(Some(OTHER));
    assert_eq!(contents(&m.ok("list", json!({})).await), ["b's row"]);
}

fn stamped(content: &str, account: Option<&str>) -> ling_mem::memory::Memory {
    let mut row = ling_mem::memory::Memory::new(
        content,
        ling_mem::MemoryType::Fact,
        ling_mem::Origin::Agent,
    );
    row.tier = ling_mem::memory::Tier::Semantic;
    row.account_id = account.map(str::to_string);
    row.vector = Some(vec![0.0; ling_mem::memory::schema::VECTOR_DIM as usize]);
    row
}

/// A look-up by use or by time narrows what the caller may see; it opens
/// nothing of another account, and refuses a use that is not in the list.
#[tokio::test]
async fn a_look_up_by_use_shows_no_other_accounts_rows() {
    let m = Mem::start().await;
    let at = At::on(&m);
    let mut told = Vec::new();
    for (who, content) in [(HOME, "Alex moved to Oslo"), (OTHER, "Sam moved to Rome")] {
        at.signed_in(Some(who));
        let row = m
            .add(json!({"content": content, "from": "user", "occurred_at": "2026-06-01T09:00:00Z"}))
            .await;
        told.push(id(&row));
    }
    at.signed_in(Some(HOME));
    let handed = m.ok("cues", json!({})).await;
    assert_eq!(contents(&handed["rows"]), ["Alex moved to Oslo"]);
    let cue = |id: &str| json!({"id": id, "keywords": ["relocation"], "uses": ["taxes"]});
    let said = m
        .ok("cues", json!({"rows": [cue(&told[0]), cue(&told[1])]}))
        .await;
    assert_eq!(said["written"], json!([told[0]]), "{said}");
    assert_eq!(said["refused"][0]["id"], json!(told[1]), "{said}");

    let year = json!({"uses": ["taxes"], "happened_from": "2026-01-01", "happened_to": "2026-12-31"});
    assert_eq!(contents(&m.ok("list", year.clone()).await), ["Alex moved to Oslo"]);
    let mut asked = year.clone();
    asked["query"] = json!("anything to save");
    assert_eq!(contents(&m.ok("search", asked).await), ["Alex moved to Oslo"]);
    at.signed_in(Some(OTHER));
    assert_eq!(contents(&m.ok("list", year).await), Vec::<String>::new());

    at.signed_in(Some(HOME));
    let (status, env) = m.call("list", json!({"uses": ["astrology"]})).await;
    assert_eq!(status, 400, "{env}");
    assert!(env.to_string().contains("taxes"), "the answer names the list: {env}");
}
