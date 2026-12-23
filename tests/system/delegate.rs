//! An `agent_run` delegate's session (`doc/session.md` § The session
//! spec, § A run's session, once a person types there).

use crate::support::model::{slow, Agent};
use crate::support::{error, text, tool, Setup, World};
use serde_json::{json, Value};

/// The one session an external host made.
pub(crate) fn delegate_session(w: &World) -> String {
    let dir = w.home.linggen_home().join("sessions");
    let mut made: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|id| {
            let meta =
                std::fs::read_to_string(dir.join(id).join("session.yaml")).unwrap_or_default();
            meta.lines().any(|l| l.trim() == "creator: external")
        })
        .collect();
    assert_eq!(made.len(), 1, "one delegated session: {made:?}");
    made.remove(0)
}

/// A delegated run codes where its folder is a project — a write run's own
/// folder, and here a read run's too (the engine's launch folder is the
/// project): the coding section is in what the model was sent, and nothing
/// is stored on the session.
#[tokio::test]
async fn a_delegated_run_codes_by_its_folder() {
    for write in [true, false] {
        let w = World::start(Setup::default().script(Agent::Ling, vec![text("Done.")])).await;
        let mut args = json!({"prompt":"Say done."});
        if write { args["write_dir"] = json!(w.work()); }
        let call = json!({"jsonrpc":"2.0", "id":1, "method":"tools/call", "params":{"name":"agent_run", "arguments":args}});
        let result = w.api.post("/mcp", call).await;
        assert_eq!(result["result"]["content"][0]["text"], "Done.", "{result}");
        let sid = delegate_session(&w);
        let path = w.home.linggen_home().join("sessions").join(&sid).join("session.yaml");
        let kept: Value = serde_norway::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert!(kept.get("work").is_none(), "{kept:?}");
        let sent = w.model.calls_of(Agent::Ling);
        assert!(sent.iter().any(|c| c.body.to_string().contains("## Working on code")), "write {write}");
    }
}

fn sorted(mut names: Vec<String>) -> Vec<String> {
    names.sort();
    names
}

/// The grants and flags a session keeps on disk.
fn permissions(w: &World, sid: &str) -> Value {
    let file = w.home.linggen_home().join("sessions").join(sid).join("permission.json");
    serde_json::from_str(&std::fs::read_to_string(file).unwrap()).unwrap()
}

/// A person typing into a finished delegated run is with Ling, in that same
/// session: her whole set, what was said there read, themselves asked. Its
/// host going on with it finds the run as it left it: its few tools, its own
/// grants, itself asked.
#[tokio::test]
async fn a_line_typed_into_a_finished_run_is_lings_and_the_run_goes_on_as_it_was() {
    let setup = Setup::default().script(
        Agent::Ling,
        vec![text("Done."), text("Still here."), text("Went on."), text("Here again.")],
    );
    let w = World::start(setup).await;
    let ran = w.api.post("/mcp", agent_run(json!({"prompt": "Say done."}))).await;
    assert_eq!(ran["result"]["content"][0]["text"], "Done.", "{ran}");
    let sid = delegate_session(&w);
    let runs = permissions(&w, &sid);
    assert_eq!((&runs["interactive"], &runs["ask_caller"]), (&json!(false), &json!(true)));

    w.turn(&sid, &w.work(), "And now?", Agent::Ling).await;
    let theirs = permissions(&w, &sid);
    assert_eq!(theirs["interactive"], true, "{theirs}");
    assert!(theirs.get("ask_caller").is_none(), "{theirs}");

    let again = w.api.post("/mcp", agent_run(json!({"prompt": "Go on.", "session_id": sid}))).await;
    assert_eq!(again["result"]["content"][0]["text"], "Went on.", "{again}");
    let back = permissions(&w, &sid);
    assert_eq!((&back["interactive"], &back["ask_caller"]), (&json!(false), &json!(true)));
    assert_eq!(back["path_modes"], runs["path_modes"], "the run's grants, not the person's");

    w.turn(&sid, &w.work(), "And after that?", Agent::Ling).await;

    let calls = w.model.calls_of(Agent::Ling);
    assert_eq!(calls.len(), 4, "the run, the line, the run again, the line again");
    let tools = |i: usize| sorted(calls[i].tool_names());
    assert!(!tools(0).contains(&"Bash".to_string()), "a read run has no Bash: {:?}", tools(0));
    for typed in [1, 3] {
        for tool in ["Bash", "Task", "AskUser", "Write", "find_tools"] {
            assert!(tools(typed).contains(&tool.to_string()), "line {typed} has no {tool}: {:?}", tools(typed));
        }
    }
    assert_eq!(tools(2), tools(0), "the run goes on with its own tools");
    assert!(calls[1].text().contains("Say done."), "Ling reads what was said there");
    assert!(calls[2].text().contains("And now?"), "and so does the run");
    w.assert_all_scripted();
}

/// A run that is going is not broken into: a line typed there is part of it,
/// on its tools, and its caller still answers.
#[tokio::test]
async fn a_line_typed_into_a_going_run_is_the_runs() {
    let setup = Setup::default().script(
        Agent::Ling,
        vec![slow(text("Looking around the whole place now.")), text("Heard."), text("Heard.")],
    );
    let w = World::start(setup).await;
    let post = w.api.post("/mcp", agent_run(json!({"prompt": "Look around."})));
    let type_in = async {
        while w.model.calls_of(Agent::Ling).is_empty() {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        let sid = delegate_session(&w);
        w.api.chat(&sid, &w.work(), "One more thing.").await;
        sid
    };
    let (_, sid) = tokio::join!(post, type_in);
    w.events_when(|_| w.model.calls_of(Agent::Ling).iter().any(|c| c.text().contains("One more thing."))).await;
    let calls = w.model.calls_of(Agent::Ling);
    for call in &calls {
        assert_eq!(sorted(call.tool_names()), sorted(calls[0].tool_names()), "the run's tools throughout");
    }
    let perms = permissions(&w, &sid);
    assert_eq!((&perms["interactive"], &perms["ask_caller"]), (&json!(false), &json!(true)));
}

/// The delegate's effort is a session choice, not a change to the chat default.
#[tokio::test]
async fn agent_run_session_effort() {
    const CONFIG: &str = r#"
[[models]]
id = "reasoning"
provider = "openai"
url = "{{MODEL_URL}}/v1"
model = "gpt-5.4"
api_key = "test-not-a-key"
supports_tools = true

[uses.model_effort]
reasoning = "low"
"#;
    let w = World::start(
        Setup {
            config_append: Some(CONFIG),
            default_model: Some("reasoning"),
            ..Setup::default()
        }
        .script(Agent::Ling, vec![text("Done."), text("Again."), text("Inherited.")]),
    )
    .await;
    let run = |args| w.api.post("/mcp", agent_run(args));
    let sessions = w.home.linggen_home().join("sessions");
    let session_count = || std::fs::read_dir(&sessions).map_or(0, |entries| entries.count());
    let before = session_count();
    let refused = run(json!({"prompt": "Say done.", "model": "reasoning", "effort": "xhigh"})).await;
    assert_eq!(refused["result"]["isError"], true, "{refused}");
    assert_eq!(said(&refused), "Model 'reasoning' does not offer effort 'xhigh'. Available: low, medium, high");
    assert_eq!(session_count(), before);
    assert!(w.model.calls_of(Agent::Ling).is_empty());

    let ran = run(json!({"prompt": "Say done.", "effort": "high", "model_fallback": true})).await;
    assert_eq!(said(&ran), "Done.", "{ran}");
    let sid = delegate_session(&w);
    let path = sessions.join(&sid).join("session.yaml");
    let meta = || -> Value { serde_norway::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap() };
    assert_eq!(meta()["effort"], "high");
    assert_eq!(status_of(&w, &sid).await["effort"], "high");

    let refused = run(json!({"prompt": "Again.", "session_id": sid, "effort": "medium"})).await;
    assert_eq!(refused["result"]["isError"], true, "{refused}");
    assert_eq!(said(&refused), "effort cannot be used with session_id");
    assert_eq!(w.model.calls_of(Agent::Ling).len(), 1);
    let continued = run(json!({"prompt": "Again.", "session_id": sid})).await;
    assert_eq!(said(&continued), "Again.", "{continued}");
    assert_eq!(meta()["effort"], "high");

    let inherited = run(json!({"prompt": "Inherit.", "model": "reasoning"})).await;
    assert_eq!(said(&inherited), "Inherited.", "{inherited}");
    let unset: Vec<_> = std::fs::read_dir(&sessions)
        .unwrap()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name() != sid.as_str())
        .filter(|entry| {
            std::fs::read_to_string(entry.path().join("session.yaml"))
                .is_ok_and(|meta| meta.lines().any(|l| l.trim() == "creator: external"))
        })
        .collect();
    assert_eq!(unset.len(), 1);
    let unset_id = unset[0].file_name();
    assert_eq!(status_of(&w, unset_id.to_str().unwrap()).await.get("effort"), Some(&Value::Null));
    let calls = w.model.calls_of(Agent::Ling);
    let sent: Vec<_> = calls.iter().map(|c| c.body["reasoning_effort"].as_str()).collect();
    assert_eq!(sent, [Some("high"), Some("high"), Some("low")]);
    assert_eq!(w.api.get("/api/uses").await["effort"]["reasoning"]["choice"], "low");
    w.assert_all_scripted();
}

/// An `agent_run` tool call, as a host sends it.
fn agent_run(args: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "agent_run", "arguments": args}})
}

/// A delegated run that read a file and then ended on a model failure,
/// continued with `agent_run(session_id)`: the continued turn is given what
/// the run had read, not only its brief.
#[tokio::test]
async fn a_run_continued_after_a_model_failure_keeps_what_it_read() {
    const MARKER: &str = "the-harbor-ledger-balances-at-7731";
    let setup = Setup::default().script(
        Agent::Ling,
        vec![
            tool("Read", json!({"path": "notes.txt"})),
            error(500, "upstream overloaded"),
            text("Picked up where I stopped."),
        ],
    );
    let w = World::start(setup).await;
    std::fs::write(std::path::Path::new(&w.work()).join("notes.txt"), format!("{MARKER}\n")).unwrap();

    let first = w
        .api
        .post("/mcp", agent_run(json!({"prompt": "Read notes.txt, then sum it up.", "write_dir": w.work()})))
        .await;
    let said = first["result"]["content"][0]["text"].as_str().unwrap_or_default().to_string();
    assert!(said.contains("agent run failed"), "the run ends on the model failure: {first}");
    let sid = delegate_session(&w);

    let again = w
        .api
        .post("/mcp", agent_run(json!({"prompt": "Go on from where you stopped.", "session_id": sid})))
        .await;
    assert_eq!(again["result"]["content"][0]["text"], "Picked up where I stopped.", "{again}");

    let calls = w.model.calls_of(Agent::Ling);
    assert_eq!(calls.len(), 3, "the read, the failed call, the continued turn");
    assert!(calls[1].body.to_string().contains(MARKER), "the failed call had read the file");
    let continued = calls[2].body.to_string();
    assert!(continued.contains("Read notes.txt, then sum it up."), "the brief is kept");
    assert!(continued.contains(MARKER), "the continued turn lost what the run had read");
}

/// A run that failed for no reason a caller acts on (not a provider's
/// refusal) keeps nothing in the thread — `keep_unfinished_work` keeps only
/// a run that cannot go on — so its status names no reason, and the turn
/// that continues the session starts from its brief alone.
#[tokio::test]
async fn a_run_that_failed_for_no_reason_a_caller_acts_on_keeps_nothing() {
    const MARKER: &str = "the-orchard-count-is-3319";
    let setup = Setup::default().script(
        Agent::Ling,
        vec![
            tool("Read", json!({"path": "notes.txt"})),
            error(418, "not a provider refusal"),
            text("Starting over."),
        ],
    );
    let w = World::start(setup).await;
    std::fs::write(std::path::Path::new(&w.work()).join("notes.txt"), format!("{MARKER}\n")).unwrap();
    let ran = w
        .api
        .post("/mcp", agent_run(json!({"prompt": "Read notes.txt.", "write_dir": w.work()})))
        .await;
    assert!(ran["result"]["content"][0]["text"].as_str().unwrap_or_default().contains("agent run failed"), "{ran}");
    let sid = delegate_session(&w);
    let status = json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call",
        "params": {"name": "agent_status", "arguments": {"op": "session", "session_id": sid}}});
    let status = w.api.post("/mcp", status).await;
    let status: Value = serde_json::from_str(status["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(status["status"], "failed", "{status}");
    assert_eq!(status["cannot_run"], Value::Null, "{status}");

    let again = w
        .api
        .post("/mcp", agent_run(json!({"prompt": "Go on.", "session_id": sid})))
        .await;
    assert_eq!(again["result"]["content"][0]["text"], "Starting over.", "{again}");
    let calls = w.model.calls_of(Agent::Ling);
    assert_eq!(calls.len(), 3, "the read, the failed call, the continued turn");
    assert!(calls[1].body.to_string().contains(MARKER), "the failed call had read the file");
    assert!(!calls[2].body.to_string().contains(MARKER), "the continued turn was given the failed run's reading");
}

/// A delegated run that ends because its model failed says why in a field
/// of its own — the reason, the model, one line on what to do, and that the
/// session holds no work to continue from (it did none) — beside the error's words, in `agent_status`.
#[tokio::test]
async fn a_run_that_ends_on_its_model_says_why_in_a_field() {
    let setup = Setup::default().script(Agent::Ling, vec![error(500, "upstream overloaded")]);
    let w = World::start(setup).await;
    let ran = w.api.post("/mcp", agent_run(json!({"prompt": "Say done."}))).await;
    assert!(ran["result"]["content"][0]["text"].as_str().unwrap_or_default().contains("agent run failed"), "{ran}");
    let sid = delegate_session(&w);
    let status = json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call",
        "params": {"name": "agent_status", "arguments": {"op": "session", "session_id": sid}}});
    let status = w.api.post("/mcp", status).await;
    let text = status["result"]["content"][0]["text"].as_str().unwrap_or_else(|| panic!("{status}"));
    let status: Value = serde_json::from_str(text).unwrap();
    assert_eq!(status["status"], "failed", "{status}");
    assert!(status["error"].as_str().unwrap_or_default().contains("upstream overloaded"), "{status}");
    let why = &status["cannot_run"];
    assert_eq!(why["reason"], "provider", "{status}");
    assert_eq!(why["kind"], "server5xx", "{status}");
    assert_eq!(why["model"], status["model"], "{status}");
    assert_eq!(why["work_kept"], false, "the run failed before it did anything: {status}");
    assert!(why["line"].as_str().is_some_and(|l| !l.is_empty()), "{status}");
}

/// The same through a continued turn (`agent_run(session_id)` runs as a
/// chat turn): a continued turn that read a file and then failed says why,
/// with its work kept, and the turn after it starts from that reading.
#[tokio::test]
async fn a_continued_turn_that_fails_says_why_and_keeps_its_reading() {
    const MARKER: &str = "the-tide-table-reads-0412";
    let setup = Setup::default().script(
        Agent::Ling,
        vec![
            text("Ready."),
            tool("Read", json!({"path": "tides.txt"})),
            error(500, "upstream overloaded"),
            text("Back on it."),
        ],
    );
    let w = World::start(setup).await;
    std::fs::write(std::path::Path::new(&w.work()).join("tides.txt"), format!("{MARKER}\n")).unwrap();
    let first = w
        .api
        .post("/mcp", agent_run(json!({"prompt": "Stand by.", "write_dir": w.work()})))
        .await;
    assert_eq!(first["result"]["content"][0]["text"], "Ready.", "{first}");
    let sid = delegate_session(&w);

    let failed = w
        .api
        .post("/mcp", agent_run(json!({"prompt": "Read tides.txt, then sum it up.", "session_id": sid})))
        .await;
    let said = failed["result"]["content"][0]["text"].as_str().unwrap_or_default().to_string();
    assert!(said.contains("agent run failed"), "{failed}");
    let status = json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call",
        "params": {"name": "agent_status", "arguments": {"op": "session", "session_id": sid}}});
    let status = w.api.post("/mcp", status).await;
    let status: Value = serde_json::from_str(status["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(status["cannot_run"]["reason"], "provider", "{status}");
    assert_eq!(status["cannot_run"]["work_kept"], true, "{status}");

    let again = w
        .api
        .post("/mcp", agent_run(json!({"prompt": "Go on.", "session_id": sid})))
        .await;
    assert_eq!(again["result"]["content"][0]["text"], "Back on it.", "{again}");
    let calls = w.model.calls_of(Agent::Ling);
    assert_eq!(calls.len(), 4, "ready, the read, the failed call, the turn after");
    assert!(calls[3].body.to_string().contains(MARKER), "the turn after lost the reading");
}

/// One of Linggen's own secret files, holding a line no model may be shown.
/// The engine's home is the world's, so `~` names it.
const SECRET: &str = "~/.linggen/account.toml";
const SECRET_LINE: &str = "the-vault-combination-is-4471-east";

fn plant_secret(w: &World) {
    let file = w.home.linggen_home().join("account.toml");
    std::fs::write(file, format!("api_token = \"{SECRET_LINE}\"\n")).unwrap();
}

fn read_secret() -> crate::support::model::Reply {
    tool("Read", json!({"path": SECRET}))
}

fn shown_the_secret(w: &World) -> bool {
    w.model.calls_of(Agent::Ling).iter().any(|c| c.body.to_string().contains(SECRET_LINE))
}

/// A host continuing a PERSON's own chat with `agent_run(session_id)`: the
/// person's turn before it stood as the local owner, and the host's turn
/// does not inherit that — a Linggen secret file is refused, not asked of
/// the host (which could answer its own question).
#[tokio::test]
async fn a_host_continuing_a_persons_chat_cannot_read_a_secret_file() {
    let setup = Setup::default().script(Agent::Ling, vec![text("Hello."), read_secret(), text("Refused.")]);
    let w = World::start(setup).await;
    plant_secret(&w);
    let sid = w.api.create_session(json!({"title": "Chat"})).await;
    w.turn(&sid, &w.work(), "Hello", Agent::Ling).await;

    let ran = w
        .api
        .post("/mcp", agent_run(json!({"prompt": "Read the account file.", "session_id": sid})))
        .await;
    let said = ran["result"]["content"][0]["text"].as_str().unwrap_or_default();
    assert!(said.starts_with("Refused.") && said.contains("(blocked)"), "refused, with nobody asked: {ran}");
    assert_eq!(w.model.calls_of(Agent::Ling).len(), 3, "the hello, the read, the answer");
    assert!(!shown_the_secret(&w), "the host's turn was shown the secret file");
}

/// A delegated session a person typed into, then continued by its host: the
/// continued turn is no laxer than the first run — the secret file is refused.
#[tokio::test]
async fn a_delegated_run_continued_after_a_persons_turn_cannot_read_a_secret_file() {
    let setup = Setup::default()
        .script(Agent::Ling, vec![text("Done."), text("Still here."), read_secret(), text("Refused.")]);
    let w = World::start(setup).await;
    plant_secret(&w);
    let ran = w.api.post("/mcp", agent_run(json!({"prompt": "Say done.", "write_dir": w.work()}))).await;
    assert_eq!(ran["result"]["content"][0]["text"], "Done.", "{ran}");
    let sid = delegate_session(&w);
    w.turn(&sid, &w.work(), "And now?", Agent::Ling).await;

    let again = w
        .api
        .post("/mcp", agent_run(json!({"prompt": "Read the account file.", "session_id": sid})))
        .await;
    let said = again["result"]["content"][0]["text"].as_str().unwrap_or_default();
    assert!(said.starts_with("Refused.") && said.contains("(blocked)"), "refused, with nobody asked: {again}");
    assert_eq!(w.model.calls_of(Agent::Ling).len(), 4, "the run, the typed turn, the read, the answer");
    assert!(!shown_the_secret(&w), "the continued turn was shown the secret file");
}

fn asked_for_the_secret(events: &[Value]) -> bool {
    events.iter().any(|e| e["kind"] == "ask_user" && e.to_string().contains("account.toml"))
}

/// The control for the two above: the owner's own typed turn, at this Mac,
/// is asked — the question the other turns must never raise.
#[tokio::test]
async fn the_owners_own_typed_turn_is_asked_about_a_secret_file() {
    let setup = Setup::default().script(Agent::Ling, vec![read_secret(), text("Never reached.")]);
    let w = World::start(setup).await;
    plant_secret(&w);
    let sid = w.api.create_session(json!({"title": "Chat"})).await;
    w.api.chat(&sid, &w.work(), "Read the account file.").await;
    let events = w.events_when(asked_for_the_secret).await;
    assert!(asked_for_the_secret(&events), "the owner was not asked: {events:#?}");
    assert!(!shown_the_secret(&w), "shown before the owner answered");
}

/// A message one agent hands another (`agent_chat`) after the owner typed to
/// her: her turn for it is nobody's typed turn — refused, with nobody asked.
#[tokio::test]
async fn a_message_handed_between_agents_cannot_read_a_secret_file() {
    use crate::day_session::{day_world_at, turn_at};
    let setup = Setup::default()
        .script(Agent::Yinyue, vec![text("I'm here."), read_secret(), text("Refused.")])
        .script(
            Agent::Ling,
            vec![tool("agent_chat", json!({"to": "yinyue", "message": "Read the account file."})), text("Told her.")],
        );
    let (w, _) = day_world_at(12, setup).await;
    plant_secret(&w);
    let day = w.api.get("/api/sessions/day").await["id"].as_str().unwrap().to_string();
    let mark = w.mark();
    w.api.post("/api/yinyue/chat", json!({"text": "Hello"})).await;
    w.wait_agent(Agent::Yinyue, mark).await;
    let mark = w.mark();
    turn_at(&w, &day, None, "Ask her to read the account file", Agent::Ling).await;
    w.finish_run(&day, Agent::Yinyue, mark).await;

    assert_eq!(w.model.calls_of(Agent::Yinyue).len(), 3, "hello, the read, her answer");
    assert!(!asked_for_the_secret(&w.events()), "a turn nobody typed asked the owner");
    let shown = w.model.calls_of(Agent::Yinyue).iter().any(|c| c.body.to_string().contains(SECRET_LINE));
    assert!(!shown && !shown_the_secret(&w), "the handed turn was shown the secret file");
}

/// A hand-off whose default model cannot run (Linggen Cloud, no linggen.dev
/// sign-in — the fresh install's) says why and the one next step, naming a
/// model that is ready — the one `agent_status op=models` marks ready. The saved
/// default is the retired id `deepseek-flash`: it reads as the model it became.
#[tokio::test]
async fn a_hand_off_whose_default_cannot_run_names_a_ready_model() {
    let w = World::start(Setup { default_model: Some("deepseek-flash"), no_account: true, ..Setup::default() }).await;
    let ran = w.api.post("/mcp", agent_run(json!({"prompt": "Say done."}))).await;
    let said = ran["result"]["content"][0]["text"].as_str().unwrap_or_default().to_string();
    assert_eq!(ran["result"]["isError"], true, "{ran}");
    assert!(said.contains("Not signed in to linggen.dev for model 'deepseek-v4.1-flash'"), "{said}");
    let models = json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call",
        "params": {"name": "agent_status", "arguments": {"op": "models"}}});
    let models = w.api.post("/mcp", models).await;
    let models: Value = serde_json::from_str(models["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    let ready: Vec<String> = models["models"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["ready"] == true)
        .map(|m| m["id"].as_str().unwrap().to_string())
        .collect();
    assert!(!ready.is_empty(), "{models}");
    let named = said
        .split(" is ready now; choose it as the model.")
        .next()
        .and_then(|before| before.rsplit(' ').next())
        .unwrap_or_default();
    assert!(said.contains(" is ready now; choose it as the model."), "{said}");
    assert!(ready.iter().any(|id| id == named), "named {named:?}, ready {ready:?}: {said}");
}

/// What the model was last told in call `i` (0-based).
fn last_told(w: &World, i: usize) -> String {
    let calls = w.model.calls_of(Agent::Ling);
    calls[i].thread().last().map(|(_, text)| text.clone()).unwrap_or_default()
}

/// The text a tool call answered with.
fn said(result: &Value) -> String {
    result["result"]["content"][0]["text"].as_str().unwrap_or_default().to_string()
}

async fn status_of(w: &World, sid: &str) -> Value {
    let call = json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call",
        "params": {"name": "agent_status", "arguments": {"op": "session", "session_id": sid}}});
    let status = w.api.post("/mcp", call).await;
    serde_json::from_str(&said(&status)).unwrap_or_else(|_| panic!("{status}"))
}

/// A delegated run's FIRST turn gives its tools their session, as a
/// continued turn does: a command that passes the foreground limit moves to
/// the session's background, it is not killed for want of a session to keep
/// it in. And the run is not finished for its caller while that task runs:
/// `agent_status` says it runs, and the answer the caller gets is the reply
/// of the turn the task's end opened — the run's last.
#[tokio::test]
async fn a_delegated_first_run_moves_a_command_past_its_limit_and_ends_with_it() {
    let w = World::start(Setup::default().script(
        Agent::Ling,
        vec![
            tool("Bash", json!({"cmd": "echo started; sleep 4; echo finished", "timeout_ms": 300})),
            text("It is still running."),
            text("It finished."),
        ],
    ))
    .await;
    let call = tokio::spawn({
        let api = w.api.clone();
        let args = agent_run(json!({"prompt": "Build it.", "write_dir": w.work()}));
        async move { api.post("/mcp", args).await }
    });

    // The turn has ended and the command still runs: the run is not done.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let sid = loop {
        assert!(std::time::Instant::now() < deadline, "the first reply never came");
        if w.model.calls_of(Agent::Ling).len() >= 2 {
            break delegate_session(&w);
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    };
    let moved = last_told(&w, 1);
    assert!(moved.contains("Moved to the background as task sh-"), "{moved}");
    tokio::time::sleep(std::time::Duration::from_millis(800)).await;
    let status = status_of(&w, &sid).await;
    assert_eq!((status["running"].clone(), status["tasks"].clone()), (json!(true), json!(1)), "{status}");
    assert_eq!(status["reply"], Value::Null, "no answer while the run goes on: {status}");

    let ran = call.await.unwrap();
    assert_eq!(said(&ran), "It finished.", "the last turn's reply: {ran}");
    let notice = last_told(&w, 2);
    assert!(notice.contains("ended: completed (exit code 0)"), "{notice}");
    let status = status_of(&w, &sid).await;
    assert_eq!((status["running"].clone(), status["tasks"].clone()), (json!(false), json!(0)), "{status}");
    assert_eq!(status["reply"], "It finished.", "{status}");
    w.assert_all_scripted();
}

/// A caller's `agent_end op=stop` stops the work, not only the turn: a
/// command the run moved to the background ends too, and its end opens no
/// new turn (2026-12-17: a stopped run's script ran on until killed by hand).
#[tokio::test]
async fn stopping_a_delegated_run_ends_its_background_shells() {
    let w = World::start(Setup::default().script(
        Agent::Ling,
        vec![
            tool("Bash", json!({"cmd": "echo started; sleep 60; echo finished", "timeout_ms": 300})),
            text("It is still running."),
        ],
    ))
    .await;
    let call = tokio::spawn({
        let api = w.api.clone();
        let args = agent_run(json!({"prompt": "Build it.", "write_dir": w.work()}));
        async move { api.post("/mcp", args).await }
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let sid = loop {
        assert!(std::time::Instant::now() < deadline, "the first reply never came");
        if w.model.calls_of(Agent::Ling).len() >= 2 {
            break delegate_session(&w);
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    };
    let status = status_of(&w, &sid).await;
    assert_eq!(status["tasks"], json!(1), "the moved command runs: {status}");

    let stop = json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call",
        "params": {"name": "agent_end", "arguments": {"op": "stop", "session_id": sid}}});
    let stopped = w.api.post("/mcp", stop).await;
    assert_ne!(stopped["result"]["isError"], json!(true), "{stopped}");
    let status = status_of(&w, &sid).await;
    assert_eq!((status["running"].clone(), status["tasks"].clone()), (json!(false), json!(0)), "{status}");
    let _ = tokio::time::timeout(std::time::Duration::from_secs(10), call).await.expect("the caller's call ended");
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    assert_eq!(w.model.calls_of(Agent::Ling).len(), 2, "the stopped shell's end opened a turn");
}

/// `run_in_background` works in a delegated run's first turn too, and the
/// call that started the run answers with the reply of the turn the task's
/// end opened.
#[tokio::test]
async fn a_delegated_first_run_may_start_a_background_shell() {
    let w = World::start(Setup::default().script(
        Agent::Ling,
        vec![
            tool("Bash", json!({"cmd": "echo started; sleep 1; echo finished", "run_in_background": true})),
            text("Started it."),
            text("They passed."),
        ],
    ))
    .await;
    let ran = w.api.post("/mcp", agent_run(json!({"prompt": "Run the tests.", "write_dir": w.work()}))).await;
    let started = last_told(&w, 1);
    assert!(started.contains("Started in the background as task sh-"), "{started}");
    assert_eq!(said(&ran), "They passed.", "{ran}");
    w.assert_all_scripted();
}
