//! What each member is handed before a turn: the system-prompt export, its
//! tools, the memory blocks — and what a session withholds.

use crate::support::memory::embedder_available;
use crate::support::model::Agent;
use crate::support::rows::calls_by;
use crate::support::{snap_text, text, tool, Setup, World};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

fn tool_names(export: &Value) -> Vec<String> {
    let tools = export["tools"].as_array().cloned().unwrap_or_default();
    tools
        .iter()
        .filter_map(|t| t["function"]["name"].as_str().or(t["name"].as_str()))
        .map(str::to_string)
        .collect()
}

fn has(names: &[String], name: &str) -> bool {
    names.iter().any(|n| n == name)
}

fn memory_tools(names: &[String]) -> Vec<String> {
    names
        .iter()
        .filter(|n| n.starts_with("mcp__memory__"))
        .cloned()
        .collect()
}

/// The export of each member at a skill table, snapshotted; Ling's lists the
/// skill's own tools, Yinyue's only what her place names. An app's own
/// session, with the setting off; in the day:
/// `day_session::at_an_apps_place_in_the_day_she_answers_from_his_look`,
/// `…::an_apps_prompt_export_in_the_day_is_its_places`.
#[tokio::test]
async fn export_per_member_at_a_skill_table() {
    let w = World::start(Setup::default().setting_off()).await;
    let sid = w
        .api
        .create_session(json!({"title": "table", "skill": "dice"}))
        .await;
    for (who, model) in [("ling", "fake-ling"), ("yinyue", "fake-yinyue")] {
        let e = w.api.export(&sid, who, "").await;
        assert_eq!(
            (e["provider"].as_str(), e["model_id"].as_str()),
            (Some("openai"), Some(model))
        );
        let mut names = tool_names(&e);
        names.sort();
        let prompt = e["system_prompt"].as_str().unwrap_or("");
        snap_text(
            &format!("export_{who}"),
            &w,
            &format!("tools: {names:?}\n\n{prompt}"),
        );
    }
    let his = tool_names(&w.api.export(&sid, "ling", "").await);
    assert!(
        has(&his, "Look") && has(&his, "Roll"),
        "Ling's export lacks the skill's tools: {his:?}"
    );
    // `pet: true` is hers alone, the lead's set included.
    assert!(!has(&his, "Peek"), "Ling is offered her pet tool: {his:?}");
    let hers = tool_names(&w.api.export(&sid, "yinyue", "").await);
    assert!(has(&hers, "Peek"), "her place's tool is missing: {hers:?}");
    for not in ["Look", "Roll", "AskUser"] {
        assert!(!has(&hers, not), "she is offered {not}: {hers:?}");
    }
    w.assert_all_scripted();
}

const NOT_HERE: &str = "# Not available here";

/// Not signed in to Linggen: GenerateImage (Linggen Cloud's) is not offered,
/// and the prompt carries its one-line fact instead; a table held to the tools
/// its app names, which never had it, lists nothing. The table is a session of
/// its own, with the day's session off; at an ordinary app in the day, where
/// she has her own:
/// `day_session::at_an_app_in_the_day_a_tool_of_hers_that_cannot_run_is_listed`.
#[tokio::test]
async fn a_tool_this_machine_cannot_run_is_named_with_what_it_needs() {
    let w = World::start(Setup {
        daily_session: Some(false),
        no_account: true,
        ..Setup::default()
    })
    .await;
    let root = w.work();
    let sid = w
        .api
        .create_session(json!({"title": "draw", "project_root": root}))
        .await;
    let e = w.api.export(&sid, "ling", &root).await;
    assert!(
        !has(&tool_names(&e), "GenerateImage"),
        "offered with nothing to draw"
    );
    let prompt = e["system_prompt"].as_str().unwrap_or("");
    let line = prompt
        .lines()
        .find(|l| l.starts_with("- GenerateImage: "))
        .unwrap_or_else(|| panic!("no GenerateImage line:\n{prompt}"));
    assert!(
        prompt.contains(&format!("\n\n{NOT_HERE}\n- GenerateImage: ")),
        "{prompt}"
    );
    for fact in ["draws pictures with Linggen Cloud", "needs a Linggen subscription", "Here: not signed in to Linggen"] {
        assert!(line.contains(fact), "{fact:?} missing: {line}");
    }

    crate::day_session::install_app(&w, "drawer", "AskUser").await;
    let table = w
        .api
        .create_session(json!({"title": "table", "skill": "drawer"}))
        .await;
    let at_table = w.api.export(&table, "ling", "").await;
    let prompt = at_table["system_prompt"].as_str().unwrap_or("");
    assert!(prompt.contains("Skill: drawer"), "not at the table: {prompt}");
    assert!(prompt.contains(NOT_HERE), "her unavailable tools are named at the app: {prompt}");
    w.assert_all_scripted();
}

/// A subscriber signed in to Linggen draws: offered, nothing listed.
#[tokio::test]
async fn a_subscribers_chat_lists_nothing_unavailable() {
    use crate::drawing::{sign_in, Answer, Cloud, Plan};
    let cloud = Cloud::start(Plan::Subscriber, Answer::Picture).await;
    let w = World::start(cloud.setup(Setup::default())).await;
    sign_in(&w, "u-home").await;
    let root = w.work();
    let sid = w
        .api
        .create_session(json!({"title": "draw", "project_root": root}))
        .await;
    let e = w.api.export(&sid, "ling", &root).await;
    assert!(has(&tool_names(&e), "GenerateImage"), "not offered");
    let prompt = e["system_prompt"].as_str().unwrap_or("");
    assert!(!prompt.contains(NOT_HERE), "{prompt}");
    w.assert_all_scripted();
}

/// An ordinary chat's export once the memory server's tools are in (the MCP
/// connection is made in the background after startup).
async fn export_with_memory_tools(w: &World, sid: &str) -> Vec<String> {
    let start = Instant::now();
    loop {
        let names = tool_names(&w.api.export(sid, "ling", &w.work()).await);
        if !memory_tools(&names).is_empty() {
            return names;
        }
        assert!(
            start.elapsed() < Duration::from_secs(15),
            "memory tools never arrived: {names:?}"
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

/// `withheld_tools: [mcp__memory]` — no member is offered a memory tool, the
/// model's call carries none, and a call made anyway is refused.
#[tokio::test]
async fn session_withheld_tools_reach_no_member() {
    let w = World::start(Setup::default().script(
        Agent::Ling,
        vec![
            tool(
                "mcp__memory__memory_add",
                json!({"content": "Alex likes test rows.", "tier": "semantic"}),
            ),
            text("Kept nothing."),
        ],
    ))
    .await;
    let root = w.work();
    let control = w
        .api
        .create_session(json!({"title": "control", "project_root": root}))
        .await;
    export_with_memory_tools(&w, &control).await;

    let sid = w
        .api
        .create_session(
            json!({"title": "scratch", "project_root": root, "withheld_tools": ["mcp__memory"]}),
        )
        .await;
    for who in ["ling", "yinyue"] {
        let names = tool_names(&w.api.export(&sid, who, &root).await);
        assert!(
            memory_tools(&names).is_empty(),
            "{who} is offered {:?}",
            memory_tools(&names)
        );
    }

    w.turn(&sid, &root, "Remember that I like test rows.", Agent::Ling)
        .await;
    let offered = w.model.calls_of(Agent::Ling)[0].tool_names();
    assert!(
        memory_tools(&offered).is_empty(),
        "the model call offered {:?}",
        memory_tools(&offered)
    );
    // The call made anyway: refused, and the refusal is what the model reads.
    let after = &w.model.calls_of(Agent::Ling)[1];
    let (role, refusal) = after.thread().pop().expect("the call's result");
    assert_eq!(role, "tool");
    snap_text("withheld_call_result", &w, &refusal);
    // Saved like any other call: its call row and the refusal as its result,
    // so the thread and the history show what the model read.
    let rows = w.rows(&sid);
    assert!(
        calls_by(&rows, "ling").contains(&"mcp__memory__memory_add".to_string()),
        "the withheld call left no call row: {rows:?}"
    );
    assert!(
        rows.iter()
            .any(|r| r.is_observation && r.content.contains("reason=withheld")),
        "the refusal left no result row: {rows:?}"
    );
    let history = w.api.history(&sid, &root).await.to_string();
    assert!(
        history.contains("mcp__memory__memory_add"),
        "the history does not show the withheld call"
    );
    let stored = w.memory.call("list", json!({"limit": 10})).await;
    assert_eq!(
        stored.as_array().map_or(0, Vec::len),
        0,
        "a row reached the store: {stored}"
    );
    w.assert_all_scripted();
}

/// Memory in the prompt, on a seeded store (the real embedding model): a
/// `$HOME` session gets core rows and the global index (no candidates); a
/// project session gets the candidates line and its index, never a sibling
/// project's rows.
///
/// It needs the model in `~/.cache/huggingface`: without it the test is
/// reported SKIPPED (`support::skipped`), and with
/// `LINGGEN_SYSTEM_REQUIRE_EMBED=1` a missing model fails it instead.
#[tokio::test]
async fn memory_core_candidates_and_index_in_the_prompt() {
    if !embedder_available() {
        let required = std::env::var_os("LINGGEN_SYSTEM_REQUIRE_EMBED").is_some_and(|v| v == "1");
        assert!(
            !required,
            "LINGGEN_SYSTEM_REQUIRE_EMBED=1 but no embedding model in ~/.cache/huggingface"
        );
        crate::support::skipped("memory_core_candidates_and_index_in_the_prompt", "no embedding model in ~/.cache/huggingface");
        return;
    }
    let started = Instant::now();
    let w = World::start(Setup {
        embedder: true,
        memory_rows: Some("alex.json"),
        ..Setup::default()
    })
    .await;
    eprintln!("world with a seeded store: {:?}", started.elapsed());
    let home = w.home.home().display().to_string();
    let harbor = w.home.work().join("harbor");
    std::fs::create_dir_all(harbor.join(".git")).expect("harbor repo");
    let harbor = harbor.display().to_string();
    let vet = json!({"content": "Vet visit: which day is open\n[2026-12-01] asked", "status": "todo", "global": true});
    w.memory.call("add", vet).await;
    let dock = json!({"content": "Dock plan: waits for the surveyor\n[2026-12-01] asked", "status": "todo", "scope": harbor});
    w.memory.call("add", dock).await;

    let at_home = w
        .api
        .create_session(json!({"title": "home", "project_root": home}))
        .await;
    let prompt = export_prompt(&w, &at_home, &home).await;
    assert!(
        prompt.contains("## Profile — who the user is"),
        "no core block:\n{prompt}"
    );
    assert!(
        prompt.contains("Alex lives in Lisbon"),
        "the core row is missing"
    );
    assert!(
        !prompt.contains("Memory scopes here: "),
        "a $HOME session got the candidates line"
    );
    // Standing in no project, the global index (Hanli 2026-12-18): the
    // rules of the folders right under home, never a project's own.
    assert!(
        prompt.contains("Commit to main, never branch"),
        "a $HOME session lacks the global index:\n{prompt}"
    );
    assert!(
        !prompt.contains("Harbor: tabs") && !prompt.contains("Lantern"),
        "a project's rule reached the global index"
    );
    // Standing in no project is Ling's own talk: she is told when a task may
    // come up, and no task is named (`own_talk`, Hanli 2026-12-23).
    assert!(
        prompt.contains("In this talk most tasks are the person's own errands"),
        "home is not told when a task comes up:\n{prompt}"
    );
    assert!(
        !prompt.contains("## Open tasks") && !prompt.contains("Vet visit") && !prompt.contains("Dock plan"),
        "an open task is named in her own talk"
    );

    let project = w
        .api
        .create_session(json!({"title": "harbor", "project_root": harbor}))
        .await;
    let prompt = export_prompt(&w, &project, &harbor).await;
    let candidates = prompt
        .lines()
        .find(|l| l.starts_with("Memory scopes here: "));
    let candidates = candidates.unwrap_or_else(|| panic!("no candidates line:\n{prompt}"));
    assert!(
        candidates.contains("harbor"),
        "the project is not a candidate: {candidates}"
    );
    assert!(prompt.contains("## Index — "), "no index heading");
    assert!(prompt.contains("Dock plan"), "the project's open row is missing");
    assert!(
        prompt.contains("Harbor: tabs, not spaces"),
        "the project's rule is missing"
    );
    assert!(
        prompt.contains("Commit to main, never branch"),
        "the workspace's rule is missing"
    );
    assert!(
        !prompt.contains("Lantern"),
        "a sibling project's row leaked in"
    );
    w.assert_all_scripted();
    eprintln!("memory test total: {:?}", started.elapsed());
}

async fn export_prompt(w: &World, sid: &str, root: &str) -> String {
    let e = w.api.export(sid, "ling", root).await;
    e["system_prompt"].as_str().unwrap_or("").to_string()
}

/// A project walk never reads above `$HOME`: a repo and a CLAUDE.md in the
/// folder that holds the home stay out of every prompt (export and live
/// turn); a repo under home still brings its own.
#[tokio::test]
async fn the_project_walk_stops_at_home() {
    let w = World::start(Setup::default().script(Agent::Ling, vec![text("Here.")])).await;
    // Made after the world's outside-git guard: the tree that holds HOME.
    let above = &w.home.root;
    std::fs::create_dir_all(above.join(".git")).expect("a repo above home");
    std::fs::write(above.join("CLAUDE.md"), "ABOVE-HOME rules.").expect("its CLAUDE.md");
    let harbor = w.home.work().join("harbor");
    std::fs::create_dir_all(harbor.join(".git")).expect("harbor repo");
    std::fs::write(harbor.join("CLAUDE.md"), "Harbor: tabs only.").expect("harbor CLAUDE.md");
    let chat = w.home.work().join("chat");
    std::fs::create_dir_all(&chat).expect("chat folder");
    let (harbor, chat) = (harbor.display().to_string(), chat.display().to_string());

    let in_chat = w
        .api
        .create_session(json!({"title": "chat", "project_root": chat}))
        .await;
    let prompt = export_prompt(&w, &in_chat, &chat).await;
    assert!(!prompt.contains("ABOVE-HOME"), "read above home:\n{prompt}");

    let in_harbor = w
        .api
        .create_session(json!({"title": "harbor", "project_root": harbor}))
        .await;
    let prompt = export_prompt(&w, &in_harbor, &harbor).await;
    assert!(
        prompt.contains("Harbor: tabs only."),
        "the repo's CLAUDE.md is missing"
    );
    assert!(!prompt.contains("ABOVE-HOME"), "read above home:\n{prompt}");

    w.turn(&in_chat, &chat, "Where are we?", Agent::Ling).await;
    let call = w.model.calls_of(Agent::Ling).pop().expect("his call");
    assert!(
        !call.text().contains("ABOVE-HOME"),
        "a live turn read above home"
    );
    w.assert_all_scripted();
}

/// The Environment block names the zone `TZ` sets (the world runs on
/// `TZ=UTC`), not the machine's own.
#[tokio::test]
async fn the_environment_block_honours_tz() {
    let w = World::start(Setup::default()).await;
    let root = w.work();
    let sid = w
        .api
        .create_session(json!({"title": "chat", "project_root": root}))
        .await;
    let prompt = export_prompt(&w, &sid, &root).await;
    let line = prompt.lines().find(|l| l.starts_with("- Timezone: "));
    assert_eq!(line, Some("- Timezone: UTC"), "{prompt}");
    w.assert_all_scripted();
}

/// The world rides beside the turn for every member at an app's table — the
/// export shows it under `beside_turn`, and never in the system prompt.
#[tokio::test]
async fn every_member_at_an_apps_table_is_given_the_world_beside_the_turn() {
    let w = World::start(Setup::default()).await;
    let sid = w
        .api
        .create_session(json!({"title": "table", "skill": "dice"}))
        .await;
    for who in ["ling", "yinyue"] {
        let e = w.api.export(&sid, who, "").await;
        let beside: Vec<&str> = e["beside_turn"]
            .as_array()
            .map(|a| a.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        assert!(
            beside.iter().any(|n| n.starts_with("# World\n")),
            "{who}: {beside:?}"
        );
        let prompt = e["system_prompt"].as_str().unwrap_or("");
        assert!(!prompt.contains("# World"), "{who}: in the cached prompt");
    }
}
