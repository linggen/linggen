//! What a turn holds at an app's place (doc/session.md § The app's tools and
//! hers): Ling, in the owner's own talk at an ordinary app, has her whole set
//! as at home and the app's beside it; every other turn there keeps the app's
//! narrow set (`engine::turn_place::toolset` decides which).
//!
//! Every app here is made up and installed by its test.

use crate::app_index::{action, install_app_with, install_jukebox};
use crate::day_session::{day_world_at, say, set_agent, turn_at};
use crate::support::engine::RunEnd;
use crate::support::model::{Agent, Call, Reply};
use crate::support::{error, skipped, text, tool, Setup, World};
use serde_json::json;

/// The tools she has at home that no app here names.
const HERS: &[&str] = &["Read", "Bash", "WebSearch", "find_tools", "use_tool"];

/// What says she has them at an app that names its own tools: the way to the
/// directory, and her memory.
const AT_AN_APP: &[&str] = &["find_tools", "use_tool", "mcp__memory__memory_search"];

/// An ordinary app with one tool of its own and `AskUser` named, editing in
/// its own folder, with the companion seated beside her.
async fn install_bench(w: &World) {
    install_bench_with(w, "allowed-tools: [AskUser]\n").await
}

async fn install_bench_with(w: &World, front: &str) {
    let front = format!("{front}members: [ling, yinyue]\nplace:\n  yinyue:\n    tools: [AskUser]\n    text: You sit at the bench.\n");
    let tools = action("Saw", "edit", false, "echo sawed {{what}}");
    install_app_with(w, "bench", "A test workbench.", &front, &tools).await;
}

fn lacks_hers(call: &Call, who: &str) {
    let names = call.tool_names();
    let had: Vec<_> = HERS
        .iter()
        .filter(|t| names.iter().any(|n| n == *t))
        .collect();
    assert!(had.is_empty(), "{who} was offered {had:?} of {names:?}");
}

async fn the_day(w: &World) -> String {
    w.api.get("/api/sessions/day").await["id"]
        .as_str()
        .unwrap()
        .to_string()
}

// ── Ling, in the owner's own talk at an ordinary app ───────────────────────

fn has(call: &Call, tools: &[&str]) {
    let names = call.tool_names();
    let missing: Vec<_> = tools
        .iter()
        .filter(|t| !names.iter().any(|n| n == *t))
        .collect();
    assert!(
        missing.is_empty(),
        "she was not offered {missing:?} of {names:?}"
    );
}

/// What she has been handed back so far: the thread of her last call.
fn results(w: &World) -> String {
    let calls = w.model.calls_of(Agent::Ling);
    calls
        .last()
        .map(|c| {
            c.thread()
                .into_iter()
                .map(|(_, t)| t)
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default()
}

/// From the app's page she runs a home tool, finds and runs another app's
/// action, and runs the app's own tool — in one turn, with the app's text
/// and folder — and the next turn at home holds nothing of the app.
#[tokio::test]
async fn at_an_app_she_has_her_whole_set_and_the_apps_own() {
    let script = vec![
        tool("use_tool", json!({"name": "Read", "args": {"path": "plan.txt"}})),
        tool("find_tools", json!({"what": "jukebox"})),
        tool(
            "use_tool",
            json!({"name": "jukebox/Play", "args": {"what": "jazz"}}),
        ),
        tool("Saw", json!({"what": "a plank"})),
        text("All done."),
        text("Home."),
    ];
    let (w, _) = day_world_at(12, Setup::default().script(Agent::Ling, script)).await;
    install_bench(&w).await;
    install_jukebox(&w, "jukebox").await;
    std::fs::write(
        w.home.linggen_home().join("skills/bench/plan.txt"),
        "PLAN-IN-THE-FOLDER",
    )
    .unwrap();
    let day = the_day(&w).await;
    turn_at(
        &w,
        &day,
        Some("bench"),
        "Saw a plank to some jazz.",
        Agent::Ling,
    )
    .await;
    let seen = results(&w);
    for ran in ["PLAN-IN-THE-FOLDER", "playing jazz", "sawed a plank"] {
        assert!(seen.contains(ran), "{ran} did not come back: {seen}");
    }
    turn_at(&w, &day, None, "And at home?", Agent::Ling).await;

    let calls = w.model.calls_of(Agent::Ling);
    has(&calls[0], &["Saw", "AskUser", "find_tools", "use_tool", "mcp__memory__memory_search"]);
    let sent = calls[0].text();
    // In hand are the app's and her memory; the rest is a line each, and she
    // is not told to work as on code.
    for hers in ["Read", "Write", "WebSearch", "browser_open"] {
        assert!(!calls[0].tool_names().iter().any(|n| n == hers), "{hers} is sent in full");
        assert!(sent.contains(hers), "{hers} is not in the directory");
    }
    assert!(sent.contains("## How to respond") && !sent.contains("Tool Usage Guidelines"));
    assert!(sent.contains("You run bench."), "the app's text");
    assert!(
        sent.contains("Your other tools") && sent.contains("jukebox/Play"),
        "the directory"
    );
    assert_eq!(
        sent.matches("You are Ling — Linggen itself").count(),
        1,
        "who she is, once"
    );
    let home = calls.last().unwrap();
    has(home, HERS);
    assert!(
        !home.tool_names().contains(&"Saw".to_string()),
        "the app's tool came home"
    );
    assert!(
        !home.text().contains("You run bench."),
        "the app's text came home"
    );
    w.assert_all_scripted();
}

/// The same in the app's own chat, with the daily session off.
#[tokio::test]
async fn in_an_apps_own_chat_she_has_her_whole_set_too() {
    let w = World::start(
        Setup::default()
            .setting_off()
            .script(Agent::Ling, vec![text("Here.")]),
    )
    .await;
    install_bench(&w).await;
    let sid = w
        .api
        .create_session(json!({"title": "Bench", "skill": "bench"}))
        .await;
    turn_at(&w, &sid, Some("bench"), "Hello.", Agent::Ling).await;
    let call = &w.model.calls_of(Agent::Ling)[0];
    has(call, &["Saw", "find_tools", "use_tool"]);
}

/// An app that names no tools works with hers: they are in hand as at home.
#[tokio::test]
async fn at_an_app_that_names_no_tools_hers_are_in_hand() {
    let (w, _) = day_world_at(12, Setup::default().script(Agent::Ling, vec![text("Here.")])).await;
    install_bench_with(&w, "").await;
    let day = the_day(&w).await;
    turn_at(&w, &day, Some("bench"), "Hello.", Agent::Ling).await;
    let call = &w.model.calls_of(Agent::Ling)[0];
    has(call, HERS);
    has(call, &["Saw"]);
}

/// The prompt export of the page shows the prompt and the tools its turn is
/// sent: a page's chat in the day, an app's own chat, and a private app's.
#[tokio::test]
async fn the_export_shows_the_set_the_turn_is_sent() {
    for (daily, private) in [(true, false), (false, false), (false, true)] {
        let (w, _) = day_world_at(
            12,
            Setup::default().script(Agent::Ling, vec![text("Hello.")]),
        )
        .await;
        set_agent(&w, json!({"daily_session": daily})).await;
        install_bench_with(
            &w,
            &format!("allowed-tools: [AskUser]\nprivate-talk: {private}\n"),
        )
        .await;
        let sid = w
            .api
            .create_session(json!({"title": "Bench", "skill": "bench"}))
            .await;
        turn_at(&w, &sid, Some("bench"), "Hello.", Agent::Ling).await;
        let call = &w.model.calls_of(Agent::Ling)[0];
        assert_eq!(sid.starts_with("sess-day-"), daily, "{sid}");
        let of_the_page = format!(
            "/api/chat/system-prompt?project_root=&agent_id=ling&session_id={sid}&skill_name=bench"
        );
        let export = w.api.get(&of_the_page).await;
        let mut shown: Vec<String> = export["tools"]
            .as_array()
            .unwrap_or_else(|| panic!("{export}"))
            .iter()
            .map(|t| {
                t["function"]["name"]
                    .as_str()
                    .or(t["name"].as_str())
                    .unwrap()
                    .to_string()
            })
            .collect();
        let mut sent = call.tool_names();
        shown.sort();
        sent.sort();
        assert_eq!(shown, sent, "daily {daily}, private {private}");
        assert_eq!(shown.contains(&"find_tools".to_string()), !private);
        let prompt = export["system_prompt"].as_str().unwrap();
        assert_eq!(
            prompt,
            call.body["messages"][0]["content"].as_str().unwrap(),
            "daily {daily}, private {private}"
        );
    }
}

// ── The app's grants are the app's ─────────────────────────────────────────

/// An app named `name` whose block grants its own folder and `~/notes`, to
/// edit; `names` is its `allowed-tools` line, or nothing.
async fn install_noter(w: &World, name: &str, names: &str) {
    let dir = w.home.linggen_home().join("skills").join(name);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::create_dir_all(w.home.home().join("notes")).unwrap();
    let skill = format!(
        "---\nname: {name}\ndescription: Keeps notes.\n{names}cwd: ~/.linggen/skills/{name}\n\
         permission:\n  paths:\n    - {{ path: ~/.linggen/skills/{name}, mode: edit }}\n    - {{ path: ~/notes, mode: edit }}\n\
         ---\n\nYou keep notes.\n"
    );
    std::fs::write(dir.join("SKILL.md"), skill).unwrap();
    w.api.post("/api/skills/reload", json!({})).await;
}

fn write(path: &str) -> Reply {
    tool("Write", json!({"path": path, "content": "kept"}))
}

/// Send `message` from `page` and answer each question with `pick`; returns
/// how many were asked.
async fn turn_answering(
    w: &World,
    sid: &str,
    page: Option<&str>,
    message: &str,
    pick: &str,
) -> usize {
    let mark = w.mark();
    say(w, sid, page, message).await;
    let mut answered: Vec<String> = Vec::new();
    loop {
        match w.wait_run(sid, Agent::Ling, mark).await {
            RunEnd::Finished => return answered.len(),
            RunEnd::Asked(ask) => {
                let id = ask["question_id"].as_str().unwrap_or_default().to_string();
                if !answered.contains(&id) {
                    w.api.answer(&ask, pick).await;
                    answered.push(id);
                }
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
        }
    }
}

/// An app's block is the app's reach, not hers: at its place her Write in
/// the app's folder runs unasked, and outside it asks though the block
/// grants that folder to edit. The person's answer is kept for this place —
/// asked once, not again in the same turn or the next.
#[tokio::test]
async fn her_write_outside_the_apps_folder_asks_though_the_apps_block_grants_it() {
    let script = vec![
        write("inside.txt"),
        write("~/notes/one.txt"),
        write("~/notes/two.txt"),
        text("Written."),
        write("~/notes/three.txt"),
        text("Written again."),
    ];
    let (w, _) = day_world_at(12, Setup::default().script(Agent::Ling, script)).await;
    install_noter(&w, "noter", "allowed-tools: [AskUser]\n").await;
    let day = the_day(&w).await;
    let asked = turn_answering(&w, &day, Some("noter"), "Keep these.", "grant:at").await;
    assert_eq!(asked, 1, "{}", results(&w));
    assert_eq!(
        turn_answering(&w, &day, Some("noter"), "One more.", "grant:at").await,
        0,
        "asked again"
    );
    let notes = w.home.home().join("notes");
    for file in ["one.txt", "two.txt", "three.txt"] {
        assert!(notes.join(file).exists(), "{file}: {}", results(&w));
    }
    assert!(w
        .home
        .linggen_home()
        .join("skills/noter/inside.txt")
        .exists());
}

/// Refused, nothing outside the app's folder is written.
#[tokio::test]
async fn a_refused_write_outside_the_apps_folder_writes_nothing() {
    let script = vec![write("~/notes/one.txt"), text("Left it.")];
    let (w, _) = day_world_at(12, Setup::default().script(Agent::Ling, script)).await;
    install_noter(&w, "noter", "allowed-tools: [AskUser]\n").await;
    let day = the_day(&w).await;
    assert_eq!(
        turn_answering(&w, &day, Some("noter"), "Keep this.", "deny").await,
        1
    );
    assert!(!w.home.home().join("notes/one.txt").exists());
}

/// Nor through a subagent: where the app names no set the child holds hers,
/// and asks where she would.
#[tokio::test]
async fn her_subagent_outside_the_apps_folder_asks_too() {
    let script = vec![
        tool(
            "Task",
            json!({"target_agent_id": "ling", "task": "SUBTASK keep a note"}),
        ),
        write("inside.txt"),
        write("~/notes/one.txt"),
        text("Left it."),
        text("It left it."),
    ];
    let (w, _) = day_world_at(12, Setup::default().script(Agent::Ling, script)).await;
    install_noter(&w, "noter", "").await;
    let day = the_day(&w).await;
    let mark = w.mark();
    say(&w, &day, Some("noter"), "Have it kept.").await;
    let mut asked = Vec::new();
    while let RunEnd::Asked(ask) = w.wait_run(&day, Agent::Ling, mark).await {
        let what = ask["questions"][0]["question"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let task = what.starts_with("Task");
        w.api
            .answer(&ask, if task { "grant:at" } else { "deny" })
            .await;
        asked.push(what);
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        assert!(asked.len() < 20, "{asked:?}");
    }
    assert!(
        asked.iter().any(|q| q.contains("notes/one.txt")),
        "never asked: {asked:?}"
    );
    assert!(
        !asked.iter().any(|q| q.contains("inside.txt")),
        "the app's folder asks: {asked:?}"
    );
    assert!(!w.home.home().join("notes/one.txt").exists());
    assert!(w
        .home
        .linggen_home()
        .join("skills/noter/inside.txt")
        .exists());
}

/// A tool the app itself names keeps the reach its block gives it.
#[tokio::test]
async fn a_tool_the_app_names_keeps_the_blocks_reach() {
    let script = vec![write("~/notes/one.txt"), text("Written.")];
    let (w, _) = day_world_at(12, Setup::default().script(Agent::Ling, script)).await;
    install_noter(&w, "noter", "allowed-tools: [Write]\n").await;
    let day = the_day(&w).await;
    assert_eq!(
        turn_answering(&w, &day, Some("noter"), "Keep this.", "deny").await,
        0
    );
    assert!(w.home.home().join("notes/one.txt").exists());
}

/// What she was granted at home is not granted at the app.
#[tokio::test]
async fn a_grant_given_at_home_is_not_hers_at_the_app() {
    let script = vec![
        write("~/desk/one.txt"),
        text("Written."),
        write("~/desk/two.txt"),
        text("Left it."),
    ];
    let (w, _) = day_world_at(12, Setup::default().script(Agent::Ling, script)).await;
    std::fs::create_dir_all(w.home.home().join("desk")).unwrap();
    install_bench(&w).await;
    let day = the_day(&w).await;
    assert_eq!(
        turn_answering(&w, &day, None, "Write it.", "grant:at").await,
        1
    );
    assert_eq!(
        turn_answering(&w, &day, Some("bench"), "And here.", "deny").await,
        1,
        "home's grant came along"
    );
    assert!(
        w.home.home().join("desk/one.txt").exists() && !w.home.home().join("desk/two.txt").exists()
    );
}

// ── Home is whole again after ──────────────────────────────────────────────

/// What home's turn is sent: its tools, and its prompt's text.
fn sent_home(call: &Call) -> (Vec<String>, String) {
    let mut names = call.tool_names();
    names.sort();
    (
        names,
        call.body["messages"][0]["content"]
            .as_str()
            .unwrap_or_default()
            .to_string(),
    )
}

/// Home's turn after `at_the_app` is the one before it: the same tools, the
/// same prompt.
async fn home_is_whole_after(replies: Vec<Reply>, at_the_app: impl AsyncFnOnce(&World, &str)) {
    let mut script = vec![text("Home.")];
    script.extend(replies);
    script.push(text("Home again."));
    let (w, _) = day_world_at(12, Setup::default().script(Agent::Ling, script)).await;
    install_bench(&w).await;
    install_jukebox(&w, "jukebox").await;
    let day = the_day(&w).await;
    turn_at(&w, &day, None, "Hello.", Agent::Ling).await;
    at_the_app(&w, &day).await;
    turn_at(&w, &day, None, "Hello again.", Agent::Ling).await;
    let calls = w.model.calls_of(Agent::Ling);
    has(&calls[1], AT_AN_APP);
    has(&calls[1], &["Saw"]);
    assert_eq!(sent_home(&calls[0]), sent_home(calls.last().unwrap()));
}

/// After a turn that took up another skill at the app, too: it is lent
/// there, the app's text and tools stay, and nothing of either comes home.
#[tokio::test]
async fn home_is_whole_after_a_turn_at_the_app() {
    let replies = vec![
        tool("Skill", json!({"skill": "jukebox"})),
        tool("Tune", json!({})),
        tool("Saw", json!({"what": "a leg"})),
        text("Done."),
    ];
    home_is_whole_after(replies, async |w, day| {
        turn_at(w, day, Some("bench"), "Saw.", Agent::Ling).await;
        let calls = w.model.calls_of(Agent::Ling);
        let after_skill = &calls[2];
        has(after_skill, AT_AN_APP);
        has(after_skill, &["Saw", "Tune"]);
        let seen = results(w);
        assert!(
            seen.contains("tuned") && seen.contains("sawed a leg"),
            "{seen}"
        );
    })
    .await;
}

#[tokio::test]
async fn home_is_whole_after_a_failed_turn_at_the_app() {
    home_is_whole_after(vec![error(400, "no such thing")], async |w, day| {
        let mark = w.mark();
        say(w, day, Some("bench"), "Saw.").await;
        w.finish_run(day, Agent::Ling, mark).await;
    })
    .await;
}

#[tokio::test]
async fn home_is_whole_after_an_interrupted_turn_at_the_app() {
    let long = tool(
        "Bash",
        json!({"cmd": "echo started > started.txt; sleep 120", "timeout_ms": 180_000}),
    );
    home_is_whole_after(vec![long], async |w, day| {
        let mark = w.mark();
        say(w, day, Some("bench"), "Wait.").await;
        let started = w.home.linggen_home().join("skills/bench/started.txt");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while !started.exists() {
            assert!(
                std::time::Instant::now() < deadline,
                "the command never ran: {}",
                results(w)
            );
            for ask in w.api.pending(day, Some("ling")).await {
                w.api.answer(&ask, "grant:all").await;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        let events = w.events();
        let run = events
            .iter()
            .rev()
            .find_map(|e| {
                (e["kind"] == "content_block" && e["data"]["tool"] == "Bash")
                    .then(|| e["run_id"].as_str())?
            })
            .expect("the Bash block's run");
        w.api
            .post("/api/agent-cancel", json!({"run_id": run}))
            .await;
        w.finish_run(day, Agent::Ling, mark).await;
    })
    .await;
}

/// `/name` at an app's page: that turn runs on the named skill's set, as at
/// home, and the app's next turn has hers again.
#[tokio::test]
async fn a_slash_command_at_the_app_runs_on_that_skills_set() {
    let (w, _) = day_world_at(
        12,
        Setup::default().script(Agent::Ling, vec![text("One."), text("Two.")]),
    )
    .await;
    install_bench(&w).await;
    install_noter(&w, "noter", "allowed-tools: [AskUser]\n").await;
    let day = the_day(&w).await;
    turn_at(&w, &day, Some("bench"), "/noter a line", Agent::Ling).await;
    turn_at(&w, &day, Some("bench"), "And now?", Agent::Ling).await;
    let calls = w.model.calls_of(Agent::Ling);
    lacks_hers(&calls[0], "the slash turn");
    has(&calls[1], AT_AN_APP);
    has(&calls[1], &["Saw"]);
}

// ── Memory ─────────────────────────────────────────────────────────────────

/// At an app, whether it keeps memory (`memory-context`) or not, she carries
/// the owner's memory section, finds a row about the person and none of
/// another project's, and what she saves stands in the app's folder.
#[tokio::test]
async fn she_reads_and_writes_memory_at_the_app() {
    if !crate::support::memory::embedder_available() {
        return skipped(
            "she_reads_and_writes_memory_at_the_app",
            "no embedding model on this machine",
        );
    }
    for keeps in ["", "memory-context: What the bench remembers.\n"] {
        memory_at_the_bench(keeps).await;
    }
}

async fn memory_at_the_bench(keeps: &str) {
    let search = |query: &str| tool("mcp__memory__memory_search", json!({"query": query}));
    let add = json!({"content": "Alex likes walnut for the bench.", "type": "preference", "from": "user"});
    let script = vec![
        search("Alex prefers short answers in plain English"),
        search("Harbor code always uses tabs for indentation"),
        tool("mcp__memory__memory_add", add),
        text("Noted."),
    ];
    let setup = Setup {
        embedder: true,
        memory_rows: Some("alex.json"),
        ..Setup::default()
    };
    let (w, _) = day_world_at(12, setup.script(Agent::Ling, script)).await;
    install_bench_with(&w, &format!("allowed-tools: [AskUser]\n{keeps}")).await;
    let day = the_day(&w).await;
    turn_at(&w, &day, Some("bench"), "I like walnut.", Agent::Ling).await;
    let calls = w.model.calls_of(Agent::Ling);
    let prompt = calls[0].body["messages"][0]["content"].as_str().unwrap();
    for part in [
        "ferry pilot",
        "Usage rules for the always-on rows",
        "Memory scopes here: bench",
    ] {
        assert!(
            prompt.contains(part),
            "{keeps:?}: no {part:?} in the prompt"
        );
    }
    let nudge = "Memory capture: before finishing this turn";
    assert!(
        calls[0].text().contains(nudge),
        "{keeps:?}: the reminder to save"
    );
    let seen = results(&w);
    assert!(
        seen.contains("short answers in plain English"),
        "{keeps:?}: {seen}"
    );
    // The row ends with a full stop, her query does not.
    let harbor = "Harbor code always uses tabs for indentation.";
    assert!(
        !seen.contains(harbor),
        "{keeps:?}, another project's row: {seen}"
    );
    let rows = w
        .memory
        .call("list", json!({"limit": 50}))
        .await
        .to_string();
    assert!(rows.contains(harbor), "the store has no such row: {rows}");
    let saved: String = rows
        .split("walnut")
        .nth(1)
        .unwrap_or_default()
        .chars()
        .take(900)
        .collect();
    assert!(
        saved.contains("skills/bench"),
        "{keeps:?}, not the app's: {rows}"
    );
}

// ── Every other turn keeps the app's narrow set ────────────────────────────

/// The companion beside her holds what the app names for her.
#[tokio::test]
async fn the_companion_at_the_table_keeps_what_the_app_names_for_her() {
    let (w, _) = day_world_at(
        12,
        Setup::default().script(Agent::Yinyue, vec![text("Here.")]),
    )
    .await;
    install_bench(&w).await;
    let day = the_day(&w).await;
    turn_at(&w, &day, Some("bench"), "@银月 look at this", Agent::Yinyue).await;
    let call = &w.model.calls_of(Agent::Yinyue)[0];
    lacks_hers(call, "the companion");
    assert!(call.tool_names().contains(&"AskUser".to_string()));
    assert!(
        !call.tool_names().contains(&"Saw".to_string()),
        "{:?}",
        call.tool_names()
    );
}

/// A subagent started at the place holds the app's set, not hers.
#[tokio::test]
async fn a_subagent_started_at_the_place_keeps_the_apps_set() {
    let task = tool(
        "Task",
        json!({"target_agent_id": "ling", "task": "SUBTASK count the planks"}),
    );
    let script = vec![task, text("Counted."), text("It counted.")];
    let (w, _) = day_world_at(12, Setup::default().script(Agent::Ling, script)).await;
    install_bench_with(&w, "allowed-tools: [AskUser, Task]\n").await;
    let day = the_day(&w).await;
    say(&w, &day, Some("bench"), "Have it counted.").await;
    crate::day_session::grant_until(&w, "bench", 3).await;
    let child = &w.model.calls_of(Agent::Ling)[1];
    assert!(child.text().contains("SUBTASK"), "not the subagent's call");
    lacks_hers(child, "the subagent");
}

/// An app's one-off job — a session of it with tools withheld — is its own.
#[tokio::test]
async fn an_apps_one_off_keeps_the_apps_set() {
    let (w, _) = day_world_at(
        12,
        Setup::default().script(Agent::Ling, vec![text("Done.")]),
    )
    .await;
    install_bench(&w).await;
    let sid = w
        .api
        .create_session(json!({"title": "job", "skill": "bench", "withheld_tools": ["Bash"]}))
        .await;
    turn_at(&w, &sid, Some("bench"), "Do the job.", Agent::Ling).await;
    let call = &w.model.calls_of(Agent::Ling)[0];
    lacks_hers(call, "the one-off");
    assert!(call.tool_names().contains(&"Saw".to_string()));
}

/// A private app's own chat keeps its narrow set, with the daily session on
/// and off.
#[tokio::test]
async fn a_private_apps_chat_keeps_its_narrow_set() {
    for daily in [true, false] {
        let (w, _) = day_world_at(
            12,
            Setup::default().script(Agent::Ling, vec![text("Kept.")]),
        )
        .await;
        set_agent(&w, json!({"daily_session": daily})).await;
        install_bench_with(&w, "allowed-tools: [AskUser]\nprivate-talk: true\n").await;
        let mark = w.mark();
        let sent = w
            .api
            .post(
                "/api/chat",
                json!({"project_root": w.work(), "message": "Count.", "skill_name": "bench"}),
            )
            .await;
        let sid = sent["session_id"]
            .as_str()
            .unwrap_or_else(|| panic!("{sent}"))
            .to_string();
        w.finish_run(&sid, Agent::Ling, mark).await;
        let call = &w.model.calls_of(Agent::Ling)[0];
        lacks_hers(call, "a private app");
        assert!(call.tool_names().contains(&"Saw".to_string()));
    }
}

/// Another person's phone, held to the apps and models the owner gave them
/// and to its level.
#[tokio::test]
async fn another_persons_turn_keeps_the_apps_set() {
    use crate::person_lan::{pair_friends_phone_with, set_people, wait_for_the_phone, Lan};
    use reqwest::Method;
    let setup = Setup {
        lan: true,
        ..Setup::default()
    }
    .script(Agent::Ling, vec![text("For you.")]);
    let (w, _) = day_world_at(12, setup).await;
    install_bench_with(&w, "allowed-tools: [AskUser]\ndata: per-account\n").await;
    pair_friends_phone_with(&w, json!({"contract": 1}));
    let lan = Lan::new(&w);
    wait_for_the_phone(&lan).await;
    set_people(
        &w,
        json!({"people": {"u-friend": {"apps": ["bench"], "models": ["fake-ling"]}}}),
    )
    .await;
    let mark = w.mark();
    let body = json!({"project_root": w.work(), "message": "Hello.", "skill_name": "bench"});
    let (status, sent) = lan.send(Method::POST, "/api/chat", Some(body)).await;
    assert_eq!(status, 200, "{sent}");
    let sid = sent["session_id"]
        .as_str()
        .unwrap_or_else(|| panic!("{sent}"))
        .to_string();
    w.finish_run(&sid, Agent::Ling, mark).await;
    let call = &w.model.calls_of(Agent::Ling)[0];
    assert!(
        call.text().contains("You run bench."),
        "the friend's turn did not stand at the app"
    );
    lacks_hers(call, "another person");
}

/// A model with no native tools is told of the app's tools only.
#[tokio::test]
async fn a_model_with_no_native_tools_keeps_the_apps_set() {
    let setup = Setup::default().script(Agent::Ling, vec![text("Hello.")]);
    let w = World::start_with_home(setup, |home| {
        let config = std::fs::read_to_string(home.config_path()).unwrap();
        std::fs::write(
            home.config_path(),
            config.replacen("supports_tools = true", "supports_tools = false", 1),
        )
        .unwrap();
    })
    .await;
    set_agent(&w, json!({"daily_session": true})).await;
    install_bench(&w).await;
    let day = the_day(&w).await;
    turn_at(&w, &day, Some("bench"), "Hello.", Agent::Ling).await;
    let call = &w.model.calls_of(Agent::Ling)[0];
    let sent = call.text();
    assert!(
        call.tool_names().is_empty(),
        "the model took native tools: {:?}",
        call.tool_names()
    );
    assert!(sent.contains("Saw"), "the app's tool is not described");
    for hers in ["find_tools", "browser_open", "recent_activity"] {
        assert!(!sent.contains(hers), "{hers} is described");
    }
}

/// A mission and a delegated run stand at no app's place: neither is given
/// her directory.
#[tokio::test]
async fn a_mission_and_a_delegated_run_keep_their_own_sets() {
    let w = World::start(
        Setup::default().script(Agent::Ling, vec![text("The lamp is lit."), text("Done.")]),
    )
    .await;
    crate::missions::install_beacon(&w.home.linggen_home().join("skills"));
    w.api.post("/api/skills/reload", json!({})).await;
    crate::missions::run_once(&w).await;
    let run = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": "agent_run", "arguments": {"prompt": "Say done."}}});
    w.api.post("/mcp", run).await;
    let calls = w.model.calls_of(Agent::Ling);
    assert_eq!(calls.len(), 2);
    for (call, who) in calls.iter().zip(["the mission", "the delegate"]) {
        let names = call.tool_names();
        for tool in ["find_tools", "use_tool", "AppTool"] {
            assert!(
                !names.contains(&tool.to_string()),
                "{who} was offered {tool}: {names:?}"
            );
        }
    }
}

/// `/name` in a plain chat: that turn runs on the skill's own set.
#[tokio::test]
async fn a_slash_command_in_a_plain_chat_runs_on_the_skills_set() {
    let w = World::start(Setup::default().script(Agent::Ling, vec![text("Sawed.")])).await;
    install_bench(&w).await;
    let sid = w.api.create_session(json!({"title": "Chat"})).await;
    w.turn(&sid, &w.work(), "/bench a plank", Agent::Ling).await;
    let calls = w.model.calls_of(Agent::Ling);
    lacks_hers(&calls[0], "the slash turn");
    assert!(calls[0].tool_names().contains(&"Saw".to_string()));
}

/// The `Skill` tool in a plain chat: the turn keeps the set it began with.
#[tokio::test]
async fn the_skill_tool_in_a_plain_chat_keeps_the_turns_set() {
    let script = vec![tool("Skill", json!({"skill": "bench"})), text("Read it.")];
    let w = World::start(Setup::default().script(Agent::Ling, script)).await;
    install_bench(&w).await;
    let sid = w.api.create_session(json!({"title": "Chat"})).await;
    w.turn(&sid, &w.work(), "Use the bench.", Agent::Ling).await;
    let calls = w.model.calls_of(Agent::Ling);
    let names = calls[1].tool_names();
    assert!(
        names.contains(&"Read".to_string()) && names.contains(&"Saw".to_string()),
        "{names:?}"
    );
    assert!(
        calls[1].text().contains("You run bench."),
        "she was not given the skill's text"
    );
}
