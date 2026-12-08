//! An app's actions are found through a short index in the prompt and run
//! through the one `AppTool` (doc/agent-spec.md § AppTool): the tools a plain
//! session is sent do not grow with the apps installed, and Yinyue runs an
//! app's action in two model calls.
//!
//! Every app here is a made-up fixture installed by its test.

use crate::support::model::Agent;
use crate::support::{text, tool, Setup, World};
use serde_json::json;

/// Install a made-up app `name` whose tools are `tools` (SKILL.md `tools:`
/// entries, already indented), with an edit grant on its own folder.
pub(crate) async fn install_app(w: &World, name: &str, about: &str, tools: &str) {
    install_app_with(w, name, about, "", tools).await
}

/// [`install_app`] with more frontmatter lines (`outside-agents: closed\n`, say).
pub(crate) async fn install_app_with(w: &World, name: &str, about: &str, front: &str, tools: &str) {
    let dir = w.home.linggen_home().join(format!("skills/{name}"));
    std::fs::create_dir_all(&dir).expect("app dir");
    let text = format!(
        "---\nname: {name}\ndescription: {about}\ncwd: {dir}\n{front}permission:\n  paths:\n    - {{ path: {dir}, mode: edit }}\ntools:\n{tools}---\n\nYou run {name}.\n",
        dir = dir.display()
    );
    std::fs::write(dir.join("SKILL.md"), text).expect("SKILL.md");
    w.api.post("/api/skills/reload", json!({})).await;
}

/// One declared action: its class word, whether it is offered `anywhere` or
/// kept `here`, in its app.
pub(crate) fn action(name: &str, class: &str, anywhere: bool, cmd: &str) -> String {
    let word = if anywhere { "anywhere" } else { "here" };
    unmarked(name, class, cmd).replace("    args:\n", &format!("    reach: {word}\n    args:\n"))
}

/// One declared action with no `reach:`: Ling's, and nobody else's.
pub(crate) fn unmarked(name: &str, class: &str, cmd: &str) -> String {
    format!(
        "  - name: {name}\n    description: The {name} action.\n    cmd: \"{cmd}\"\n    tier: {class}\n    args:\n      what:\n        type: string\n        description: What to {name}.\n"
    )
}

/// An app with a read, an edit and a destructive action, all `anywhere`.
pub(crate) async fn install_jukebox(w: &World, name: &str) {
    install_jukebox_with(w, name, "").await
}

/// [`install_jukebox`] with more frontmatter lines (`data: per-account\n`, say).
pub(crate) async fn install_jukebox_with(w: &World, name: &str, front: &str) {
    let tools = [
        action("List", "read", true, "echo listing"),
        action("Play", "edit", true, "echo playing {{what}}"),
        action("Delete", "destructive", true, "echo deleted {{what}}"),
        action("Tune", "read", false, "echo tuned"),
    ]
    .concat();
    install_app_with(w, name, "Plays music on this Mac.", front, &tools).await;
}

/// The characters of tool schema a call carried.
pub(crate) fn schema_chars(call: &crate::support::model::Call) -> usize {
    call.body["tools"].to_string().len()
}

/// A plain Ling session is sent the same tool schemas whatever apps are
/// installed: an app adds a line to the prompt's index and nothing to the
/// tools. The number is printed (`-- --nocapture`).
#[tokio::test]
async fn a_plain_sessions_tool_schema_does_not_grow_with_the_apps_installed() {
    let setup = Setup::default().script(
        Agent::Ling,
        vec![text("One."), text("Two.")],
    );
    let w = World::start(setup).await;
    for n in 1..=6 {
        install_jukebox(&w, &format!("box{n}")).await;
    }
    let sid = w.api.create_session(json!({"title": "Chat"})).await;
    w.turn(&sid, &w.work(), "Hello.", Agent::Ling).await;
    install_jukebox(&w, "box7").await;
    let sid = w.api.create_session(json!({"title": "Chat"})).await;
    w.turn(&sid, &w.work(), "Hello again.", Agent::Ling).await;

    let calls = w.model.calls_of(Agent::Ling);
    let (six, seven) = (schema_chars(&calls[0]), schema_chars(&calls[1]));
    eprintln!("tool schema of a plain Ling session: {six} chars with six apps, {seven} with seven");
    assert_eq!(six, seven, "an app grew the tool schema");
    assert!(six > 0, "no tools were sent");
    w.assert_all_scripted();
}

/// The index names an app with an action offered anywhere, and its actions'
/// names — and an app whose actions are all its own, none; with no such app
/// there is no section at all.
#[tokio::test]
async fn the_prompt_indexes_the_apps_with_actions_offered_anywhere() {
    let setup = Setup::default().script(Agent::Ling, vec![text("One."), text("Two.")]);
    let w = World::start(setup).await;
    let tools = action("Tune", "read", false, "echo tuned");
    install_app(&w, "radio", "Only plays in its own page.", &tools).await;
    let sid = w.api.create_session(json!({"title": "Chat"})).await;
    w.turn(&sid, &w.work(), "Hello.", Agent::Ling).await;
    install_jukebox(&w, "jukebox").await;
    let sid = w.api.create_session(json!({"title": "Chat"})).await;
    w.turn(&sid, &w.work(), "Hello again.", Agent::Ling).await;

    let calls = w.model.calls_of(Agent::Ling);
    assert!(calls[0].text().contains("Your other tools"));
    let seen = calls[1].text();
    assert!(seen.contains("Your other tools"), "no directory");
    assert!(!seen.contains("Apps you can reach"));
    assert!(seen.contains("jukebox/List") && seen.contains("jukebox/Play") && seen.contains("jukebox/Delete"), "{seen}");
    assert!(!seen.contains("radio/Tune"), "private action is indexed");
    w.assert_all_scripted();
}

/// "放首歌" to Yinyue: she finds the action in her directory, calls it and
/// answers once she has the result — two model calls, the result in her second.
#[tokio::test]
async fn asked_to_play_yinyue_runs_the_action_in_two_model_calls() {
    let play = tool("AppTool", json!({"app": "jukebox", "tool": "Play", "args": {"what": "jazz"}}));
    let setup = Setup::default().script(Agent::Yinyue, vec![play, text("Playing jazz.")]);
    let w = World::start(setup).await;
    install_jukebox(&w, "jukebox").await;
    let mark = w.mark();
    w.api.post("/api/yinyue/chat", json!({"text": "放首轻音乐"})).await;
    w.wait_agent(Agent::Yinyue, mark).await;

    let calls = w.model.calls_of(Agent::Yinyue);
    assert_eq!(calls.len(), 2, "her call that emits AppTool, and her answer after the result");
    assert!(calls[1].text().contains("playing jazz"), "the result did not reach her: {}", calls[1].text());
    // Asked, she has Ling's directory, the app's actions among its lines.
    assert!(calls[0].text().contains("jukebox/Play"), "she was not shown the action: {}", calls[0].text());
    assert!(w.model.calls_of(Agent::Ling).is_empty(), "no message went to Ling");
    w.assert_all_scripted();
}

/// In the day's session at another app, Ling can use a CFO-like app's tool.
#[tokio::test]
async fn ling_at_another_app_uses_the_ledger_in_the_day() {
    let balance = tool("use_tool", json!({"name": "ledger/Balance", "args": {"what": "restaurants"}}));
    let setup = Setup::default().script(Agent::Ling, vec![balance, text("The balance is 42.")]);
    let (w, _) = crate::day_session::day_world_at(12, setup).await;
    let tools = unmarked("Balance", "read", "echo balance is 42 for {{what}}");
    install_app_with(&w, "ledger", "Tracks spending.", "outside-agents: closed\n", &tools).await;
    let day = w.api.create_session(json!({"title": "Dice", "skill": "dice"})).await;
    assert!(day.starts_with("sess-day-"), "{day}");
    crate::day_session::turn_at(&w, &day, Some("dice"), "What did I spend?", Agent::Ling).await;
    let calls = w.model.calls_of(Agent::Ling);
    assert!(calls[0].text().contains("ledger/Balance"), "{}", calls[0].text());
    assert!(calls[1].text().contains("balance is 42 for restaurants"), "{}", calls[1].text());
    w.assert_all_scripted();
}

/// An action with no `reach:` is Ling's from a plain chat: in the directory,
/// and run through `use_tool`; one marked `here` is neither.
#[tokio::test]
async fn ling_uses_an_unmarked_action_from_a_plain_chat() {
    let tune = |name: &str| tool("use_tool", json!({"name": name, "args": {"what": "jazz"}}));
    let script = vec![tune("radio/Tune"), tune("radio/Lock"), text("Tuned.")];
    let w = World::start(Setup::default().script(Agent::Ling, script)).await;
    let tools = unmarked("Tune", "read", "echo tuned {{what}}") + &action("Lock", "read", false, "echo locked {{what}}");
    install_app(&w, "radio", "Plays stations.", &tools).await;
    let sid = w.api.create_session(json!({"title": "Chat"})).await;
    w.turn(&sid, &w.work(), "Tune to jazz.", Agent::Ling).await;

    let calls = w.model.calls_of(Agent::Ling);
    assert!(calls[0].text().contains("radio/Tune"), "not in the directory");
    assert!(!calls[0].text().contains("radio/Lock"), "what is kept here is listed");
    assert!(calls[1].text().contains("tuned jazz"), "{}", calls[1].text());
    assert!(!calls[2].text().contains("locked jazz"), "what is kept here ran: {}", calls[2].text());
    w.assert_all_scripted();
}
