//! All data follows the account (doc/product-spec.md design principle 9):
//! this Mac's own use of an app carries the account it is signed in to. The
//! first account it signs in to is its home and reaches every app; another
//! account signed in at this Mac reaches only an app that keeps its data per
//! account (`data: per-account`), and is refused `not_your_app` at every
//! other app's door. The home account signed in again reaches them all.
//!
//! The apps here are made up and installed by the test, beside the fixture's
//! `dice`; the accounts are invented ids, and the site is a closed port.

use crate::app_index::{action, install_app_with};
use crate::support::model::Agent;
use crate::support::{text, tool, Setup, World};
use serde_json::{json, Value};

fn sign_in(w: &World, id: &str) {
    std::fs::write(
        w.home.linggen_home().join("account.toml"),
        format!("api_token = \"test-token\"\nuser_id = \"{id}\"\n"),
    )
    .expect("sign in");
}

/// The MCP door's `app` tool: its text, and whether it was an error.
async fn app_tool(w: &World, args: Value) -> (String, bool) {
    let rpc = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "app", "arguments": args}});
    let res = w.api.post("/mcp", rpc).await;
    let text = res["result"]["content"][0]["text"].as_str().unwrap_or_default().to_string();
    (text, res["result"]["isError"] == json!(true))
}

fn read_ledger() -> Value {
    json!({"op": "call", "app": "ledger", "action": "Read", "args": {}})
}

/// The names `GET /api/skills` lists.
async fn listed(w: &World) -> Vec<String> {
    let skills = w.api.get("/api/skills").await;
    let names = skills.as_array().cloned().unwrap_or_default();
    names
        .iter()
        .filter_map(|s| s["name"].as_str().map(str::to_string))
        .collect()
}

#[tokio::test]
async fn at_this_mac_an_app_follows_the_account_signed_in() {
    let mut setup = Setup::default();
    setup.env = vec![("LINGGEN_SITE_URL", "http://127.0.0.1:9".to_string())];
    let w = World::start(setup).await;
    sign_in(&w, "u-home");
    let read = action("Read", "read", true, "echo read");
    install_app_with(&w, "diary", "Keeps a diary.", "data: per-account\n", &read).await;
    install_app_with(&w, "ledger", "Keeps the accounts.", "", &read).await;

    // The home account, latched at its first use: every app.
    let (status, _) = w.api.call("GET", "/apps/dice/index.html").await;
    assert_eq!(status, 200, "the home account opens dice");
    let latch = std::fs::read_to_string(w.home.linggen_home().join("accounts/home.json"))
        .expect("the home account is latched");
    assert_eq!(serde_json::from_str::<Value>(&latch).unwrap(), json!({"account": "u-home"}));
    let names = listed(&w).await;
    assert!(names.iter().any(|n| n == "ledger") && names.iter().any(|n| n == "diary"), "{names:?}");

    // Another account at this Mac: the ledger is the home account's alone.
    sign_in(&w, "u-other");
    let refused = json!({"error": "not_your_app", "app": "ledger"});
    assert_eq!(w.api.call("GET", "/api/skill-sync/ledger/items").await, (403, refused.clone()));
    assert_eq!(w.api.call("GET", "/apps/ledger/index.html").await, (403, refused.clone()));
    let launch = w.api.post_with_status("/api/apps/launch", json!({"skill": "ledger"})).await;
    assert_eq!(launch, (403, refused), "a door that names its app in the body");
    // An app that keeps its data per account is theirs too; its sync door
    // passes to this account's own place of the sync store
    // (`account_stores`), and answers as the app has it: it declares no sync.
    let sync = w.api.call("GET", "/api/skill-sync/diary/items").await;
    assert_eq!(sync.0, 404, "{sync:?}");
    let names = listed(&w).await;
    assert!(!names.iter().any(|n| n == "ledger") && names.iter().any(|n| n == "diary"), "{names:?}");
    let (text, error) = app_tool(&w, read_ledger()).await;
    assert!(error && text.contains("not one of the apps you may use"), "{text}");
    let (text, _) = app_tool(&w, json!({"op": "list"})).await;
    assert!(!text.contains("ledger:") && text.contains("diary:"), "{text}");
    let latch_after = std::fs::read_to_string(w.home.linggen_home().join("accounts/home.json")).unwrap();
    assert_eq!(latch_after, latch, "a second account never adopts");

    // The home account signs in again: every app, where it was.
    sign_in(&w, "u-home");
    let (status, _) = w.api.call("GET", "/apps/dice/index.html").await;
    assert_eq!(status, 200);
    let (_, body) = w.api.call("GET", "/api/skill-sync/ledger/items").await;
    assert_ne!(body["error"], "not_your_app");
    let (text, error) = app_tool(&w, read_ledger()).await;
    assert!(!error && text.contains("read"), "{text}");
}

/// A made-up linggen.dev that keeps every path it is asked for.
async fn recording_site() -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
    let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let kept = asked.clone();
    let app = axum::Router::new().fallback(move |req: axum::extract::Request| {
        let kept = kept.clone();
        async move {
            kept.lock().unwrap().push(req.uri().path().to_string());
            (axum::http::StatusCode::NOT_FOUND, "nothing here")
        }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind site");
    let url = format!("http://{}", listener.local_addr().expect("site addr"));
    tokio::spawn(async move { axum::serve(listener, app).await });
    (url, asked)
}

/// What runs inside the engine for this Mac's own use follows the account
/// signed in too. Signed in to another account, a turn's tool reaches no
/// app the home account keeps — `AppTool`, the Skill tool and `RunApp` are
/// refused `not_your_app`, and nothing is written in the app's folder. An
/// app that keeps its data per account runs on that account's own root —
/// its page's door and its shell command write there, never in the app's
/// folder — and its cloud facts are that account's own; nothing of a save
/// is asked of the site. The home account signed in again runs the app's
/// action as before.
#[tokio::test]
async fn inside_the_engine_an_app_follows_the_account_signed_in() {
    let (site, asked) = recording_site().await;
    let calls = vec![
        tool("AppTool", json!({"app": "ledger", "tool": "Write", "args": {"what": "x"}})),
        tool("Skill", json!({"skill": "ledger"})),
        tool("RunApp", json!({"skill": "ledger"})),
        text("Done."),
    ];
    let mut setup = Setup::default().script(Agent::Ling, calls);
    setup.env = vec![("LINGGEN_SITE_URL", site)];
    let w = World::start(setup).await;
    sign_in(&w, "u-home");
    // Where the engine says this account's data is (`LINGGEN_APP_DATA`).
    let write = action("Write", "edit", true, "mkdir -p $LINGGEN_APP_DATA && echo x > $LINGGEN_APP_DATA/written");
    let cloud = "cloud:\n  save: data/state.json\n";
    install_app_with(&w, "ledger", "Keeps the accounts.", cloud, &write).await;
    install_app_with(&w, "diary", "Keeps a diary.", &format!("data: per-account\n{cloud}"), &write).await;
    let (status, _) = w.api.call("GET", "/apps/dice/index.html").await;
    assert_eq!(status, 200, "the home account is latched");
    let written = |app: &str| w.home.linggen_home().join(format!("skills/{app}/data/written"));
    let own = |folder: &str| w.home.linggen_home().join(format!("accounts/{folder}/apps/diary/data/written"));

    sign_in(&w, "u-other");
    let sid = w.api.create_session(json!({"title": "Chat"})).await;
    w.turn(&sid, &w.work(), "Write it down.", Agent::Ling).await;
    let seen = w.model.calls_of(Agent::Ling);
    assert_eq!(seen.len(), 4, "three refused calls and the answer");
    for (i, call) in seen.iter().enumerate().skip(1) {
        assert!(call.text().contains("not_your_app: ledger"), "call {i}: {}", call.text());
    }
    assert!(!written("ledger").exists(), "nothing ran in the ledger's folder");

    // The diary's cloud, as its own account has it: signed in here.
    let (status, cloud) = w.api.call("GET", "/api/skill-cloud/diary").await;
    assert_eq!((status, &cloud["signed_in"]), (200, &json!(true)), "{cloud}");
    let (status, body) = w.api.post_with_status("/api/skills/diary/tools/Write", json!({"what": "x"})).await;
    assert_eq!((status, &body["exit_code"]), (200, &json!(0)), "{body}");
    assert!(own("u-other").exists(), "the page's door wrote in the account's own root");
    std::fs::remove_file(own("u-other")).unwrap();
    let shell = |app: &str| json!({"project_root": w.work(), "command": "mkdir -p $LINGGEN_APP_DATA && touch $LINGGEN_APP_DATA/written", "skill_name": app});
    let (status, body) = w.api.post_with_status("/api/bash", shell("diary")).await;
    assert_eq!((status, &body["exit_code"]), (200, &json!(0)), "{body}");
    assert!(own("u-other").exists(), "the shell command wrote in the account's own root");
    let ledger = json!({"error": "not_your_app", "app": "ledger"});
    assert_eq!(w.api.post_with_status("/api/bash", shell("ledger")).await, (403, ledger.clone()));
    assert!(!written("diary").exists(), "nothing ran in the diary's folder");
    assert!(!written("ledger").exists(), "nothing ran in the ledger's folder");

    // Signed out once a home is latched: another account like any other.
    // The diary keeps a cloud, so its action asks for a sign-in first.
    std::fs::remove_file(w.home.linggen_home().join("account.toml")).expect("sign out");
    let (status, _) = w.api.post_with_status("/api/skills/diary/tools/Write", json!({"what": "x"})).await;
    assert_eq!(status, 401);
    assert_eq!(w.api.post_with_status("/api/bash", shell("ledger")).await, (403, ledger));
    let signed_out = json!({"signed_in": false, "meter": null, "save": null});
    assert_eq!(w.api.call("GET", "/api/skill-cloud/diary").await, (200, signed_out));
    assert!(!written("diary").exists() && !written("ledger").exists(), "nothing ran signed out");
    assert!(!own("local").exists(), "nothing ran in the signed-out Mac's root");
    let saves: Vec<String> = asked.lock().unwrap().iter().filter(|p| p.contains("ledger") || p.contains("diary")).cloned().collect();
    assert!(saves.is_empty(), "a save was asked of the site: {saves:?}");

    sign_in(&w, "u-home");
    let (status, body) = w.api.post_with_status("/api/skills/ledger/tools/Write", json!({"what": "x"})).await;
    assert_eq!((status, &body["exit_code"]), (200, &json!(0)), "{body}");
    assert!(written("ledger").exists(), "the home account runs it as before");
    // And its save is brought into step with the site, as before: the site
    // was listening all along, so its silence above is a refusal.
    w.api.post_with_status("/api/skill-cloud/ledger/sync", json!({})).await;
    let asked_now = asked.lock().unwrap().clone();
    assert!(asked_now.iter().any(|p| p == "/api/saves/ledger"), "the home account's sync: {asked_now:?}");
    w.assert_all_scripted();
}

/// Every file under `dir`, by its path inside it, with its bytes.
fn snapshot(dir: &std::path::Path) -> std::collections::BTreeMap<String, Vec<u8>> {
    let mut out = std::collections::BTreeMap::new();
    let mut todo = vec![dir.to_path_buf()];
    while let Some(at) = todo.pop() {
        for entry in std::fs::read_dir(&at).expect("read dir").flatten() {
            let path = entry.path();
            if path.is_dir() {
                todo.push(path);
            } else {
                let rel = path.strip_prefix(dir).unwrap().to_string_lossy().to_string();
                out.insert(rel, std::fs::read(&path).expect("read file"));
            }
        }
    }
    out
}

/// A tool of dice run through its page's door: its output, parsed.
async fn dice(w: &World, tool: &str, args: Value) -> Value {
    let (status, body) = w.api.post_with_status(&format!("/api/skills/dice/tools/{tool}"), args).await;
    assert_eq!((status, &body["exit_code"]), (200, &json!(0)), "{tool}: {body}");
    serde_json::from_str(body["stdout"].as_str().unwrap_or_default()).expect("the table as JSON")
}

/// What a command at dice's place is told: its data, its quests, its sync.
async fn told_at_dice(w: &World) -> String {
    let command = "printf '%s|%s|%s' \"$LINGGEN_APP_DATA\" \"$LINGGEN_QUESTS_DIR\" \"${LINGGEN_SYNC_DIR-none}\"";
    let body = json!({"project_root": w.work(), "command": command, "skill_name": "dice"});
    let (status, body) = w.api.post_with_status("/api/bash", body).await;
    assert_eq!((status, &body["exit_code"]), (200, &json!(0)), "{body}");
    body["stdout"].as_str().unwrap_or_default().to_string()
}

/// Each account keeps its own data of an app that declares `data:
/// per-account`: the home account in the app's folder, another account in
/// its own root, made empty at its first use. Each runs the app's command
/// and reads its page's data, and sees only its own; the home account's
/// files are not touched by the other's use, whatever way the page names
/// them. Dice declares no sync, so no command of it is told a sync folder.
#[tokio::test]
async fn each_account_keeps_its_own_data_of_a_per_account_app() {
    let mut setup = Setup::default();
    setup.env = vec![("LINGGEN_SITE_URL", "http://127.0.0.1:9".to_string())];
    let w = World::start(setup).await;
    let home = w.home.linggen_home();
    let shown = |p: std::path::PathBuf| p.to_string_lossy().to_string();
    sign_in(&w, "u-home");

    // The home account rolls: its table is in dice's own folder, as before.
    let rolled = dice(&w, "Roll", json!({"faces": 6})).await;
    assert_eq!(rolled["last_roll"]["value"], json!(3));
    let (status, page) = w.api.call("GET", "/apps/dice/data/table.json").await;
    assert_eq!((status, &page["last_roll"]["value"]), (200, &json!(3)), "{page}");
    let skill_data = home.join("skills/dice/data");
    let kept = snapshot(&skill_data);
    assert!(kept.contains_key("table.json"));
    let home_told = format!("{}|{}|none", shown(skill_data.clone()), shown(home.join("quests")));
    assert_eq!(told_at_dice(&w).await, home_told);

    // Another account: its own root, empty until its first roll.
    sign_in(&w, "u-friend");
    let (status, _) = w.api.call("GET", "/apps/dice/data/table.json").await;
    assert_eq!(status, 404, "the friend's table is not there yet");
    let looked = dice(&w, "Look", json!({})).await;
    assert_eq!(looked["last_roll"], Value::Null, "the friend sees none of the home's table: {looked}");
    let rolled = dice(&w, "Roll", json!({"faces": 20})).await;
    assert_eq!(rolled["last_roll"]["value"], json!(10));
    let own = home.join("accounts/u-friend/apps/dice/data");
    let theirs: Value = serde_json::from_slice(&std::fs::read(own.join("table.json")).expect("the friend's table")).unwrap();
    assert_eq!(theirs["last_roll"]["value"], json!(10));
    for path in ["/apps/dice/data/table.json", "/apps/dice/Data/table.json", "/apps/dice/DATA/table.json"] {
        let (status, page) = w.api.call("GET", path).await;
        assert_eq!((status, &page["last_roll"]["value"]), (200, &json!(10)), "{path}: {page}");
    }
    let friend_told = format!("{}|{}|none", shown(own.clone()), shown(home.join("accounts/u-friend/quests")));
    assert_eq!(told_at_dice(&w).await, friend_told);
    assert_eq!(snapshot(&skill_data), kept, "the home account's data is untouched");

    // The home account again: its own table, as it left it.
    sign_in(&w, "u-home");
    let (status, page) = w.api.call("GET", "/apps/dice/data/table.json").await;
    assert_eq!((status, &page["last_roll"]["value"]), (200, &json!(3)), "{page}");
    assert_eq!(dice(&w, "Look", json!({})).await["last_roll"]["value"], json!(3));
    assert_eq!(told_at_dice(&w).await, home_told);
    assert_eq!(snapshot(&skill_data), kept);
}

/// A turn's tool of an app that keeps its data per account runs on the
/// account's own root: this Mac signed in to another account, Ling's Roll
/// at the dice table writes that account's table, and the home account's
/// is untouched.
#[tokio::test]
async fn a_turns_tool_runs_on_the_accounts_own_root() {
    let mut setup = Setup::default()
        .setting_off()
        .script(Agent::Ling, vec![tool("Roll", json!({"faces": 9})), text("Five.")]);
    setup.env = vec![("LINGGEN_SITE_URL", "http://127.0.0.1:9".to_string())];
    let w = World::start(setup).await;
    let home = w.home.linggen_home();
    sign_in(&w, "u-home");
    let (status, _) = w.api.call("GET", "/apps/dice/index.html").await;
    assert_eq!(status, 200, "the home account is latched");
    let skill_data = home.join("skills/dice/data");
    let kept = snapshot(&skill_data);

    sign_in(&w, "u-friend");
    let sid = w.api.create_session(json!({"title": "table", "skill": "dice"})).await;
    w.turn(&sid, "", "Roll a nine-sided die.", Agent::Ling).await;
    let own = home.join("accounts/u-friend/apps/dice/data/table.json");
    let table = std::fs::read_to_string(&own).expect("the friend's table");
    assert!(table.contains(r#""last_roll":{"faces":9,"value":5}"#), "{table}");
    assert_eq!(snapshot(&skill_data), kept, "the home account's data is untouched");
    w.assert_all_scripted();
}

/// What lies beside an app's `data/` and is the home account's — a file an
/// update keeps as the person's (`keep`, `config.json`, `state/`) — is
/// served to it alone; the files the app ships are everyone's.
#[tokio::test]
async fn the_home_accounts_own_files_in_the_folder_are_served_to_it_alone() {
    let mut setup = Setup::default();
    setup.env = vec![("LINGGEN_SITE_URL", "http://127.0.0.1:9".to_string())];
    let w = World::start(setup).await;
    sign_in(&w, "u-home");
    let front = "data: per-account\nkeep: [index.json]\napp:\n  launcher: web\n  entry: page.html\n";
    install_app_with(&w, "diary", "Keeps a diary.", front, &action("Read", "read", false, "echo read")).await;
    let dir = w.home.linggen_home().join("skills/diary");
    std::fs::create_dir_all(dir.join("state")).unwrap();
    for (file, body) in [("page.html", "{}"), ("words.json", "{}"), ("index.json", "{}"), ("config.json", "{}"), ("state/last.json", "{}")] {
        std::fs::write(dir.join(file), body).unwrap();
    }
    let api = &w.api;
    let status = |file: &'static str| async move { api.call("GET", &format!("/apps/diary/{file}")).await.0 };
    let own = ["index.json", "config.json", "state/last.json", "INDEX.json", "./index.json"];
    for file in ["page.html", "words.json", "index.json", "config.json", "state/last.json"] {
        assert_eq!(status(file).await, 200, "the home account: {file}");
    }
    sign_in(&w, "u-friend");
    for file in own {
        assert_eq!(status(file).await, 404, "another account: {file}");
    }
    for file in ["page.html", "words.json"] {
        assert_eq!(status(file).await, 200, "what the app ships: {file}");
    }
}

/// A page's call that names a session of its app tells the command which
/// one, as a model's call does: one the caller may enter. A call naming
/// another account's session is refused, and one naming none tells none.
#[tokio::test]
async fn a_page_command_is_told_the_session_its_caller_may_enter() {
    let mut setup = Setup::default().setting_off();
    setup.env = vec![("LINGGEN_SITE_URL", "http://127.0.0.1:9".to_string())];
    let w = World::start(setup).await;
    sign_in(&w, "u-home");
    let tell = action("Tell", "read", false, "echo [$LINGGEN_SESSION_ID]");
    install_app_with(&w, "diary", "Keeps a diary.", "data: per-account\n", &tell).await;
    let api = &w.api;
    let told = |query: String| async move {
        let (status, body) = api.post_with_status(&format!("/api/skills/diary/tools/Tell{query}"), json!({"what": "x"})).await;
        (status, body["stdout"].as_str().unwrap_or_default().trim().to_string())
    };
    let homes = w.api.create_session(json!({"title": "diary", "skill": "diary"})).await;
    assert_eq!(told(format!("?session={homes}")).await, (200, format!("[{homes}]")));
    assert_eq!(told(String::new()).await, (200, "[]".to_string()));
    sign_in(&w, "u-friend");
    assert_eq!(told(format!("?session={homes}")).await.0, 403);
    let theirs = w.api.create_session(json!({"title": "diary", "skill": "diary"})).await;
    assert_eq!(told(format!("?session={theirs}")).await, (200, format!("[{theirs}]")));
}

// ---- the cloud save follows the account --------------------------------------

/// One call the made-up site was asked: its method, path, the token it
/// carried, and the save body a write sent.
#[derive(Debug, Clone)]
struct Asked {
    method: String,
    path: String,
    token: String,
    body: Value,
}

/// What the made-up linggen.dev keeps: each account's saves, by the token
/// that signs in as it and the save's name, and every call it was asked.
#[derive(Default)]
struct Site {
    saves: std::collections::HashMap<(String, String), (u64, Value)>,
    asked: Vec<Asked>,
}

type SiteState = std::sync::Arc<std::sync::Mutex<Site>>;

/// A made-up linggen.dev that keeps a save per account, as the real one
/// does (`GET`/`PUT /api/saves/{name}`, a write landing only on the version
/// it read, 409 otherwise); anything else is not there.
async fn save_site() -> (String, SiteState) {
    let site = SiteState::default();
    let kept = site.clone();
    let app = axum::Router::new().fallback(move |req: axum::extract::Request| {
        let site = kept.clone();
        async move {
            use axum::http::StatusCode;
            let method = req.method().to_string();
            let path = req.uri().path().to_string();
            let token = req
                .headers()
                .get("authorization")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.strip_prefix("Bearer "))
                .unwrap_or_default()
                .to_string();
            let bytes = axum::body::to_bytes(req.into_body(), usize::MAX).await.unwrap_or_default();
            let sent: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
            let mut site = site.lock().unwrap();
            site.asked.push(Asked { method: method.clone(), path: path.clone(), token: token.clone(), body: sent["body"].clone() });
            let Some(name) = path.strip_prefix("/api/saves/") else {
                return (StatusCode::NOT_FOUND, axum::Json(json!({"error": "nothing here"})));
            };
            let key = (token, name.to_string());
            let (version, body) = site.saves.get(&key).cloned().unwrap_or((0, Value::Null));
            match method.as_str() {
                "GET" => (StatusCode::OK, axum::Json(json!({"version": version, "body": body}))),
                "PUT" if sent["version"] == json!(version) => {
                    site.saves.insert(key, (version + 1, sent["body"].clone()));
                    (StatusCode::OK, axum::Json(json!({"version": version + 1})))
                }
                "PUT" => (StatusCode::CONFLICT, axum::Json(json!({"version": version}))),
                _ => (StatusCode::METHOD_NOT_ALLOWED, axum::Json(json!({}))),
            }
        }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind site");
    let url = format!("http://{}", listener.local_addr().expect("site addr"));
    tokio::spawn(async move { axum::serve(listener, app).await });
    (url, site)
}

/// This Mac signed in to account `id` with its own token `token`.
fn sign_in_as(w: &World, id: &str, token: &str) {
    std::fs::write(
        w.home.linggen_home().join("account.toml"),
        format!("api_token = \"{token}\"\nuser_id = \"{id}\"\n"),
    )
    .expect("sign in");
}

/// The diary: kept per account, with a cloud save of one file.
const DIARY_CLOUD: &str = "data: per-account\ncloud:\n  save: data/state.json\n";

/// The diary's one action: it prints what it is told of its cloud save.
fn diary_tells() -> String {
    action("Tell", "edit", true, "echo ${LINGGEN_CLOUD_SAVE-none}")
}

/// A sync the page asks for: what it did.
async fn sync_now(w: &World) -> Value {
    let (status, body) = w.api.post_with_status("/api/skill-cloud/diary/sync", json!({})).await;
    assert_eq!(status, 200, "{body}");
    body
}

/// A save is its account's: this Mac signed in to the home account syncs
/// the diary's save as before; signed in to another account, that
/// account's save on the site is pulled into its own root under its own
/// ledger, and its change is pushed as that account — the home account's
/// files and ledger are not touched, byte for byte; the home account
/// signed in again finds its save and ledger as they were. The site never
/// sees one account's save under the other's sign-in.
#[tokio::test]
async fn a_cloud_save_follows_the_account_signed_in() {
    let (url, site) = save_site().await;
    let mut setup = Setup::default();
    setup.env = vec![("LINGGEN_SITE_URL", url)];
    let w = World::start(setup).await;
    let home = w.home.linggen_home();
    sign_in_as(&w, "u-home", "tok-home");
    install_app_with(&w, "diary", "Keeps a diary.", DIARY_CLOUD, &diary_tells()).await;
    let (status, _) = w.api.call("GET", "/apps/dice/index.html").await;
    assert_eq!(status, 200, "the home account is latched");

    // The home account: its save goes up from the app's folder, as before.
    let home_data = home.join("skills/diary/data");
    std::fs::create_dir_all(&home_data).unwrap();
    std::fs::write(home_data.join("state.json"), r#"{"who":"home","n":1}"#).unwrap();
    let done = sync_now(&w).await;
    assert_eq!((&done["done"]["action"], &done["version"]), (&json!("push"), &json!(1)), "{done}");
    let ledger = home.join("sync/cloud-diary.json");
    let kept: Value = serde_json::from_str(&std::fs::read_to_string(&ledger).unwrap()).unwrap();
    assert_eq!((&kept["version"], &kept["account"]), (&json!(1), &json!("u-home")), "{kept}");

    // Another account keeps its own diary on the site.
    let theirs = r#"{"who":"other","n":7}"#;
    site.lock().unwrap().saves.insert(("tok-other".into(), "diary".into()), (4, json!(theirs)));
    let home_files = snapshot(&home_data);
    let home_books = snapshot(&home.join("sync"));

    sign_in_as(&w, "u-other", "tok-other");
    let (status, cloud) = w.api.call("GET", "/api/skill-cloud/diary").await;
    assert_eq!((status, &cloud["signed_in"]), (200, &json!(true)), "{cloud}");
    // Its first act is the sync: its root is made, and its save pulled in.
    let done = sync_now(&w).await;
    assert_eq!((&done["done"]["action"], &done["version"]), (&json!("pull"), &json!(4)), "{done}");
    let own = home.join("accounts/u-other/apps/diary");
    assert_eq!(std::fs::read_to_string(own.join("data/state.json")).unwrap(), theirs);
    let own_ledger = own.join("cloud/cloud-diary.json");
    let kept: Value = serde_json::from_str(&std::fs::read_to_string(&own_ledger).unwrap()).unwrap();
    assert_eq!((&kept["version"], &kept["account"]), (&json!(4), &json!("u-other")), "{kept}");
    assert_eq!(done["save"]["cloud"], json!("on"), "its own facts: {done}");
    // Its own change goes up as itself.
    std::fs::write(own.join("data/state.json"), r#"{"who":"other","n":8}"#).unwrap();
    let done = sync_now(&w).await;
    assert_eq!((&done["done"]["action"], &done["version"]), (&json!("push"), &json!(5)), "{done}");
    // Its command is told its own save's facts.
    let (status, body) = w.api.post_with_status("/api/skills/diary/tools/Tell", json!({"what": "x"})).await;
    assert_eq!(status, 200, "{body}");
    let told: Value = serde_json::from_str(body["stdout"].as_str().unwrap_or_default().trim()).expect("facts told");
    assert_eq!(told["cloud"], json!("on"), "{told}");
    assert_eq!(snapshot(&home_data), home_files, "the home account's files are untouched");
    assert_eq!(snapshot(&home.join("sync")), home_books, "the home account's ledger is untouched");

    // The home account again: its save and ledger as they were.
    sign_in_as(&w, "u-home", "tok-home");
    let done = sync_now(&w).await;
    assert_eq!((&done["done"]["action"], &done["version"]), (&json!("nothing"), &json!(1)), "{done}");
    assert_eq!(snapshot(&home_data), home_files);
    assert_eq!(std::fs::read_to_string(&ledger).unwrap(), String::from_utf8(home_books["cloud-diary.json"].clone()).unwrap());

    let site = site.lock().unwrap();
    let saves: Vec<&Asked> = site.asked.iter().filter(|a| a.path == "/api/saves/diary").collect();
    for a in &saves {
        let crossed = match a.token.as_str() {
            "tok-home" => a.body.to_string().contains("other"),
            "tok-other" => a.body.to_string().contains("home"),
            _ => true,
        };
        assert!(!crossed, "a save went up under another account's sign-in: {a:?}");
    }
    let puts = |token: &str| saves.iter().filter(|a| a.method == "PUT" && a.token == token).count();
    assert_eq!((puts("tok-home"), puts("tok-other")), (1, 1), "{saves:?}");
    assert_eq!(site.saves[&("tok-home".to_string(), "diary".to_string())].0, 1, "home's copy stays at 1");
    assert_eq!(site.saves[&("tok-other".to_string(), "diary".to_string())], (5, json!(r#"{"who":"other","n":8}"#)));
}

/// A paired phone of another account using a per-account app through this
/// Mac keeps its own save here — written in its account's own root, read
/// back as its own — and this Mac makes no cloud call for it: the page's
/// cloud answers it signed out, its sync is refused, and the site is asked
/// nothing. The home account's save is untouched.
#[tokio::test]
async fn another_accounts_phone_keeps_its_save_here_and_this_mac_syncs_none_of_it() {
    use crate::person_lan::lan_address;
    use crate::support::peer::Peer;
    const FRIENDS_PHONE: &str = "tok-e5-friend-phone";
    let (url, site) = save_site().await;
    let w = World::start_with_home(
        Setup {
            lan: true,
            env: vec![("LINGGEN_SITE_URL", url)],
            ..Setup::default()
        },
        |home| {
            let root = home.linggen_home();
            let rows = json!([{
                "id": "phone-friend", "name": "phone-friend", "secret": FRIENDS_PHONE, "created_at": 0,
                "kind": "phone", "contract": 2,
                "account": {"id": "u-friend", "name": "u-friend"},
                "verified_account": "u-friend",
            }]);
            std::fs::write(root.join("paired-devices.json"), rows.to_string()).unwrap();
            let people = json!({"version": 1, "owner": {"mine_only": []}, "people": {"u-friend": {"level": "edit"}}});
            std::fs::write(root.join("people.json"), people.to_string()).unwrap();
            std::fs::write(root.join("account.toml"), "api_token = 'tok-owner'\nuser_id = 'u-owner'\n").unwrap();
        },
    )
    .await;
    let home = w.home.linggen_home();
    install_app_with(&w, "diary", "Keeps a diary.", DIARY_CLOUD, &diary_tells()).await;
    let (status, _) = w.api.call("GET", "/apps/dice/index.html").await;
    assert_eq!(status, 200, "the home account is latched");
    let home_data = home.join("skills/diary/data");
    std::fs::create_dir_all(&home_data).unwrap();
    std::fs::write(home_data.join("state.json"), r#"{"who":"owner"}"#).unwrap();
    let home_files = snapshot(&home_data);
    let asked_before = site.lock().unwrap().asked.len();

    let base = format!("http://{}:{}", lan_address(), w.engine.port);
    let mut phone = Peer::connect(&base, Some(FRIENDS_PHONE)).await;
    let mut n = 0;
    let mut ask = |method: &str, url: &str, body: Value| {
        n += 1;
        json!({"type": "http_request", "request_id": format!("e5-{n}"), "method": method, "url": url, "body": body})
    };
    async fn answer(phone: &mut Peer, frame: Value) -> (Value, Value) {
        let rid = frame["request_id"].clone();
        phone.send(frame);
        let msg = phone.message(|m| m["request_id"] == rid).await;
        let body = msg["data"]["body"].as_str().map_or(Value::Null, |b| serde_json::from_str(b).unwrap_or(json!(b)));
        (msg["data"]["status"].clone(), body)
    }

    let (status, cloud) = answer(&mut phone, ask("GET", "/api/skill-cloud/diary", Value::Null)).await;
    assert_eq!((status, cloud), (json!(200), json!({"signed_in": false, "meter": null, "save": null})));
    let (status, _) = answer(&mut phone, ask("POST", "/api/skill-cloud/diary/sync", json!({}))).await;
    assert_eq!(status, json!(401), "this Mac syncs no save of another account");

    let mine = r#"{"who":"friend"}"#;
    let (status, done) = answer(&mut phone, ask("PUT", "/api/skill-save/diary", json!({"base": "", "body": mine}))).await;
    assert_eq!((status, &done["done"]), (json!(200), &json!("saved")), "{done}");
    let own = home.join("accounts/u-friend/apps/diary/data/state.json");
    assert_eq!(std::fs::read_to_string(&own).unwrap(), mine, "written in the friend's own root");
    let (status, copy) = answer(&mut phone, ask("GET", "/api/skill-save/diary", Value::Null)).await;
    assert_eq!((status, &copy["body"]), (json!(200), &json!(mine)), "{copy}");

    // Its command at the page's door is told no cloud facts: none are kept here.
    let (status, ran) = answer(&mut phone, ask("POST", "/api/skills/diary/tools/Tell", json!({"what": "x"}))).await;
    assert_eq!((status, ran["stdout"].as_str().map(str::trim)), (json!(200), Some("none")), "{ran}");

    assert_eq!(snapshot(&home_data), home_files, "the home account's save is untouched");
    let asked: Vec<Asked> = site.lock().unwrap().asked[asked_before..].to_vec();
    assert!(asked.iter().all(|a| !a.path.starts_with("/api/saves/")), "a save was asked of the site: {asked:?}");
}
