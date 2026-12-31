//! A live talk as one open turn of its session (doc/session.md § Typed or
//! spoken), with no voice service: this test plays the page, which opens the
//! talk, sends what a voice asks for and what was said, and stands at `next`.
//! Beside it the text side works on what the voice hands it
//! (`live_talk::watch`): a look starts only for her ask and at hang-up; the
//! fake model answers every look SILENT unless a test scripts its looks
//! (`Setup::looks`); every test that has a typed turn counts its calls.

use crate::app_index::{action, install_app_with, unmarked};
use crate::person_lan::lan_address;
use crate::support::model::{slow, Agent, Call, ASKS, LOOK};
use crate::support::peer::Peer;
use crate::support::{text, tool, Setup, World};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

/// A page holding a talk in `sid`.
struct Page<'w> {
    w: &'w World,
    sid: String,
    /// What OPEN answered.
    opened: Value,
}

impl<'w> Page<'w> {
    async fn open(w: &'w World, sid: &str, app: Option<&'static str>, more: Value) -> Page<'w> {
        let (status, opened) = try_open(w, sid, app, more).await;
        assert_eq!(status, 200, "{opened}");
        Page {
            w,
            sid: sid.to_string(),
            opened,
        }
    }

    fn talk(&self) -> &str {
        self.opened["talk"].as_str().unwrap()
    }

    async fn post(&self, door: &str, mut body: Value) -> Value {
        body["session_id"] = json!(self.sid);
        body["talk"] = self.opened["talk"].clone();
        let (status, got) = self
            .w
            .api
            .post_with_status(&format!("/api/live/{door}"), body)
            .await;
        assert_eq!(status, 200, "{door}: {got}");
        got
    }

    async fn call(&self, id: &str, name: &str, args: Value) -> Value {
        self.post("call", json!({"id": id, "name": name, "args": args}))
            .await
    }

    async fn say(&self, lines: &[(&str, &str, &str)]) -> Value {
        let rows: Vec<Value> = lines
            .iter()
            .map(|(id, who, text)| json!({"id": id, "who": who, "text": text}))
            .collect();
        self.post("rows", json!({"rows": rows})).await
    }

    /// Her line that asked the card `card` aloud, heard: the page marks it.
    async fn asks(&self, id: &str, card: &str, text: &str) -> Value {
        self.post(
            "rows",
            json!({"rows": [{"id": id, "who": "ling", "text": text, "asks": card}]}),
        )
        .await
    }

    /// Stand at `next` until it tells something after event `after`.
    async fn next(&self, after: u64) -> Value {
        for _ in 0..3 {
            let got = self.post("next", json!({"after": after})).await;
            if got["events"] != json!([]) || got.get("ended").is_some() {
                return got;
            }
        }
        panic!("nothing was told after {after}");
    }

    /// Stand at `next` until the talk is over: why it is.
    async fn ended(&self) -> Value {
        let mut after = 0;
        loop {
            let got = self.next(after).await;
            if let Some(why) = got.get("ended") {
                return why.clone();
            }
            after = got["events"].as_array().unwrap().last().unwrap()["n"]
                .as_u64()
                .unwrap();
        }
    }

    /// A command that runs for two minutes, running once this returns.
    async fn stall(&self) {
        let begun = self.call("stall", "Stall", json!({})).await;
        assert!(
            begun["state"] == "working" || begun["state"] == "waiting_for_yes",
            "{begun}"
        );
        until("the command running", async || {
            for card in self.w.api.pending(&self.sid, None).await {
                self.w.api.answer(&card, "grant:all").await;
            }
            !bench_file(self.w, "stalling.txt").is_empty()
        })
        .await;
    }

    /// Ended, and its session let go.
    async fn end(&self) {
        let mark = self.w.mark();
        assert_eq!(self.post("end", json!({})).await["state"], "ended");
        self.w.finish_run(&self.sid, Agent::Ling, mark).await;
    }
}

async fn try_open(w: &World, sid: &str, app: Option<&str>, more: Value) -> (u16, Value) {
    let mut body = json!({"session_id": sid, "app": app});
    for (key, value) in more.as_object().unwrap() {
        body[key] = value.clone();
    }
    w.api.post_with_status("/api/live/open", body).await
}

/// The fixture app: a read, a slow one, one that runs until stopped, and one
/// that is always asked about — each named instant, so a voice calls
/// it herself (`live.instant`).
async fn install_bench(w: &World) {
    let tools = [
        action("Look", "read", false, "echo looked at {{what}}"),
        action(
            "Saw",
            "read",
            false,
            "echo started >> sawing.txt; sleep 3; echo sawed {{what}}",
        ),
        action(
            "Stall",
            "read",
            false,
            "echo started > stalling.txt; sleep 120",
        ),
        action(
            "Burn",
            "destructive",
            false,
            "echo burned {{what}} >> burned.txt; echo burned {{what}}",
        ),
    ];
    install_app_with(w, "bench", "A test workbench.", BENCH_LIVE, &tools.concat()).await;
}

/// The bench's tools a voice holds.
const BENCH_LIVE: &str = "live:\n  instant: [Look, Saw, Stall, Burn]\n";

fn bench_file(w: &World, name: &str) -> String {
    std::fs::read_to_string(w.home.linggen_home().join("skills/bench").join(name))
        .unwrap_or_default()
}

async fn until(what: &str, mut seen: impl AsyncFnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !seen().await {
        assert!(Instant::now() < deadline, "never: {what}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// Type `words` in `sid` after a talk and wait for their own turn's end. Not
/// `World::turn`, which takes the first run that ends after the send: a look
/// still running after the hang-up (`watch::Talk::hung_up`) may be it.
async fn typed_after_the_talk(w: &World, sid: &str, words: &str) {
    let mark = w.mark();
    let sent = w.api.chat(sid, &w.work(), words).await;
    assert_eq!(sent["agent_id"], "ling", "routed elsewhere: {sent}");
    let started = format!("Starting agent loop for role Lead (depth=0) task: {words}");
    let ended = || {
        let log = w.engine.log_since(mark);
        let line = log.lines().find(|l| l.ends_with(&started));
        let run = line.and_then(|l| l.split('[').nth(1)?.split(']').next().map(str::to_string));
        run.is_some_and(|run| {
            log.lines()
                .any(|l| l.contains("run/finish") && l.contains(&format!("run_id={run} ")))
        })
    };
    until(&format!("the turn of {words:?} ended"), async || ended()).await;
}

async fn card_in(w: &World, sid: &str) -> Value {
    let mut card = Value::Null;
    until("a card on the screen", async || {
        card = w
            .api
            .pending(sid, Some("ling"))
            .await
            .first()
            .cloned()
            .unwrap_or_default();
        !card.is_null()
    })
    .await;
    card
}

/// The tools of a call and its system prompt, without the memory server's
/// tools, which join when it has connected.
fn told(call: &Call) -> (Vec<String>, String) {
    let mut names: Vec<String> = call
        .tool_names()
        .into_iter()
        .filter(|n| !n.starts_with("mcp__"))
        .collect();
    names.sort();
    let system = &call.body["messages"][0];
    assert_eq!(system["role"], "system");
    (names, system["content"].to_string())
}

/// What was said and done in `sid`, in the file's order: who, and the words
/// (or the tool) of each row that is not a note.
fn kept(w: &World, sid: &str) -> Vec<String> {
    let rows = w.rows(sid);
    let line = |r: &crate::support::rows::Row| match r.call_by("ling") {
        Some(tool) => Some(format!("call {tool}")),
        None if r.is_observation => None,
        None if matches!(r.from_id.as_str(), "user" | "ling") => {
            Some(format!("{}: {}", r.from_id, r.content))
        }
        None => None,
    };
    rows.iter().filter_map(line).collect()
}

/// At home: the talk is given slice 1's instruction and cards, its calls run,
/// what was said is in the next typed turn, and that turn is told what a typed
/// turn before the talk was.
#[tokio::test]
async fn a_talk_at_home_is_a_turn_the_next_typed_one_goes_on_from() {
    let w = World::start(Setup::default().script(
        Agent::Ling,
        vec![text("Hello."), text("You told me: figs.")],
    ))
    .await;
    std::fs::write(format!("{}/fruit.txt", w.work()), "the fruit is a fig").unwrap();
    let sid = w
        .api
        .create_session(json!({"title": "Chat", "project_root": w.work()}))
        .await;
    w.turn(&sid, &w.work(), "Hi there.", Agent::Ling).await;

    let page = Page::open(&w, &sid, None, json!({"hangs_up": true})).await;
    let export = w
        .api
        .export_for_a_voice(&sid, "ling", &w.work(), None)
        .await;
    let names = |tools: &Value| -> Vec<String> {
        let own = tools
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["name"].as_str());
        own.filter(|n| !n.starts_with("memory") && !n.starts_with("recent"))
            .map(str::to_string)
            .collect()
    };
    assert_eq!(names(&page.opened["tools"]), names(&export["tools"]));
    // The names a page's own tools must keep clear of: the file its tests read.
    let shared: Value =
        serde_json::from_str(include_str!("../../src/server/live_talk/page_cases.json")).unwrap();
    let in_hand = shared["in_hand"].as_array().unwrap();
    assert!(
        page.opened["tools"]
            .as_array()
            .unwrap()
            .iter()
            .all(|t| in_hand.contains(&t["name"])),
        "{}",
        page.opened["tools"]
    );
    let said = page.opened["instruction"].as_str().unwrap();
    for part in [
        "## Who you are",
        "## How you speak here",
        "Your text side is you too",
        "This talk was opened on",
    ] {
        assert!(said.contains(part), "{part}\n{said}");
    }
    // The silent check of a promise with no call is the page's to send, and no part of what she is told.
    let check = page.opened["promise_check"].as_str().unwrap();
    assert!(check.starts_with("This is a silent check"), "{check}");
    assert!(!said.contains(check));
    assert!(!said.contains("What goes on here now"));
    assert_eq!(
        page.opened["rows"],
        json!([{"who": "person", "text": "Hi there."}, {"who": "ling", "text": "Hello."}])
    );

    let kept_ids = page
        .say(&[
            ("l1", "person", "What fruit did I write down?"),
            ("l2", "ling", "Let me look."),
        ])
        .await;
    assert_eq!(kept_ids, json!({"kept": ["l1", "l2"]}));
    let read = page.call("c1", "text_side", json!({"op": "read"})).await;
    assert_eq!(read["state"], "done", "{read}");
    assert!(
        read["result"]
            .as_str()
            .unwrap()
            .starts_with("[your text side]"),
        "{read}"
    );
    // A line sent again is one row, and the first words stay.
    page.say(&[("l2", "ling", "Other words."), ("l3", "ling", "A fig.")])
        .await;
    page.end().await;
    assert_eq!(page.next(0).await, json!({"events": [], "ended": "ended"}));
    assert_eq!(
        w.model.calls_of(Agent::Ling).len(),
        1,
        "no typed turn ran while a voice talked"
    );
    until("the text side's look", async || !w.model.looks().is_empty()).await;

    typed_after_the_talk(&w, &sid, "What was it?").await;
    let want = [
        "user: Hi there.",
        "ling: Hello.",
        "user: What fruit did I write down?",
        "ling: Let me look.",
        "call text_side",
        "ling: A fig.",
    ];
    assert_eq!(kept(&w, &sid)[..6], want);
    let calls = w.model.calls_of(Agent::Ling);
    assert_eq!(calls.len(), 2);
    let thread: Vec<String> = calls[1]
        .thread()
        .into_iter()
        .map(|(role, text)| format!("{role}: {text}"))
        .collect();
    let at = |what: &str| {
        thread
            .iter()
            .position(|l| l.contains(what))
            .unwrap_or_else(|| panic!("{what}: {thread:#?}"))
    };
    let (asked, read) = (at("What fruit did I write down?"), at("[call text_side"));
    assert!(
        asked < read && read < at("assistant: A fig."),
        "{thread:#?}"
    );
    assert!(at("assistant: A fig.") < at("What was it?"), "{thread:#?}");
    assert_eq!(
        told(&calls[1]),
        told(&calls[0]),
        "a typed turn is as it was before the talk"
    );

    // The person's line is marked as heard, hers is the run's, as a typed
    // reply is; the chat's history draws the call above her words.
    let raw = w.raw_rows(&sid);
    let row = |id: &str| {
        raw.iter()
            .find(|r| r["client_id"] == id)
            .unwrap_or_else(|| panic!("{id}"))
            .clone()
    };
    assert_eq!(
        (&row("l1")["heard"], &row("l1")["from_id"]),
        (&json!(true), &json!("user"))
    );
    assert!(
        row("l3")["run_id"].is_string() && row("l3").get("heard").is_none_or(|h| h == false),
        "{}",
        row("l3")
    );
    let history = w.api.history(&sid, &w.work()).await.to_string();
    assert!(
        history.contains("A fig.") && !history.contains("interrupted"),
        "{history}"
    );
    w.assert_all_scripted();
}

/// At an ordinary app: its own tools beside the cards, the page's text after
/// who she is, every row at the app's place, and the same tool card, row and
/// refusal as a typed turn leaves. A call the place does not give is refused.
#[tokio::test]
async fn at_an_app_the_talk_has_its_tools_its_text_and_its_place() {
    let w = World::start(Setup::default().script(Agent::Ling, vec![text("Yes.")])).await;
    install_bench(&w).await;
    let sid = w
        .api
        .create_session(json!({"title": "Bench", "skill": "bench"}))
        .await;
    let long = "x".repeat(12_001);
    let (status, refused) = try_open(&w, &sid, Some("bench"), json!({"place_text": long})).await;
    assert_eq!((status, &refused["error"]), (400, &json!("place_too_long")));

    let page = Page::open(
        &w,
        &sid,
        Some("bench"),
        json!({"place_text": "LESSON FOUR: asking for a saw."}),
    )
    .await;
    let said = page.opened["instruction"].as_str().unwrap();
    let at = |what: &str| said.find(what).unwrap_or_else(|| panic!("{what}\n{said}"));
    assert!(
        at("## Who you are") < at("bench. A test workbench.")
            && at("bench. A test workbench.") < at("LESSON FOUR")
    );
    assert!(
        !said.contains("You run bench."),
        "the typed turn's manual beside the page's text\n{said}"
    );
    let tools = page.opened["tools"].to_string();
    assert!(
        tools.contains("\"Look\"")
            && tools.contains("\"text_side\"")
            && !tools.contains("\"use_tool\""),
        "{tools}"
    );
    assert!(
        said.contains("Here your instant tools are: Look, Saw, Stall, Burn."),
        "{said}"
    );

    page.say(&[("a1", "person", "Look at the oak.")]).await;
    let looked = page.call("c1", "Look", json!({"what": "oak"})).await;
    assert!(
        looked["state"] == "done" && looked["result"].as_str().unwrap().contains("looked at oak"),
        "{looked}"
    );
    // Arguments as the JSON text a service sends.
    let looked = page.call("c2", "Look", json!("{\"what\": \"ash\"}")).await;
    assert!(
        looked["result"].as_str().unwrap().contains("looked at ash"),
        "{looked}"
    );
    let refused = page.call("c3", "EnterPlanMode", json!({})).await;
    assert_eq!(refused["state"], "refused", "{refused}");
    // A name out of her hand, a tool's or none, is refused at once: nobody
    // is asked to allow it, and she is sent to her text side.
    for (id, name) in [("c4", "NoSuchTool"), ("c6", "Bash")] {
        let refused = page.call(id, name, json!({})).await;
        assert!(
            refused["state"] == "refused"
                && refused["result"]
                    .as_str()
                    .unwrap()
                    .contains("ask your text side"),
            "{refused}"
        );
    }
    assert_eq!(
        page.say(&[("a2", "ling", "It is a fine oak.")]).await,
        json!({"kept": ["a2"]})
    );
    assert_eq!(
        page.call("c5", "Look", json!({"what": "elm"})).await["state"],
        "done",
        "the talk goes on"
    );
    // Lock (2026-12-21): an instant tool runs at once, with no text side:
    // no look, and no model asked at all.
    assert!(w.model.looks().is_empty(), "an instant tool started a look");
    assert!(w.model.calls().is_empty(), "a model was asked for an instant tool");

    let cards: Vec<Value> = w
        .events()
        .into_iter()
        .filter(|e| e["kind"] == "content_block" && e["data"]["tool"] == "Look")
        .collect();
    assert!(!cards.is_empty(), "no tool card on the page");
    page.end().await;
    let raw = w.raw_rows(&sid);
    let places: Vec<&str> = raw
        .iter()
        .filter(|r| r["client_id"].is_string())
        .map(|r| r["place"].as_str().unwrap_or("-"))
        .collect();
    assert!(places.iter().all(|p| *p == places[0]), "{places:?}");
    typed_after_the_talk(&w, &sid, "Is it?").await;
    let calls = w.model.calls_of(Agent::Ling);
    assert!(
        !told(&calls[0]).1.contains("LESSON FOUR"),
        "the page's text was the talk's alone"
    );
    w.assert_all_scripted();
}

/// A player she does not stand in, whose instant tools write down what they
/// did in its own folder: one offered anywhere and one that is Ling's; one
/// always asked about; and four that never reach her at home: kept in the
/// app, withheld from Ling, the page's alone, and one not named instant.
async fn install_player(w: &World, name: &str) {
    let did = |what: &str| format!("echo {what} {{{{what}}}} >> did.txt; echo {name} {what} {{{{what}}}}");
    let tools = [
        action("Play", "edit", true, &did("played")),
        unmarked("Skip", "edit", &did("skipped")),
        action("Wipe", "destructive", true, &did("wiped")),
        action("Tune", "edit", false, &did("tuned")),
        action("Hush", "edit", true, &did("hushed")),
        unmarked("Door", "edit", &did("opened")).replace("    args:\n", "    page_only: true\n    args:\n"),
        action("Browse", "read", true, &did("browsed")),
    ];
    let front = "place:\n  ling:\n    withhold: [Hush]\nlive:\n  instant: [Play, Skip, Wipe, Tune, Hush, Door]\n";
    install_app_with(w, name, "Plays music on this Mac.", front, &tools.concat()).await;
}

fn did(w: &World, app: &str) -> String {
    std::fs::read_to_string(w.home.linggen_home().join(format!("skills/{app}/did.txt"))).unwrap_or_default()
}

fn tools_given(page: &Page<'_>) -> Vec<String> {
    let tools = page.opened["tools"].as_array().unwrap();
    let mut names: Vec<String> = tools.iter().map(|t| t["name"].as_str().unwrap().to_string()).collect();
    names.retain(|n| n != "text_side" && n != "memory_search");
    names.sort();
    names
}

/// At home the voice has the instant tools of the apps she may reach, and
/// runs them herself in the app's own folder: no text side, no model. A
/// change that needs a yes waits for it. What an app does not offer her there
/// is neither given nor run, by its own name or through `AppTool`.
#[tokio::test]
async fn at_home_a_voice_runs_another_apps_instant_tools() {
    let w = World::start(Setup::default()).await;
    install_player(&w, "player").await;
    let sid = w.api.create_session(json!({"title": "Chat"})).await;
    let page = Page::open(&w, &sid, None, json!({})).await;
    assert_eq!(tools_given(&page), ["Play", "Skip", "Wipe"]);
    let said = page.opened["instruction"].as_str().unwrap();
    assert!(said.contains("Here your instant tools are: Play, Skip, Wipe."), "{said}");

    page.say(&[("a1", "person", "Play the fig song.")]).await;
    let played = page.call("c1", "Play", json!({"what": "figs"})).await;
    assert!(
        played["state"] == "done" && played["result"].as_str().unwrap().contains("player played figs"),
        "{played}"
    );
    let skipped = page.call("c2", "Skip", json!("{\"what\": \"one\"}")).await;
    assert_eq!(skipped["state"], "done", "{skipped}");
    assert_eq!(did(&w, "player"), "played figs\nskipped one\n");

    let through = |tool: &str| json!({"app": "player", "tool": tool, "args": {"what": "x"}});
    let out = [
        ("Tune", json!({"what": "x"})),
        ("Hush", json!({"what": "x"})),
        ("Door", json!({"what": "x"})),
        ("Browse", json!({"what": "x"})),
        ("AppTool", through("Tune")),
        ("AppTool", through("Hush")),
        ("AppTool", through("Door")),
        ("AppTool", through("Browse")),
        ("AppTool", json!({"app": "player"})),
    ];
    for (n, (name, args)) in out.into_iter().enumerate() {
        let refused = page.call(&format!("no{n}"), name, args).await;
        assert!(
            refused["state"] == "refused" && refused["result"].as_str().unwrap().contains("ask your text side"),
            "{name}: {refused}"
        );
    }

    let asked = page.call("c3", "Wipe", json!({"what": "all"})).await;
    assert_eq!(asked["state"], "waiting_for_yes", "{asked}");
    let card = card_in(&w, &sid).await;
    assert_eq!(did(&w, "player"), "played figs\nskipped one\n", "it ran before the yes");
    w.api.answer(&card, "allow").await;
    until("the yes let it run", async || did(&w, "player").contains("wiped all")).await;

    assert!(w.model.looks().is_empty(), "an instant tool started a look");
    assert!(w.model.calls().is_empty(), "a model was asked for an instant tool");
    page.end().await;
}

/// Two apps with one name for a tool: each is given under its app's name and
/// runs its own; the place's own tool keeps the plain name.
#[tokio::test]
async fn two_apps_with_one_instant_name_are_two_tools() {
    let w = World::start(Setup::default()).await;
    install_bench(&w).await;
    for app in ["player", "radio-two"] {
        let tools = action("Look", "edit", true, "echo {{what}} >> did.txt; echo looked");
        install_app_with(&w, app, "Another app.", "live:\n  instant: [Look]\n", &tools).await;
    }
    let home = w.api.create_session(json!({"title": "Chat"})).await;
    let page = Page::open(&w, &home, None, json!({})).await;
    assert_eq!(tools_given(&page), ["player__Look", "radio-two__Look"]);
    assert_eq!(page.call("c1", "Look", json!({"what": "x"})).await["state"], "refused", "whose Look?");
    assert_eq!(page.call("c2", "radio-two__Look", json!({"what": "oak"})).await["state"], "done");
    assert_eq!((did(&w, "player"), did(&w, "radio-two")), (String::new(), "oak\n".into()));
    page.end().await;

    let at = w.api.create_session(json!({"title": "Bench", "skill": "bench"})).await;
    let page = Page::open(&w, &at, Some("bench"), json!({})).await;
    assert_eq!(tools_given(&page), ["Burn", "Look", "Saw", "Stall", "player__Look", "radio-two__Look"]);
    let looked = page.call("c3", "Look", json!({"what": "ash"})).await;
    assert!(looked["result"].as_str().unwrap().contains("looked at ash"), "{looked}");
    assert_eq!(page.call("c4", "player__Look", json!({"what": "elm"})).await["state"], "done");
    assert_eq!((did(&w, "player"), did(&w, "radio-two")), ("elm\n".into(), "oak\n".into()));
    page.end().await;
}

/// The instruction has one builder: OPEN gives what the export shows for that
/// session and place, at home and at an app, with the page's part added.
#[tokio::test]
async fn open_gives_what_the_export_shows() {
    let w = World::start(Setup::default().setting_off()).await;
    install_bench(&w).await;
    // Less the hour and the world's readings, which move between two asks.
    let standing = |said: &Value| {
        said.as_str()
            .unwrap()
            .split("This talk was opened on")
            .next()
            .unwrap()
            .trim()
            .to_string()
    };
    for app in [None, Some("bench")] {
        let sid = w
            .api
            .create_session(json!({"title": "Chat", "skill": app}))
            .await;
        let export = crate::voice_prompt::voice_at(&w, &sid, app).await;
        let page = Page::open(&w, &sid, app, json!({"hangs_up": true})).await;
        assert_eq!(page.opened["tools"], export["tools"], "{app:?}");
        assert_eq!(
            standing(&page.opened["instruction"]),
            standing(&export["system_prompt"]),
            "{app:?}"
        );
        page.end().await;
        let page = Page::open(&w, &sid, app, json!({"place_text": "LESSON FOUR"})).await;
        let said = page.opened["instruction"].as_str().unwrap();
        // All of it but the app's manual, which the page's text stands in for.
        let own = standing(&export["system_prompt"]);
        let manual = own
            .split_once("--- ACTIVE SKILL ---")
            .and_then(|(_, rest)| rest.split_once("-------------------"));
        let own = manual.map_or(own.clone(), |(manual, _)| {
            own.replace(manual, "")
                .replace("--- ACTIVE SKILL ---", "")
                .replace("-------------------", "")
        });
        assert!(
            own.lines().all(|l| said.contains(l)) && said.contains("LESSON FOUR"),
            "{app:?}\n{said}"
        );
        page.end().await;
    }
}

/// An app's moment for Yinyue waits for the talk's end, and is hers then.
#[tokio::test]
async fn yinyues_turn_waits_for_the_talk() {
    let setup = Setup::default().script(Agent::Yinyue, vec![text("Clouds over the harbor.")]);
    let (w, _) = crate::day_session::day_world_at(12, setup).await;
    let day = w.api.get("/api/sessions/day").await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let page = Page::open(&w, &day, None, json!({})).await;
    let moment = json!({"app": "dice", "text": "The player looks at the sky.", "asked": true});
    let (told, ()) = tokio::join!(w.api.post("/api/yinyue/event", moment), async {
        tokio::time::sleep(Duration::from_secs(3)).await;
        assert!(
            w.model.calls_of(Agent::Yinyue).is_empty(),
            "she spoke into the talk"
        );
        assert_eq!(
            page.call("c1", "text_side", json!({"op": "read"})).await["state"],
            "done",
            "the talk went on"
        );
        page.end().await;
    });
    assert_eq!(told, json!("ok"));
    until("her line", async || {
        w.raw_rows(&day)
            .iter()
            .any(|r| r["content"] == "Clouds over the harbor.")
    })
    .await;
    w.assert_all_scripted();
}

/// A plan approved after a talk runs as a typed turn's plan: the engine is no
/// voice's any more.
#[tokio::test]
async fn a_plan_approved_after_a_talk_runs_typed() {
    let script = vec![
        tool("EnterPlanMode", json!({"reason": "plan it"})),
        tool(
            "ExitPlanMode",
            json!({"plan_text": "## Plan\n\n1. THE-STEP"}),
        ),
        text("PLAN-RUN done."),
    ];
    let w = World::start(Setup::default().script(Agent::Ling, script)).await;
    let sid = w
        .api
        .create_session(json!({"title": "Chat", "project_root": w.work()}))
        .await;
    let has = |marker: &str| {
        w.raw_rows(&sid)
            .iter()
            .any(|r| r["content"].as_str().is_some_and(|c| c.contains(marker)))
    };
    w.api.chat(&sid, &w.work(), "Plan it first.").await;
    until("the plan", async || has("THE-STEP")).await;
    Page::open(&w, &sid, None, json!({})).await.end().await;
    let action = json!({"project_root": w.work(), "agent_id": "ling", "session_id": sid});
    w.api.post("/api/plan/approve", action).await;
    until("the plan's run", async || has("PLAN-RUN")).await;
    let calls = w.model.calls_of(Agent::Ling);
    let (names, system) = told(calls.last().unwrap());
    assert!(
        ["Bash", "Edit", "Write", "UpdatePlan"]
            .iter()
            .all(|t| names.iter().any(|n| n == t)),
        "{names:?}"
    );
    assert!(!system.contains("## How you speak here"), "{system}");
    w.assert_all_scripted();
}

/// What one call of `Look` left in `sid`: its rows, and what the page was
/// told of it (from `events`), with ids, times and counts of the run taken out.
fn left_by_a_look(w: &World, events: &[Value], sid: &str) -> (Vec<Value>, Vec<Value>) {
    fn plain(v: &Value) -> Value {
        match v {
            Value::Object(o) => {
                let id = |k: &str| {
                    k == "id"
                        || k.ends_with("_id")
                        || k.ends_with("_ms")
                        || ["ts", "timestamp", "seq", "rev", "at"].contains(&k)
                };
                o.iter()
                    .filter(|(k, _)| !id(k))
                    .map(|(k, v)| (k.clone(), plain(v)))
                    .collect::<serde_json::Map<_, _>>()
                    .into()
            }
            Value::Array(a) => a.iter().map(plain).collect(),
            other => other.clone(),
        }
    }
    let of_it = |v: &&Value| v.to_string().contains("Look") || v.to_string().contains("looked at");
    let rows = w.raw_rows(sid).iter().filter(of_it).map(plain).collect();
    let events = events
        .iter()
        .filter(|e| e["session_id"] == sid && e["kind"] != "token")
        .filter(of_it);
    (rows, events.map(plain).collect())
}

/// A call leaves the same rows and the same cards on the page, typed or
/// spoken; its rows say only which side of Ling wrote them.
#[tokio::test]
async fn a_call_leaves_what_a_typed_one_leaves() {
    let script = vec![tool("Look", json!({"what": "oak"})), text("A fine one.")];
    let w = World::start(Setup::default().setting_off().script(Agent::Ling, script)).await;
    install_bench(&w).await;
    let typed = w
        .api
        .create_session(json!({"title": "Typed", "skill": "bench"}))
        .await;
    crate::day_session::turn_at(&w, &typed, Some("bench"), "What is there?", Agent::Ling).await;
    let spoken = w
        .api
        .create_session(json!({"title": "Spoken", "skill": "bench"}))
        .await;
    let page = Page::open(&w, &spoken, Some("bench"), json!({})).await;
    assert_eq!(
        page.call("c1", "Look", json!({"what": "oak"})).await["state"],
        "done"
    );
    page.end().await;
    // The event log is written by a task of its own and can trail the run's
    // end (`events_when`): read it once both sessions' Look card is done and
    // their runs are idle — under a loaded suite a single read found the
    // spoken session's card not yet on disk (release gates 12-06, 12-07).
    fn settled(all: &[Value], sid: &str) -> bool {
        let of = |kind: &'static str| {
            all.iter()
                .filter(move |e| e["session_id"] == sid && e["kind"] == kind)
        };
        of("content_block").any(|e| {
            e["phase"] == "update"
                && e["data"]["status"] == "done"
                && e.to_string().contains("Look")
        }) && of("activity")
            .last()
            .is_some_and(|e| e["data"]["status"] == "idle")
    }
    let all = w
        .events_when(|all| settled(all, &typed) && settled(all, &spoken))
        .await;
    let (rows, events) = left_by_a_look(&w, &all, &typed);
    assert!(
        rows.len() >= 2 && events.iter().any(|e| e["kind"] == "content_block"),
        "{rows:#?}\n{events:#?}"
    );
    let (mut spoken_rows, spoken_events) = left_by_a_look(&w, &all, &spoken);
    for row in &mut spoken_rows {
        assert_eq!(
            row.as_object_mut().unwrap().remove("side"),
            Some(json!("voice")),
            "{row}"
        );
    }
    assert_eq!(spoken_rows, rows);
    assert_eq!(spoken_events, events);
    // What the chat shows of the run itself: at work, and done at the end.
    for sid in [&typed, &spoken] {
        let run: Vec<&Value> = all
            .iter()
            .filter(|e| e["session_id"] == sid.as_str() && e["kind"] == "activity")
            .collect();
        assert!(
            run.iter().any(|e| e["data"]["status"] == "working"),
            "{run:#?}"
        );
        assert_eq!(run.last().unwrap()["data"]["status"], "idle");
    }
    w.assert_all_scripted();
}

/// In the day, a line said at an app's page is that place's, as a typed one.
#[tokio::test]
async fn in_the_day_what_is_said_stands_in_the_talks_place() {
    let (w, _) = crate::day_session::day_world_at(
        12,
        Setup::default().script(Agent::Ling, vec![text("Morning.")]),
    )
    .await;
    install_bench(&w).await;
    let day = w.api.get("/api/sessions/day").await["id"]
        .as_str()
        .unwrap()
        .to_string();
    crate::day_session::turn_at(&w, &day, None, "Good morning.", Agent::Ling).await;
    let page = Page::open(&w, &day, Some("bench"), json!({})).await;
    page.say(&[("d1", "person", "And here?"), ("d2", "ling", "Here too.")])
        .await;
    page.end().await;
    let place = |id: &str| {
        w.raw_rows(&day)
            .iter()
            .find(|r| r["client_id"] == id)
            .unwrap()["place"]
            .clone()
    };
    assert_eq!((place("d1"), place("d2")), (json!("bench"), json!("bench")));
    assert_eq!(
        crate::day_session::user_places(&w, &day).last().unwrap(),
        "bench"
    );
}

/// A page's own tools run in the day's session, but not in another chat.
#[tokio::test]
async fn a_page_calls_its_tools_in_the_day_as_in_a_chat_of_its_own() {
    let (w, _) = crate::day_session::day_world_at(12, Setup::default()).await;
    install_bench(&w).await;
    let where_it_runs = action(
        "Where",
        "read",
        false,
        "printf %s \\\"$LINGGEN_SESSION_ID\\\"",
    );
    install_app_with(
        &w,
        "school",
        "A lesson.",
        "memory-scan: false\n",
        &where_it_runs,
    )
    .await;
    let day = w.api.get("/api/sessions/day").await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let door = |app: &str, sid: &str| format!("/api/skills/{app}/tools/Where?session={sid}");
    let (status, got) = w
        .api
        .post_with_status(&door("school", &day), json!({}))
        .await;
    assert_eq!((status, &got["stdout"]), (200, &json!(day)), "{got}");
    let other = w
        .api
        .create_session(json!({"title": "Chat", "project_root": w.work()}))
        .await;
    assert_ne!(other, day);
    assert_eq!(
        w.api.post_status(&door("school", &other), json!({})).await,
        400
    );
}

/// An app's session bound to a save is talked in too, with the app's set
/// alone, as a typed turn has it there; one with tools withheld is a job.
#[tokio::test]
async fn a_session_bound_to_a_save_takes_a_talk_with_the_apps_set() {
    let w = World::start(Setup::default()).await;
    let front = "session-params:\n  save: { pattern: \"^[a-z]+$\", description: A save. }\nallowed-tools: [Look]\nlive:\n  instant: [Look]\n";
    let look = action("Look", "read", false, "echo looked in {{session.save}}");
    install_app_with(&w, "bench", "A test workbench.", front, &look).await;
    let sid = w
        .api
        .create_session(json!({"title": "Try", "skill": "bench", "params": {"save": "scratch"}}))
        .await;
    let page = Page::open(
        &w,
        &sid,
        Some("bench"),
        json!({"place_text": "LESSON FOUR"}),
    )
    .await;
    let looked = page.call("c1", "Look", json!({"what": "x"})).await;
    assert!(
        looked["result"]
            .as_str()
            .unwrap()
            .contains("looked in scratch"),
        "{looked}"
    );
    let read = page.call("c2", "Read", json!({"path": "/etc/hosts"})).await;
    assert_ne!(read["state"], "done", "{read}");
    page.end().await;
    let job = w
        .api
        .create_session(json!({"title": "Job", "skill": "bench", "withheld_tools": ["Look"]}))
        .await;
    let (status, refused) = try_open(&w, &job, Some("bench"), json!({})).await;
    assert_eq!((status, &refused["error"]), (409, &json!("not_here")));
}

/// A call that made this Mac play sound says so, by the action's own word and
/// only once it has: the voice must not hear it.
#[tokio::test]
async fn a_call_that_plays_sound_here_says_so() {
    let w = World::start(Setup::default()).await;
    let sounds = |name: &str, cmd: &str| {
        action(name, "read", true, cmd).replace("    args:\n", "    sound: playing\n    args:\n")
    };
    let tools = [
        sounds("Play", r#"echo '{\"ok\":true,\"playing\":true}'"#),
        sounds("Late", r#"sleep 3; echo '{\"ok\":true,\"playing\":true}'"#),
        sounds("Mute", r#"echo '{\"ok\":false,\"playing\":false}'"#),
        action("Word", "read", true, r#"echo '{\"playing\":true}'"#),
    ];
    install_app_with(
        &w,
        "tunes",
        "Music.",
        "live:\n  instant: [Play, Late, Mute, Word]\n",
        &tools.concat(),
    )
    .await;
    let sid = w
        .api
        .create_session(json!({"title": "Tunes", "skill": "tunes"}))
        .await;
    let page = Page::open(&w, &sid, Some("tunes"), json!({})).await;
    let song = || json!({"what": "a song"});
    for (id, tool, sound) in [
        ("c1", "Play", json!(true)),
        ("c2", "Mute", Value::Null),
        ("c3", "Word", Value::Null),
    ] {
        let got = page.call(id, tool, song()).await;
        assert_eq!(
            (&got["state"], &got["sound"]),
            (&json!("done"), &sound),
            "{tool}: {got}"
        );
    }
    assert_eq!(
        page.call("c4", "Late", song()).await,
        json!({"state": "working"})
    );
    let late = page.next(0).await;
    assert_eq!(
        (&late["events"][0]["call_id"], &late["events"][0]["sound"]),
        (&json!("c4"), &json!(true)),
        "{late}"
    );
    page.end().await;
}

/// A slow call is `working`, and its end comes by `next`; the same id runs
/// once; a row is written while it runs; a second call waits its turn; and
/// what was said meanwhile does not part the call from its result.
#[tokio::test]
async fn a_slow_call_comes_late_runs_once_and_holds_up_no_row() {
    let w = World::start(Setup::default().script(Agent::Ling, vec![text("Sawn.")])).await;
    install_bench(&w).await;
    let sid = w
        .api
        .create_session(json!({"title": "Bench", "skill": "bench"}))
        .await;
    let page = Page::open(&w, &sid, Some("bench"), json!({})).await;
    let begun = Instant::now();
    assert_eq!(
        page.call("c1", "Saw", json!({"what": "oak"})).await,
        json!({"state": "working"})
    );
    assert!(
        begun.elapsed() < Duration::from_millis(2500),
        "{:?}",
        begun.elapsed()
    );
    let written = Instant::now();
    page.say(&[("r1", "person", "Still at it?"), ("r2", "ling", "Nearly.")])
        .await;
    assert!(
        written.elapsed() < Duration::from_millis(1000),
        "a row waited behind the call"
    );
    let (again, behind) = tokio::join!(
        page.call("c1", "Saw", json!({"what": "oak"})),
        page.call("c2", "Look", json!({"what": "pine"})),
    );
    assert!(
        again["state"] == "working" || again["state"] == "done",
        "{again}"
    );
    let first = page.next(0).await;
    assert_eq!(
        (&first["events"][0]["call_id"], &first["events"][0]["state"]),
        (&json!("c1"), &json!("done")),
        "{first}"
    );
    assert!(
        first["events"][0]["result"]
            .as_str()
            .unwrap()
            .contains("sawed oak"),
        "{first}"
    );
    if behind["state"] == "working" {
        let n = first["events"].as_array().unwrap().len();
        let rest = if n > 1 {
            first["events"][1].clone()
        } else {
            page.next(1).await["events"][0].clone()
        };
        assert_eq!(
            (&rest["call_id"], &rest["state"]),
            (&json!("c2"), &json!("done")),
            "{rest}"
        );
    }
    assert_eq!(
        page.call("c1", "Saw", json!({"what": "oak"})).await["state"],
        "done"
    );
    assert_eq!(
        bench_file(&w, "sawing.txt").lines().count(),
        1,
        "the same call ran again"
    );
    page.end().await;

    typed_after_the_talk(&w, &sid, "Done?").await;
    let thread = w.model.calls_of(Agent::Ling)[0].thread();
    let text: Vec<&str> = thread.iter().map(|(_, t)| t.as_str()).collect();
    let at = |what: &str| {
        text.iter()
            .position(|l| l.contains(what))
            .unwrap_or_else(|| panic!("{what}: {text:#?}"))
    };
    assert!(
        at("sawed oak") < at("Still at it?") && at("Still at it?") < at("Nearly."),
        "{text:#?}"
    );
    assert!(
        !text.iter().any(|t| t.contains("(result not kept)")),
        "{text:#?}"
    );
    w.assert_all_scripted();
}

/// What she keeps of the person at a lesson is hers, spoken or typed: at an
/// app that names its tools and keeps its talk from the nightly scan
/// (`memory-scan: false`), her memory write runs without a card — a spoken
/// "remember" by her text side's look, which her ask warrants there, and
/// the after-class turn — and a row about the person stands about the
/// person (doc/session.md § Beside the turn; permission-spec.md: the memory
/// server asks for no card).
#[tokio::test]
async fn at_a_lesson_her_memory_write_asks_no_one() {
    if !crate::support::memory::embedder_available() {
        return crate::support::skipped(
            "at_a_lesson_her_memory_write_asks_no_one",
            "no embedding model on this machine",
        );
    }
    let typed = json!({"content": "Alex works night shifts as a nurse.", "global": true});
    let script = vec![tool("mcp__memory__memory_add", typed), text("Kept.")];
    let spoken = json!({"content": "Alex learns English to move to Toronto.", "global": true, "user_directed": true});
    let looks = vec![tool("mcp__memory__memory_add", spoken), text("SILENT")];
    let setup = Setup {
        embedder: true,
        ..Setup::default()
    }
    .script(Agent::Ling, script)
    .looks(looks);
    let w = World::start(setup).await;
    let look = action("Look", "read", false, "echo looked {{what}}");
    install_app_with(
        &w,
        "school",
        "A lesson.",
        "allowed-tools: [Look]\nmemory-scan: false\n",
        &look,
    )
    .await;
    let sid = w
        .api
        .create_session(json!({"title": "Lesson", "skill": "school"}))
        .await;

    let page = Page::open(&w, &sid, Some("school"), json!({})).await;
    let mark = w.mark();
    let asked = json!({"op": "remember", "what": "I learn English to move to Toronto."});
    assert_eq!(page.call("c1", "text_side", asked).await["state"], "done");
    w.finish_run(&sid, Agent::Ling, mark).await;
    page.end().await;
    crate::day_session::turn_at(&w, &sid, Some("school"), "[after-class]", Agent::Ling).await;

    let asked: Vec<Value> = w
        .events()
        .into_iter()
        .filter(|e| e["kind"] == "ask_user")
        .collect();
    assert!(asked.is_empty(), "a memory write asked: {asked:?}");
    let rows = w.memory.call("list", json!({"limit": 20})).await;
    for said in ["Toronto", "night shifts"] {
        let row = rows
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["content"].as_str().unwrap_or("").contains(said));
        let row = row.unwrap_or_else(|| panic!("{said} was not kept: {rows}"));
        assert!(
            row.get("scope").is_none_or(Value::is_null),
            "about the person, not the lesson's folder: {row}"
        );
    }
    w.assert_all_scripted();
}

/// The memory writes `sid`'s text side made, in order: the tool, whether
/// it failed, and what it was answered.
fn memory_writes(w: &World, sid: &str) -> Vec<(String, bool, String)> {
    w.raw_rows(sid)
        .iter()
        .filter_map(|r| {
            let text = r["content"].as_str()?.strip_prefix("Tool mcp__memory__")?;
            let (tool, said) = text.split_once(": ")?;
            Some((tool.to_string(), r["failed"] == true, said.to_string()))
        })
        .filter(|(tool, _, _)| tool != "memory_search")
        .collect()
}

/// Whether a row of memory says `said`.
async fn memory_says(w: &World, said: &str) -> bool {
    let rows = w.memory.call("list", json!({"limit": 50})).await;
    rows.as_array()
        .into_iter()
        .flatten()
        .any(|r| r["content"].as_str().unwrap_or("").contains(said))
}

/// Refused at a practice place, saying why.
fn refused_as_practice(write: &(String, bool, String)) -> bool {
    write.1 && write.2.contains("practice place")
}

/// Refused while the talk is open, saying why.
fn refused_while_open(write: &(String, bool, String)) -> bool {
    write.1 && write.2.contains("while the talk is open")
}

/// While the talk is open a look keeps no memory, at any place: the look
/// her plain ask starts has its writes (an add, an update) refused, saying
/// why, and the model's own `user_directed` does not pass (Hanli
/// 2026-12-21; decided in `tools::memory_mcp`). After the hang-up the last
/// look keeps what was said, except at a practice place (`memory-scan:
/// false`, skill-spec.md § Memory scan), where a line said in practice is
/// no fact.
#[tokio::test]
async fn while_the_talk_is_open_a_look_keeps_no_memory_and_at_a_lesson_none_after() {
    let drill = json!({"content": "Alex has a daughter.", "global": true, "user_directed": true});
    let rewrite = json!({"id": "m-none", "content": "Alex has a daughter.", "user_directed": true});
    let looks = vec![
        // The school: her ask's look, then the last look.
        tool("mcp__memory__memory_add", drill.clone()),
        tool("mcp__memory__memory_update", rewrite),
        text("SILENT"),
        tool("mcp__memory__memory_add", drill.clone()),
        text("SILENT"),
        // The studio: the same.
        tool("mcp__memory__memory_add", drill.clone()),
        text("SILENT"),
        tool("mcp__memory__memory_add", drill),
        text("SILENT"),
    ];
    let embedder = crate::support::memory::embedder_available();
    let setup = Setup {
        embedder,
        ..Setup::default()
    }
    .looks(looks);
    let w = World::start(setup).await;
    let look = action("Look", "read", false, "echo looked {{what}}");
    let front = "allowed-tools: [Look]\n";
    install_app_with(&w, "school", "A lesson.", &format!("{front}memory-scan: false\n"), &look).await;
    install_app_with(&w, "studio", "A studio.", front, &look).await;

    // Both pages stand in the day's session: each talk's writes are those
    // after the last.
    let mut writes = Vec::new();
    let mut before = 0;
    for (n, (app, asked, last)) in [("school", 3, 5), ("studio", 7, 9)].into_iter().enumerate() {
        let sid = w
            .api
            .create_session(json!({"title": app, "skill": app}))
            .await;
        let page = Page::open(&w, &sid, Some(app), json!({})).await;
        let mark = w.mark();
        let ask = json!({"op": "ask", "what": "the French for yesterday"});
        page.call(&format!("t{n}"), "text_side", ask).await;
        until("her ask's look", async || w.model.looks().len() == asked).await;
        w.finish_run(&sid, Agent::Ling, mark).await;
        let line = format!("p{n}");
        page.say(&[(line.as_str(), "person", "I have seen my daughter yesterday.")])
            .await;
        page.end().await;
        until("the last look", async || w.model.looks().len() == last).await;
        until("its write", async || memory_writes(&w, &sid).len() > before + if n == 0 { 2 } else { 1 }).await;
        let all = memory_writes(&w, &sid);
        writes.push(all[before..].to_vec());
        before = all.len();
    }

    let at_school = &writes[0];
    assert!(
        at_school.len() == 3 && refused_while_open(&at_school[0]) && refused_while_open(&at_school[1]),
        "{at_school:?}"
    );
    assert_eq!((&at_school[0].0, &at_school[1].0), (&"memory_add".to_string(), &"memory_update".to_string()));
    assert!(refused_as_practice(&at_school[2]), "{at_school:?}");
    let at_studio = &writes[1];
    assert!(
        at_studio.len() == 2 && refused_while_open(&at_studio[0]),
        "{at_studio:?}"
    );
    assert!(!refused_while_open(&at_studio[1]) && !refused_as_practice(&at_studio[1]), "{at_studio:?}");
    if embedder {
        assert!(!at_studio[1].1, "the last look keeps where nothing is declared: {at_studio:?}");
        assert!(memory_says(&w, "daughter").await, "the studio's last write was kept");
    }
    w.assert_all_scripted();
}

/// An ask in a new talk is never handed to the last look of the talk before,
/// still at its end in the same session: it gets a look of its own, on its
/// own talk's note, and its writes are judged by its own place. Handed over,
/// what they asked to be kept in the studio was refused as a line said in
/// practice at the school (seen on GitHub's slower machine, 2026-12-31).
#[tokio::test]
async fn an_ask_in_a_new_talk_is_not_the_last_talks_looks() {
    let row = json!({"content": "Alex has a daughter.", "global": true});
    let looks = vec![
        // The school's last look, long at its end.
        tool("Bash", json!({"cmd": "sleep 5"})),
        text("SILENT"),
        // The studio's own look.
        tool("mcp__memory__memory_add", row),
        text("SILENT"),
    ];
    let w = World::start(Setup::default().looks(looks)).await;
    let look = action("Look", "read", false, "echo looked {{what}}");
    let front = "allowed-tools: [Look]\n";
    install_app_with(&w, "school", "A lesson.", &format!("{front}memory-scan: false\n"), &look).await;
    install_app_with(&w, "studio", "A studio.", front, &look).await;

    let sid = w.api.create_session(json!({"title": "school", "skill": "school"})).await;
    let school = Page::open(&w, &sid, Some("school"), json!({})).await;
    school.say(&[("p0", "person", "I have seen my daughter yesterday.")]).await;
    assert_eq!(school.post("end", json!({})).await["state"], "ended");
    until("the school's last look at work", async || w.model.looks().len() == 1).await;

    let next = w.api.create_session(json!({"title": "studio", "skill": "studio"})).await;
    assert_eq!(next, sid, "both pages stand in the day's session");
    let studio = Page::open(&w, &next, Some("studio"), json!({})).await;
    let keep = json!({"op": "remember", "what": "Alex has a daughter"});
    studio.call("t1", "text_side", keep).await;
    assert_eq!(w.model.looks().len(), 1, "the school's look still ran as she asked");
    until("the studio's own look", async || w.model.looks().len() == 4).await;
    until("its write", async || !memory_writes(&w, &sid).is_empty()).await;
    let writes = memory_writes(&w, &sid);
    assert!(!refused_as_practice(&writes[0]) && !refused_while_open(&writes[0]), "{writes:?}");
    w.assert_all_scripted();
}

/// The last look is told the day, and a long number nobody said in the talk
/// is not kept: once it was told no day and dated their words months off, and
/// kept a phone number of its own making as theirs (2026-12-25;
/// `engine::look::unsaid_number`).
#[tokio::test]
async fn the_last_look_knows_the_day_and_keeps_no_number_nobody_said() {
    let number = |n: &str| json!({"content": format!("Alex has a new phone: {n}."), "global": true, "from": "user"});
    let looks = vec![
        tool("mcp__memory__memory_add", number("902-555-0199")),
        tool("mcp__memory__memory_add", number("902-555-0134")),
        text("SILENT"),
    ];
    let embedder = crate::support::memory::embedder_available();
    let w = World::start(Setup { embedder, ..Setup::default() }.looks(looks)).await;
    let sid = w.api.create_session(json!({"title": "Chat"})).await;
    let page = Page::open(&w, &sid, None, json!({})).await;
    page.say(&[("p1", "person", "My new phone is nine oh two, five five five, oh one three four.")])
        .await;
    page.end().await;
    until("the last look", async || w.model.looks().len() == 3).await;
    until("its writes", async || memory_writes(&w, &sid).len() == 2).await;

    // The test world runs in UTC, whatever this Mac's zone is.
    let today = chrono::Utc::now().format("%Y-%m-%d").to_string();
    let first = &w.model.looks()[0];
    let note = first.thread().into_iter().map(|(_, text)| text).find(|t| t.contains("The live talk has just ended"));
    let note = note.expect("the last look's note");
    assert!(note.contains(&today) && note.contains("count every date you write from this"), "{note}");
    assert!(note.contains("\n- My new phone is nine oh two, five five five, oh one three four.\n"), "their own lines: {note}");
    let writes = memory_writes(&w, &sid);
    assert!(writes[0].1 && writes[0].2.contains("nobody said in the talk"), "{writes:?}");
    assert!(!writes[1].2.contains("nobody said in the talk"), "{writes:?}");
    if embedder {
        assert!(!writes[1].1, "{writes:?}");
        assert!(memory_says(&w, "0134").await && !memory_says(&w, "0199").await);
    }
    w.assert_all_scripted();
}

/// Her `remember` ask warrants the writes of the look that serves it, at a
/// practice place, until that look is over: a first write the store
/// refuses does not use it up, and the write after it is kept. A look after
/// the hang-up, reading a line said in practice, keeps nothing: the ask's
/// look is over (`Talk::remembers`, read from the talk's own watch).
#[tokio::test]
async fn at_a_lesson_her_remember_ask_warrants_the_look_that_serves_it() {
    if !crate::support::memory::embedder_available() {
        return crate::support::skipped(
            "at_a_lesson_her_remember_ask_warrants_the_look_that_serves_it",
            "no embedding model on this machine",
        );
    }
    let blank = json!({"content": " ", "global": true});
    let asked = json!({"content": "Alex learns English to move to Toronto.", "global": true});
    let drill = json!({"content": "Alex has a girl.", "user_directed": true});
    let looks = vec![
        tool("mcp__memory__memory_add", blank),
        tool("mcp__memory__memory_add", asked),
        text("SILENT"),
        // Slow, so the talk is over when it is made.
        slow(tool("mcp__memory__memory_add", drill)),
        text("SILENT"),
    ];
    let setup = Setup {
        embedder: true,
        ..Setup::default()
    }
    .looks(looks);
    let w = World::start(setup).await;
    let look = action("Look", "read", false, "echo looked {{what}}");
    install_app_with(
        &w,
        "school",
        "A lesson.",
        "allowed-tools: [Look]\nmemory-scan: false\n",
        &look,
    )
    .await;
    let sid = w
        .api
        .create_session(json!({"title": "Lesson", "skill": "school"}))
        .await;
    let page = Page::open(&w, &sid, Some("school"), json!({})).await;
    let mark = w.mark();
    let remember = json!({"op": "remember", "what": "I learn English to move to Toronto."});
    assert_eq!(page.call("c1", "text_side", remember).await["state"], "done");
    w.finish_run(&sid, Agent::Ling, mark).await;
    page.say(&[("p1", "person", "I have seen my girl yesterday.")])
        .await;
    page.end().await;
    until("the last look's write", async || memory_writes(&w, &sid).len() == 3).await;

    let writes = memory_writes(&w, &sid);
    assert!(
        writes[0].1 && !refused_as_practice(&writes[0]) && !writes[1].1,
        "the store refused the blank one; the asked one was kept: {writes:?}"
    );
    assert!(refused_as_practice(&writes[2]), "{writes:?}");
    assert!(memory_says(&w, "Toronto").await);
    assert!(!memory_says(&w, "girl").await);
    w.assert_all_scripted();
}

/// A call that needs a yes waits for the card on the screen: allowed, it runs;
/// declined, it is refused and the talk goes on. Words said aloud answer
/// nothing.
#[tokio::test]
async fn a_call_waits_for_the_card_and_no_spoken_yes_answers_it() {
    let w = World::start(Setup::default()).await;
    install_bench(&w).await;
    let sid = w
        .api
        .create_session(json!({"title": "Bench", "skill": "bench"}))
        .await;
    let page = Page::open(&w, &sid, Some("bench"), json!({})).await;
    assert_eq!(
        page.call("c1", "Burn", json!({"what": "scraps"})).await,
        json!({"state": "waiting_for_yes"})
    );
    assert_eq!(
        page.next(0).await["events"],
        json!([{"n": 1, "kind": "card_open", "call_id": "c1"}])
    );
    page.say(&[
        ("y1", "person", "Yes, do it."),
        ("y2", "ling", "Please answer on the screen."),
    ])
    .await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    let card = card_in(&w, &sid).await;
    assert_eq!(bench_file(&w, "burned.txt"), "", "a spoken yes ran it");
    w.api.answer(&card, "allow").await;
    let done = page.next(1).await;
    assert_eq!(
        (&done["events"][0]["call_id"], &done["events"][0]["state"]),
        (&json!("c1"), &json!("done")),
        "{done}"
    );
    assert_eq!(bench_file(&w, "burned.txt").trim(), "burned scraps");

    // The yes was for that call alone: the next is asked, and declined.
    assert_eq!(
        page.call("c2", "Burn", json!({"what": "oak"})).await["state"],
        "waiting_for_yes"
    );
    w.api.answer(&card_in(&w, &sid).await, "deny").await;
    let refused = page.next(3).await;
    assert_eq!(
        (
            &refused["events"][0]["call_id"],
            &refused["events"][0]["state"]
        ),
        (&json!("c2"), &json!("refused")),
        "{refused}"
    );
    let looked = page.call("c3", "Look", json!({"what": "ash"})).await;
    assert_eq!(looked["state"], "done", "{looked}");
    assert_eq!(bench_file(&w, "burned.txt").lines().count(), 1);
    page.end().await;
}

/// The tool calls in what a model was sent that have no result there, and
/// the results that have no call: a provider refuses either.
fn unpaired(call: &Call) -> Vec<String> {
    let items = call.body["messages"]
        .as_array()
        .or(call.body["input"].as_array())
        .cloned()
        .unwrap_or_default();
    let mut asked: Vec<String> = Vec::new();
    let mut answered: Vec<String> = Vec::new();
    for item in &items {
        for c in item["tool_calls"].as_array().into_iter().flatten() {
            asked.push(c["id"].as_str().unwrap_or("?").to_string());
        }
        match item["type"].as_str() {
            Some("function_call") => {
                asked.push(item["call_id"].as_str().unwrap_or("?").to_string())
            }
            Some("function_call_output") => {
                answered.push(item["call_id"].as_str().unwrap_or("?").to_string())
            }
            _ => {}
        }
        if let Some(id) = item["tool_call_id"].as_str() {
            answered.push(id.to_string());
        }
    }
    let alone = |of: &[String], in_: &[String], what: &str| -> Vec<String> {
        of.iter()
            .filter(|id| !in_.contains(id))
            .map(|id| format!("{what} {id}"))
            .collect()
    };
    [
        alone(&asked, &answered, "call with no result"),
        alone(&answered, &asked, "result with no call"),
    ]
    .concat()
}

/// A typed message is answered by the text side beside the talk, which goes
/// on: the call it runs keeps running, the spoken rows before it are in the
/// typed turn's thread, and the typed answer is in the talk's next opening.
#[tokio::test]
async fn a_typed_message_is_answered_beside_the_talk() {
    let script = vec![text("Typed answer."), text("Still here.")];
    let w = World::start(Setup::default().script(Agent::Ling, script)).await;
    install_bench(&w).await;
    let sid = w
        .api
        .create_session(json!({"title": "Bench", "skill": "bench"}))
        .await;
    let page = Page::open(&w, &sid, Some("bench"), json!({})).await;
    page.say(&[("t1", "person", "SPOKEN-WORDS")]).await;
    page.stall().await;
    let mark = w.mark();
    let sent = w.api.chat(&sid, &w.work(), "TYPED-WORDS").await;
    assert_eq!(sent["agent_id"], "ling");
    w.finish_run(&sid, Agent::Ling, mark).await;
    until("her answer kept", async || {
        kept(&w, &sid)
            .last()
            .is_some_and(|l| l == "ling: Typed answer.")
    })
    .await;
    let rows = kept(&w, &sid);
    let at = |line: &str| {
        rows.iter()
            .position(|l| l == line)
            .unwrap_or_else(|| panic!("{line}: {rows:?}"))
    };
    assert!(
        at("user: SPOKEN-WORDS") < at("user: TYPED-WORDS"),
        "{rows:?}"
    );
    let first = &w.model.calls_of(Agent::Ling)[0];
    let thread = first.text();
    assert!(thread.find("SPOKEN-WORDS").unwrap() < thread.find("TYPED-WORDS").unwrap());
    // The voice's call still runs: the text side is sent it with a result
    // that says none was kept, never a call alone.
    assert!(thread.contains("Stall"), "{thread}");
    assert_eq!(unpaired(first), Vec::<String>::new(), "{thread}");
    // A spoken row names its side; a typed one names none.
    let raw = w.raw_rows(&sid);
    let row = |words: &str| {
        raw.iter()
            .find(|r| r["content"] == words)
            .unwrap_or_else(|| panic!("{words}"))
            .clone()
    };
    assert_eq!(row("SPOKEN-WORDS")["side"], "voice");
    assert!(row("TYPED-WORDS").get("side").is_none() && row("Typed answer.").get("side").is_none());

    // The talk went on all along, and takes calls still.
    assert_eq!(
        page.say(&[("t2", "person", "LAST-WORDS")]).await,
        json!({"kept": ["t2"]})
    );
    assert_ne!(
        page.call("c2", "Look", json!({"what": "oak"})).await["state"],
        "ended"
    );
    page.end().await;
    // Its calls ended with it: the next typed turn is sent each with its result.
    typed_after_the_talk(&w, &sid, "And now?").await;
    let second = &w.model.calls_of(Agent::Ling)[1];
    assert_eq!(unpaired(second), Vec::<String>::new(), "{}", second.text());
    let again = Page::open(&w, &sid, Some("bench"), json!({})).await;
    let said: Vec<&str> = again.opened["rows"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|r| r["text"].as_str())
        .collect();
    let at = |line: &str| {
        said.iter()
            .position(|l| *l == line)
            .unwrap_or_else(|| panic!("{line}: {said:?}"))
    };
    assert!(
        at("SPOKEN-WORDS") < at("TYPED-WORDS") && at("Typed answer.") < at("LAST-WORDS"),
        "{said:?}"
    );
    assert_eq!(said.last(), Some(&"Still here."));
    again.end().await;
    w.assert_all_scripted();
}

/// What is said while a typed turn runs lands on file after the turn's own
/// first rows, and the next typed turn is given it after everything it had
/// before: the text side's cached thread keeps its bytes and takes the
/// voice's rows in at the end.
#[tokio::test]
async fn a_spoken_line_said_during_a_typed_turn_comes_after_it_in_the_next() {
    let script = vec![
        text("First."),
        tool("Bash", json!({"cmd": "rm -rf there"})),
        text("Second."),
        text("Third."),
    ];
    let w = World::start(Setup::default().script(Agent::Ling, script)).await;
    let sid = w
        .api
        .create_session(json!({"title": "Chat", "project_root": w.work()}))
        .await;
    w.turn(&sid, &w.work(), "ONE", Agent::Ling).await;
    let page = Page::open(&w, &sid, None, json!({})).await;
    let mark = w.mark();
    w.api.chat(&sid, &w.work(), "TWO").await;
    let crate::support::engine::RunEnd::Asked(card) = w.wait_run(&sid, Agent::Ling, mark).await
    else {
        panic!("not asked")
    };
    page.say(&[("s1", "person", "SPOKEN-MEANWHILE")]).await;
    w.api.answer(&card, "deny").await;
    w.finish_run(&sid, Agent::Ling, mark).await;
    page.end().await;

    typed_after_the_talk(&w, &sid, "THREE").await;
    let calls = w.model.calls_of(Agent::Ling);
    assert_eq!(calls.len(), 4);
    let (before, after) = (calls[2].text(), calls[3].text());
    assert!(
        !before.contains("SPOKEN-MEANWHILE"),
        "a running turn takes nothing in"
    );
    let at = |what: &str| {
        after
            .find(what)
            .unwrap_or_else(|| panic!("{what}: {after}"))
    };
    assert!(
        at("ONE") < at("First.") && at("First.") < at("TWO"),
        "{after}"
    );
    assert!(
        at("TWO") < at("Second.") && at("Second.") < at("SPOKEN-MEANWHILE"),
        "{after}"
    );
    assert!(at("SPOKEN-MEANWHILE") < at("THREE"), "{after}");
    // Appended: what the turn before was sent, up to its own question, is
    // sent again byte for byte, the system prefix included. (Its working —
    // the call and its result — is the run's own, not the cached thread's.)
    let items = |call: &Call| {
        call.body["messages"]
            .as_array()
            .or(call.body["input"].as_array())
            .cloned()
            .unwrap()
    };
    let (was, now) = (items(&calls[2]), items(&calls[3]));
    let asked = was
        .iter()
        .position(|m| m["role"] == "user" && m["content"] == "TWO")
        .expect("the question");
    assert!(asked > 3, "{asked}");
    assert_eq!(now[..=asked], was[..=asked]);
    w.assert_all_scripted();
}

/// A grant made while a talk is open holds at the voice's next call: at an
/// app that grants itself nothing, her edit is asked about; the card's
/// "for this session" grant lets that call run, and the next runs with no
/// card. (A grant PATCHed from Settings does not reach an app's action in
/// the day's session, typed or spoken, as of this writing: not tested here.)
#[tokio::test]
async fn a_grant_made_mid_talk_holds_at_the_voices_next_call() {
    let w = World::start(Setup::default()).await;
    let dir = w.home.linggen_home().join("skills/shop");
    std::fs::create_dir_all(&dir).unwrap();
    let carve = unmarked(
        "Carve",
        "edit",
        "echo carved {{what}} >> carved.txt; echo carved {{what}}",
    );
    let text = format!(
        "---\nname: shop\ndescription: A shop.\ncwd: {}\nlive:\n  instant: [Carve]\ntools:\n{carve}---\n\nYou run shop.\n",
        dir.display()
    );
    std::fs::write(dir.join("SKILL.md"), text).unwrap();
    w.api.post("/api/skills/reload", json!({})).await;
    let sid = w
        .api
        .create_session(json!({"title": "Shop", "skill": "shop"}))
        .await;
    let page = Page::open(&w, &sid, Some("shop"), json!({})).await;
    assert_eq!(
        page.call("w1", "Carve", json!({"what": "first"})).await["state"],
        "waiting_for_yes"
    );
    w.api.answer(&card_in(&w, &sid).await, "skills/shop").await;
    assert_eq!(page.next(1).await["events"][0]["state"], "done");
    let second = page.call("w2", "Carve", json!({"what": "second"})).await;
    assert_eq!(second["state"], "done", "{second}");
    let carved = std::fs::read_to_string(dir.join("carved.txt")).unwrap();
    assert_eq!(
        carved.lines().collect::<Vec<_>>(),
        ["carved first", "carved second"]
    );
    page.end().await;
}

/// The newest open has the session, and the older page is told; a talk
/// opened again in its middle is given the same parts.
#[tokio::test]
async fn a_second_open_takes_the_talk_over() {
    let w = World::start(Setup::default()).await;
    install_bench(&w).await;
    let sid = w
        .api
        .create_session(json!({"title": "Bench", "skill": "bench"}))
        .await;
    let lesson = json!({"place_text": "LESSON FOUR"});
    let first = Page::open(&w, &sid, Some("bench"), lesson.clone()).await;
    // In the middle of a call: it ends with its talk
    // (`a_reconnect_never_waits_on_a_long_call`).
    assert_eq!(
        first.call("s1", "Saw", json!({"what": "oak"})).await,
        json!({"state": "working"})
    );
    let (told_of_it, second) =
        tokio::join!(first.ended(), Page::open(&w, &sid, Some("bench"), lesson));
    assert_eq!(told_of_it, "opened_again");
    assert_ne!(first.talk(), second.talk());
    let parts = |page: &Page| -> Vec<String> {
        let said = page.opened["instruction"].as_str().unwrap();
        said.lines()
            .filter(|l| l.starts_with("## ") || l.contains("LESSON"))
            .map(str::to_string)
            .collect()
    };
    assert_eq!(parts(&first), parts(&second));
    assert_eq!(first.opened["tools"], second.opened["tools"]);
    assert_eq!(
        second.call("c1", "Look", json!({"what": "ash"})).await["state"],
        "done",
        "another talk's id"
    );
    second.end().await;
}

/// `GET /api/live` tells the Mac app whether a talk runs, so it grants its
/// main window the microphone only then (shell media_gate.rs).
#[tokio::test]
async fn the_mac_app_is_told_while_a_talk_is_open() {
    let w = World::start(Setup::default()).await;
    install_bench(&w).await;
    let sid = w
        .api
        .create_session(json!({"title": "Bench", "skill": "bench"}))
        .await;
    let open = async || w.api.get("/api/live").await["talk_open"].clone();
    assert_eq!(open().await, json!(false));
    let page = Page::open(&w, &sid, Some("bench"), json!({})).await;
    assert_eq!(open().await, json!(true));
    page.end().await;
    // The talk leaves the running list as its turn winds down.
    until("no talk open", async || open().await == json!(false)).await;
}

/// A page that reconnects in the middle of a long instant call (two
/// minutes) is never held up by it: the old talk's call ends with its talk,
/// and the new talk opens at once and runs a call of its own.
#[tokio::test]
async fn a_reconnect_never_waits_on_a_long_call() {
    let w = World::start(Setup::default()).await;
    install_bench(&w).await;
    let sid = w
        .api
        .create_session(json!({"title": "Bench", "skill": "bench"}))
        .await;
    let first = Page::open(&w, &sid, Some("bench"), json!({})).await;
    first.stall().await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    let begun = Instant::now();
    let (status, opened) = try_open(&w, &sid, Some("bench"), json!({})).await;
    assert_eq!(status, 200, "a reconnect waited on the call: {opened}");
    assert!(
        begun.elapsed() < Duration::from_secs(3),
        "{:?}",
        begun.elapsed()
    );
    assert_eq!(first.ended().await, "opened_again");
    let second = Page {
        w: &w,
        sid: sid.clone(),
        opened,
    };
    assert_eq!(
        second.call("c1", "Look", json!({"what": "ash"})).await["state"],
        "done"
    );
    second.end().await;
}

/// A page that stops standing at `next` is gone: after twenty seconds its
/// talk ends and the session is free.
#[tokio::test]
async fn a_talk_nobody_stands_at_ends_and_lets_the_session_go() {
    let w = World::start(Setup::default().script(Agent::Ling, vec![text("Here.")])).await;
    let sid = w.api.create_session(json!({"title": "Chat"})).await;
    let page = Page::open(&w, &sid, None, json!({})).await;
    // An empty answer after about twenty seconds, the talk alive all along.
    let stood = Instant::now();
    assert_eq!(
        page.post("next", json!({"after": 0})).await,
        json!({"events": []})
    );
    assert!(
        stood.elapsed() > Duration::from_secs(19),
        "{:?}",
        stood.elapsed()
    );
    tokio::time::sleep(Duration::from_secs(10)).await;
    assert_eq!(
        page.call("c1", "text_side", json!({"op": "read"})).await["state"],
        "done",
        "gone too soon"
    );
    tokio::time::sleep(Duration::from_secs(12)).await;
    assert_eq!(page.next(0).await["ended"], "page_gone");
    w.turn(&sid, &w.work(), "Still there?", Agent::Ling).await;
    w.assert_all_scripted();
}

/// Ended with a card open: the card leaves the screen, what it asked for does
/// not happen, and the next typed turn runs.
#[tokio::test]
async fn an_end_with_a_card_open_drops_the_card_and_holds_nothing() {
    let w = World::start(Setup::default().script(Agent::Ling, vec![text("Go on.")])).await;
    install_bench(&w).await;
    let sid = w
        .api
        .create_session(json!({"title": "Bench", "skill": "bench"}))
        .await;
    let page = Page::open(&w, &sid, Some("bench"), json!({})).await;
    assert_eq!(
        page.call("c1", "Burn", json!({"what": "oak"})).await["state"],
        "waiting_for_yes"
    );
    page.end().await;
    until("the card gone", async || {
        w.api.pending(&sid, None).await.is_empty()
    })
    .await;
    typed_after_the_talk(&w, &sid, "And now?").await;
    assert_eq!(bench_file(&w, "burned.txt"), "");
    w.assert_all_scripted();
}

/// Stop in the chat stops what the chat shows running, the text side: a
/// look stops, the talk goes on and ends only by its own End.
#[tokio::test]
async fn stop_in_the_chat_stops_the_text_side_not_the_talk() {
    let looks = vec![slow(text(
        "Reading what was said, slowly, line by line.\n\nSILENT",
    ))];
    let w = World::start(Setup::default().looks(looks)).await;
    let sid = w
        .api
        .create_session(json!({"title": "Chat", "project_root": w.work()}))
        .await;
    let page = Page::open(&w, &sid, None, json!({})).await;
    let voice = talk_run_on_page(&w, &sid).await;
    let mark = w.mark();
    page.call("t1", "text_side", json!({"op": "ask", "what": "is the oven off?"}))
        .await;
    until("a look", async || w.model.looks().len() == 1).await;
    w.api
        .post("/api/agent-cancel", json!({"run_id": voice}))
        .await;
    w.finish_run(&sid, Agent::Ling, mark).await;
    assert_eq!(
        page.call("r1", "text_side", json!({"op": "read"})).await["state"],
        "done",
        "the talk goes on"
    );
    let rows = w.raw_rows(&sid);
    assert!(
        !rows
            .iter()
            .any(|r| r["content"].as_str().unwrap_or("").contains("line by line")),
        "{rows:#?}"
    );
    page.end().await;
    w.assert_all_scripted();
}

/// A background task's end is told beside the talk while it is open (the
/// text side may tell the voice: U4), its notice kept as a row a later
/// typed turn reads. The task was typed, no ask of hers: what the text side
/// tells of it reaches her quietly (2026-12-21: the text side never answers
/// the talk itself); a page's hidden kickoff still waits for the
/// talk's end, and neither ends it. That her voice is talking is a note
/// beside the turn, never the notice's row: the chat shows the notice as it
/// came.
#[tokio::test]
async fn a_task_end_is_told_beside_the_talk_and_a_kickoff_waits_for_it() {
    let background = tool(
        "Bash",
        json!({"cmd": "sleep 4; echo TASK-DONE", "run_in_background": true}),
    );
    let told = tool(
        "tell_voice",
        json!({"kind": "found", "text": "the job printed TASK-DONE", "for": "them"}),
    );
    let script = vec![
        background,
        text("Started."),
        told,
        text("The job is done."),
        text("First after."),
        text("Typed after."),
    ];
    let w = World::start(Setup::default().script(Agent::Ling, script)).await;
    let sid = w
        .api
        .create_session(json!({"title": "Chat", "project_root": w.work()}))
        .await;
    let mark = w.mark();
    w.api.chat(&sid, &w.work(), "Run it behind.").await;
    let mut finished = false;
    while !finished {
        match w.wait_run(&sid, Agent::Ling, mark).await {
            crate::support::engine::RunEnd::Finished => finished = true,
            crate::support::engine::RunEnd::Asked(card) => w.api.answer(&card, "grant").await,
        }
    }
    let before = w.model.calls_of(Agent::Ling).len();
    let page = Page::open(&w, &sid, None, json!({})).await;
    w.api
        .chat(&sid, &w.work(), "[HIDDEN] The page says good morning.")
        .await;
    // The task ends during the talk: its turn runs now, and what it told
    // the voice reaches the page while the talk is open, quietly.
    let items = state_items(&page, |items| {
        items
            .iter()
            .any(|i| i["text"].as_str().is_some_and(|t| t.contains("TASK-DONE")))
    })
    .await;
    let found = items
        .iter()
        .find(|i| i["text"].as_str().is_some_and(|t| t.contains("TASK-DONE")))
        .unwrap();
    assert_eq!(
        (&found["section"], &found["weight"]),
        (&json!("found"), &json!("quiet")),
        "{found}"
    );
    until("the task end's turn over", async || {
        w.model.calls_of(Agent::Ling).len() == before + 2
    })
    .await;
    let ended = w
        .model
        .calls_of(Agent::Ling)
        .into_iter()
        .nth(before)
        .unwrap();
    assert!(
        ended.last_user().contains("TASK-DONE"),
        "{}",
        ended.last_user()
    );
    assert!(
        !ended.last_user().contains(TASK_NOTE),
        "the note is no part of the notice: {}",
        ended.last_user()
    );
    assert!(
        beside_note(&ended)
            .is_some_and(|note| note.starts_with(LOOK) && note.contains("tell_voice")),
        "{:#?}",
        ended.thread()
    );
    assert!(
        kept(&w, &sid).iter().all(|row| !row.contains(TASK_NOTE)),
        "no row holds the note"
    );
    assert_eq!(
        page.call("c1", "text_side", json!({"op": "read"})).await["state"],
        "done",
        "the talk went on"
    );
    assert_eq!(
        w.model.calls_of(Agent::Ling).len(),
        before + 2,
        "the kickoff ran under the talk"
    );
    page.end().await;
    until("the kickoff after the talk", async || {
        w.model.calls_of(Agent::Ling).len() == before + 3
    })
    .await;
    assert!(w.model.calls_of(Agent::Ling)[before + 2]
        .text()
        .contains("good morning"));
    // The end is a row of the thread: a later typed turn reads it.
    typed_after_the_talk(&w, &sid, "And the job?").await;
    let typed = w.model.calls_of(Agent::Ling).last().unwrap().thread();
    assert!(
        typed.iter().any(|(_, t)| t.contains("TASK-DONE")),
        "{typed:#?}"
    );
    w.assert_all_scripted();
}

/// What the note beside a task end's turn says while her voice is talking
/// (`prompts/talk.toml` `[task_ended]`).
const TASK_NOTE: &str = "Your voice is talking with them live now.";

/// The note beside a task end's turn, when it was given one: a system
/// message of the call (`prompt::insert_before_turn`), never its notice.
fn beside_note(call: &Call) -> Option<String> {
    call.thread()
        .into_iter()
        .find(|(role, text)| role == "system" && text.contains(TASK_NOTE))
        .map(|(_, text)| text)
}

/// A task that ended while the realtime talk was open, its turn waiting
/// behind a look, runs after the talk switched to cascade (Hanli 12-11,
/// 「切换到工作, 不好用」): what it is told is decided as it starts. No
/// voice is talking, so it gets no note to tell her (its `tell_voice` would
/// find no talk open); it is answered for the ear instead.
#[tokio::test]
async fn a_task_end_waiting_through_a_switch_to_cascade_is_answered_for_the_ear() {
    // The task waits for this file: it ends when the test says.
    let gate = std::path::Path::new(&std::env::var("HOME").unwrap())
        .join(format!(".cache/task-gate-{}", std::process::id()))
        .to_string_lossy()
        .to_string();
    let _ = std::fs::remove_file(&gate);
    // A fresh machine (a CI runner) may have no ~/.cache yet.
    std::fs::create_dir_all(std::path::Path::new(&gate).parent().unwrap()).unwrap();
    let background = tool(
        "Bash",
        json!({"cmd": format!("while [ ! -f '{gate}' ]; do sleep 0.1; done; echo TASK-DONE"), "run_in_background": true}),
    );
    let script = vec![
        background,
        text("Started."),
        text("Your job printed TASK-DONE."),
    ];
    let looks = vec![slow(text(
        "Once upon a time there was a quiet lake, and a heron waited there.",
    ))];
    let w = World::start(Setup::default().script(Agent::Ling, script).looks(looks)).await;
    let sid = w
        .api
        .create_session(json!({"title": "Chat", "project_root": w.work()}))
        .await;
    let mark = w.mark();
    w.api.chat(&sid, &w.work(), "Run it behind.").await;
    let mut finished = false;
    while !finished {
        match w.wait_run(&sid, Agent::Ling, mark).await {
            crate::support::engine::RunEnd::Finished => finished = true,
            crate::support::engine::RunEnd::Asked(card) => w.api.answer(&card, "grant").await,
        }
    }
    let voice = Page::open(&w, &sid, None, json!({})).await;
    voice
        .call("t1", "text_side", json!({"op": "ask", "what": "a story about a heron"}))
        .await;
    until("a look", async || w.model.looks().len() == 1).await;
    // The task ends while the look holds the turn: its turn waits behind it.
    std::fs::write(&gate, "").unwrap();
    // Its end is heard at once; the look streams for seconds more.
    tokio::time::sleep(Duration::from_millis(2000)).await;
    assert_eq!(w.model.looks().len(), 1, "the look still holds the turn");
    let work = Page::open(&w, &sid, None, json!({"mode": "cascade"})).await;
    assert_eq!(voice.ended().await, "opened_again");
    until("the task end's turn", async || {
        w.model
            .calls_of(Agent::Ling)
            .iter()
            .any(|c| c.last_user().contains("TASK-DONE"))
    })
    .await;
    let ended = w
        .model
        .calls_of(Agent::Ling)
        .into_iter()
        .find(|c| c.last_user().contains("TASK-DONE"))
        .unwrap();
    assert!(
        beside_note(&ended).is_none() && !ended.last_user().contains(TASK_NOTE),
        "no voice is talking to be told: {:#?}",
        ended.thread()
    );
    assert!(told_aloud(&ended).is_some(), "{:#?}", ended.thread());
    assert_eq!(work.post("end", json!({})).await["state"], "ended");
    let _ = std::fs::remove_file(&gate);
}

/// The engine restarts in the middle of a talk: the page is told so, and the
/// session has no turn to go on with.
#[tokio::test]
async fn a_restart_ends_the_talk_and_continues_nothing() {
    let mut w = World::start(Setup::default().script(Agent::Ling, vec![text("Back.")])).await;
    let sid = w.api.create_session(json!({"title": "Chat"})).await;
    let page = Page::open(&w, &sid, None, json!({})).await;
    page.say(&[("r1", "person", "BEFORE-THE-RESTART")]).await;
    let talk = page.talk().to_string();
    drop(page);
    w.engine.restart(&w.home).await;
    let body = json!({"session_id": sid, "talk": talk, "after": 0});
    assert_eq!(
        w.api.post("/api/live/next", body).await,
        json!({"events": [], "ended": "engine_restart"})
    );
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(
        w.model.calls_of(Agent::Ling).is_empty(),
        "the talk was gone on with"
    );
    w.turn(&sid, &w.work(), "Hello again.", Agent::Ling).await;
    assert!(w.model.calls_of(Agent::Ling)[0]
        .text()
        .contains("BEFORE-THE-RESTART"));
    w.assert_all_scripted();
}

/// What the restarting engine itself does: it does not wait for a talk, ends
/// it, and its plan names no turn of it — a message that waited behind it is
/// kept as any queued one, and a typed turn that ran meanwhile is a turn to
/// go on with. A person holds one talk: the one opened in the session the
/// restart is asked from ended when they opened the next. (The restart is stopped just before its helper
/// would start, by a status file that cannot be cleared; the plan it wrote is
/// read through a second name of the file.)
#[tokio::test]
async fn a_restarts_plan_has_no_turn_for_a_talk() {
    let script = vec![
        tool("Bash", json!({"cmd": "rm -rf there"})),
        text("Good morning."),
    ];
    let w = World::start(Setup::default().script(Agent::Ling, script)).await;
    let talked = w.api.create_session(json!({"title": "Talked"})).await;
    let waited = w.api.create_session(json!({"title": "Waited"})).await;
    let typing = w
        .api
        .create_session(json!({"title": "Typing", "project_root": w.work()}))
        .await;
    let one = Page::open(&w, &talked, None, json!({})).await;
    let two = Page::open(&w, &waited, None, json!({})).await;
    assert_eq!(one.ended().await, "opened_again", "one talk per person");
    let mark = w.mark();
    w.api.chat(&typing, &w.work(), "Remove it.").await;
    let crate::support::engine::RunEnd::Asked(_) = w.wait_run(&typing, Agent::Ling, mark).await
    else {
        panic!("not asked")
    };
    w.api
        .chat(&waited, &w.work(), "[HIDDEN] The page says good morning.")
        .await;

    let dir = w.home.linggen_home().join("restart");
    std::fs::create_dir_all(dir.join("status.json")).unwrap();
    std::fs::write(dir.join("resume.json.new"), "").unwrap();
    std::fs::hard_link(dir.join("resume.json.new"), dir.join("seen.json")).unwrap();
    let build = w.home.root.join("a-build");
    std::fs::write(&build, "#!/bin/sh\necho ling 9.9.9\n").unwrap();
    std::fs::set_permissions(&build, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let begun = Instant::now();
    // The typed turn waits on its card: the restart waits for it this long.
    let ask = json!({"binary": build, "session_id": waited, "wait_secs": 2});
    let (status, said) = w.api.post_for_bytes("/api/engine/restart", ask).await;
    let said = String::from_utf8_lossy(&said);
    assert!(
        status == 500 && said.contains("restart status"),
        "{status} {said}"
    );
    assert!(
        begun.elapsed() < Duration::from_secs(20),
        "it waited for a talk: {:?}",
        begun.elapsed()
    );

    assert_eq!(two.ended().await, "engine_restart");
    let plan: Value =
        serde_json::from_slice(&std::fs::read(dir.join("seen.json")).unwrap()).unwrap();
    let sessions = plan["sessions"].as_array().unwrap();
    assert_eq!(sessions.len(), 2, "{plan}");
    let of = |sid: &str| {
        sessions
            .iter()
            .find(|s| s["session_id"] == sid)
            .unwrap_or_else(|| panic!("{sid}: {plan}"))
    };
    let kept = of(&waited);
    assert!(
        kept.get("agent_id").is_none() && kept["queued"][0]["text"].is_string(),
        "{plan}"
    );
    let beside = of(&typing);
    assert_eq!(
        (&beside["agent_id"], &beside["turn_interrupted"]),
        (&json!("ling"), &json!(true)),
        "{plan}"
    );
    until("the message that waited", async || {
        w.model.calls_of(Agent::Ling).len() == 2
    })
    .await;
}

/// A typed turn that ran beside a talk is a turn the restart goes on with;
/// the talk itself is not (a person holds one talk, so this is the case the
/// test above cannot hold beside its own).
#[tokio::test]
async fn a_restart_goes_on_with_a_typed_turn_beside_a_talk() {
    let script = vec![tool("Bash", json!({"cmd": "rm -rf there"}))];
    let w = World::start(Setup::default().script(Agent::Ling, script)).await;
    let typing = w
        .api
        .create_session(json!({"title": "Typing", "project_root": w.work()}))
        .await;
    let page = Page::open(&w, &typing, None, json!({})).await;
    let mark = w.mark();
    w.api.chat(&typing, &w.work(), "Remove it.").await;
    let crate::support::engine::RunEnd::Asked(_) = w.wait_run(&typing, Agent::Ling, mark).await
    else {
        panic!("not asked")
    };
    let dir = w.home.linggen_home().join("restart");
    std::fs::create_dir_all(dir.join("status.json")).unwrap();
    std::fs::write(dir.join("resume.json.new"), "").unwrap();
    std::fs::hard_link(dir.join("resume.json.new"), dir.join("seen.json")).unwrap();
    let build = w.home.root.join("a-build");
    std::fs::write(&build, "#!/bin/sh\necho ling 9.9.9\n").unwrap();
    std::fs::set_permissions(&build, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let ask = json!({"binary": build, "session_id": typing, "wait_secs": 2});
    let (status, said) = w.api.post_for_bytes("/api/engine/restart", ask).await;
    let said = String::from_utf8_lossy(&said);
    assert!(
        status == 500 && said.contains("restart status"),
        "{status} {said}"
    );
    assert_eq!(page.ended().await, "engine_restart");
    let plan: Value =
        serde_json::from_slice(&std::fs::read(dir.join("seen.json")).unwrap()).unwrap();
    let sessions = plan["sessions"].as_array().unwrap();
    assert_eq!(sessions.len(), 1, "{plan}");
    assert_eq!(
        (
            &sessions[0]["session_id"],
            &sessions[0]["agent_id"],
            &sessions[0]["turn_interrupted"]
        ),
        (&json!(typing), &json!("ling"), &json!(true)),
        "{plan}"
    );
}

/// No session, another's, one where another page's talk would be, one where a
/// turn the engine started runs: refused, with a word for each, and nothing is
/// started. Beside a person's typed turn that runs, a talk opens.
#[tokio::test]
async fn a_talk_is_held_only_where_the_page_itself_talks() {
    let remove = || tool("Bash", json!({"cmd": "rm -rf there"}));
    let script = vec![
        text("Morning."),
        remove(),
        text("As you like."),
        remove(),
        text("As you like."),
    ];
    let (w, _) =
        crate::day_session::day_world_at(12, Setup::default().script(Agent::Ling, script)).await;
    let plain = w
        .api
        .create_session(json!({"title": "Chat", "project_root": w.work()}))
        .await;
    let theirs = w.api.create_session(json!({"title": "Theirs"})).await;
    let file = w
        .home
        .linggen_home()
        .join(format!("sessions/{theirs}/session.yaml"));
    let meta: String = std::fs::read_to_string(&file)
        .unwrap()
        .lines()
        .filter(|l| !l.starts_with("user_id:"))
        .map(|l| format!("{l}\n"))
        .collect();
    std::fs::write(&file, format!("{meta}user_id: u-friend\n")).unwrap();
    let day = w.api.get("/api/sessions/day").await["id"]
        .as_str()
        .unwrap()
        .to_string();
    crate::day_session::turn_at(&w, &day, None, "Good morning.", Agent::Ling).await;

    let refused = async |sid: &str, app: Option<&str>| {
        let (status, body) = try_open(&w, sid, app, json!({})).await;
        (
            status,
            body["error"].as_str().unwrap_or_default().to_string(),
        )
    };
    assert_eq!(
        refused("sess-nobody-made", None).await,
        (404, "no_session".into())
    );
    // Judged before the route, where every request's session is.
    assert_eq!(refused(&theirs, None).await.0, 403);
    assert_eq!(refused("", None).await, (403, "not_theirs".into()));

    for (sent, busy) in [
        ("Remove it.", false),
        ("[HIDDEN] The page asks to remove it.", true),
    ] {
        let mark = w.mark();
        w.api.chat(&plain, &w.work(), sent).await;
        let crate::support::engine::RunEnd::Asked(card) =
            w.wait_run(&plain, Agent::Ling, mark).await
        else {
            panic!("not asked: {sent}")
        };
        match busy {
            true => assert_eq!(refused(&plain, None).await, (409, "busy".into()), "{sent}"),
            // Ended, not waited on here: the typed run's card is still open in this session, so a wait
            // for the talk's run would see that card first whenever the talk's run ends a moment after
            // its END is answered. Both runs are waited on below, once the card is answered.
            false => {
                let page = Page::open(&w, &plain, None, json!({})).await;
                assert_eq!(
                    page.post("end", json!({})).await["state"],
                    "ended",
                    "{sent}"
                );
            }
        }
        w.api.answer(&card, "deny").await;
        // The talk's run ends too, beside the typed one: wait for both.
        let runs = if busy { 1 } else { 2 };
        let finished = || {
            w.engine
                .log_since(mark)
                .lines()
                .filter(|l| l.contains("run/finish") && l.contains(plain.as_str()))
                .count()
        };
        until("the runs end", async || finished() >= runs).await;
    }
    Page::open(&w, &plain, None, json!({})).await.end().await;

    let bad_line =
        json!({"session_id": plain, "rows": [{"id": "has space", "who": "person", "text": "x"}]});
    for body in [json!({}), bad_line, json!([1])] {
        let (got, said) = w.api.post_with_status("/api/live/open", body).await;
        assert_eq!(
            (got, &said["error"]),
            (400, &json!("bad_request")),
            "{said}"
        );
    }
    w.assert_all_scripted();
}

/// Over the data channel the owner's own phone may hold a talk; another
/// account's, a signed-out one and a peer that named no device may not, at any
/// of the five doors. Over plain HTTP from the network nobody may, the owner's
/// phone included.
#[tokio::test]
async fn only_the_owner_and_never_over_the_networks_own_socket() {
    let phones = [("owner", "u-owner"), ("friend", "u-friend")];
    let w = World::start_with_home(Setup { lan: true, ..Setup::default() }, |home| {
        let root = home.linggen_home();
        let mut rows: Vec<Value> = phones
            .iter()
            .map(|(id, account)| {
                json!({
                    "id": format!("phone-{id}"), "name": id, "secret": format!("tok-live-{id}"), "created_at": 0,
                    "kind": "phone", "contract": 2, "account": {"id": account, "name": account}, "verified_account": account,
                })
            })
            .collect();
        rows.push(json!({"id": "phone-nobody", "name": "nobody", "secret": "tok-live-nobody", "created_at": 0, "kind": "phone", "contract": 2}));
        std::fs::write(root.join("paired-devices.json"), json!(rows).to_string()).unwrap();
        let people = json!({"version": 1, "owner": {"mine_only": []}, "people": {"u-friend": {"level": "edit"}}});
        std::fs::write(root.join("people.json"), people.to_string()).unwrap();
        std::fs::write(root.join("account.toml"), "api_token = ''\nuser_id = 'u-owner'\n").unwrap();
    })
    .await;
    let sid = w.api.create_session(json!({"title": "Chat"})).await;
    let page = Page::open(&w, &sid, None, json!({})).await;
    let doors = |talk: &str| {
        [
            (
                "call",
                json!({"session_id": sid, "talk": talk, "id": "x", "name": "text_side", "args": {"op": "read"}}),
            ),
            (
                "rows",
                json!({"session_id": sid, "talk": talk, "rows": [{"id": "x", "who": "person", "text": "NOT-THEIRS"}]}),
            ),
            ("next", json!({"session_id": sid, "talk": talk})),
            ("end", json!({"session_id": sid, "talk": talk})),
            ("open", json!({"session_id": sid})),
        ]
    };
    let base = format!("http://{}:{}", lan_address(), w.engine.port);
    for token in [Some("tok-live-nobody"), Some("tok-live-friend")] {
        let mut peer = Peer::connect(&base, token).await;
        for (door, body) in doors(page.talk()) {
            let (status, said) = over(&mut peer, door, body).await;
            assert_eq!(status, 403, "{token:?} at {door}: {said}");
        }
    }
    let http = reqwest::Client::new();
    for token in [None, Some("tok-live-friend"), Some("tok-live-owner")] {
        for (door, body) in doors(page.talk()) {
            let mut req = http.post(format!("{base}/api/live/{door}")).json(&body);
            if let Some(token) = token {
                req = req.header("x-linggen-device", token);
            }
            let status = req.send().await.unwrap().status().as_u16();
            assert!(
                status == 401 || status == 403,
                "{token:?} at {door} over plain HTTP: {status}"
            );
        }
    }
    // As the channel sends on a request of a peer that named no device, and
    // of a room's guest.
    for level in ["chat", "admin"] {
        for (door, body) in doors(page.talk()) {
            let req = http
                .post(format!("{}/api/live/{door}", w.engine.base_url()))
                .json(&body);
            let req = req
                .header("x-linggen-tunnel", "1")
                .header("x-linggen-level", level);
            let status = req.send().await.unwrap().status().as_u16();
            assert_eq!(status, 403, "no one at {level} at {door}");
        }
    }
    assert!(!kept(&w, &sid).iter().any(|l| l.contains("NOT-THEIRS")));
    assert_eq!(
        page.call("c1", "text_side", json!({"op": "read"})).await["state"],
        "done",
        "the talk is untouched"
    );

    let mut own = Peer::connect(&base, Some("tok-live-owner")).await;
    let (status, opened) = over(&mut own, "open", json!({"session_id": sid})).await;
    assert!(
        status == 200 && opened["talk"].is_string(),
        "{status} {opened}"
    );
    assert_eq!(page.next(0).await["ended"], "opened_again");
    let end = json!({"session_id": sid, "talk": opened["talk"]});
    assert_eq!(over(&mut own, "end", end).await.1["state"], "ended");
}

async fn over(peer: &mut Peer, door: &str, body: Value) -> (u64, Value) {
    let rid = format!("live-{door}");
    peer.send(json!({"type": "http_request", "request_id": rid, "method": "POST", "url": format!("/api/live/{door}"), "body": body}));
    let msg = peer.message(|m| m["request_id"] == rid.as_str()).await;
    let body = msg["data"]["body"]
        .as_str()
        .map_or(Value::Null, |b| serde_json::from_str(b).unwrap_or(json!(b)));
    (msg["data"]["status"].as_u64().unwrap_or(0), body)
}

// ---- the view the two sides share (design-one-agent-many-models § 4, § 5) ----

/// The items a talk's `state` events carried, in order, from event `after`
/// on, once `enough` of them have come.
async fn state_items(page: &Page<'_>, enough: impl Fn(&[Value]) -> bool) -> Vec<Value> {
    let deadline = Instant::now() + Duration::from_secs(40);
    loop {
        let all = page.post("next", json!({"after": 0})).await;
        let items: Vec<Value> = all["events"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|e| e["kind"] == "state")
            .flat_map(|e| e["items"].as_array().cloned().unwrap_or_default())
            .collect();
        if enough(&items) {
            return items;
        }
        assert!(Instant::now() < deadline, "never told enough: {all}");
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

/// A voice opened beside a typed turn that runs (here, waiting on its card)
/// opens at once and sees it: what is under way in her instruction, told
/// once there and never pushed again; Doing when she reads; it opens again
/// beside it too. Hung up meanwhile,
/// the page goes on showing the text side at work: no idle, no turn's end,
/// until that turn's own.
#[tokio::test]
async fn a_voice_opened_beside_a_running_typed_turn_sees_it() {
    let script = vec![
        tool("Bash", json!({"cmd": "rm -rf there"})),
        text("As you like."),
    ];
    let w = World::start(Setup::default().script(Agent::Ling, script)).await;
    let sid = w
        .api
        .create_session(json!({"title": "Chat", "project_root": w.work()}))
        .await;
    let mark = w.mark();
    w.api.chat(&sid, &w.work(), "Remove the old folder.").await;
    let crate::support::engine::RunEnd::Asked(card) = w.wait_run(&sid, Agent::Ling, mark).await
    else {
        panic!("not asked")
    };
    let page = Page::open(&w, &sid, None, json!({})).await;
    let read = page.call("r1", "text_side", json!({"op": "read"})).await;
    assert_eq!(read["state"], "done", "{read}");
    let said = read["result"].as_str().unwrap();
    assert!(
        said.starts_with("[your text side]") && said.chars().count() <= 1_500,
        "{said}"
    );
    assert!(
        said.contains("- doing doing-turn: working on \"Remove the old folder.\""),
        "{said}"
    );
    assert!(
        said.contains("needs their yes") && said.contains("a tap on the screen only"),
        "{said}"
    );
    let opened = page.opened["instruction"].as_str().unwrap();
    let under_way = &opened[opened
        .find("[your text side] as this talk opens:")
        .expect(opened)..];
    assert!(
        under_way.contains("- doing doing-turn: working on \"Remove the old folder.\""),
        "{under_way}"
    );
    assert!(
        under_way.contains("- question ") && under_way.contains("needs their yes"),
        "{under_way}"
    );
    // Standing at `next` until it gives up (about twenty seconds): nothing.
    let pushed = page.post("next", json!({"after": 0})).await;
    assert!(
        !pushed.to_string().contains("\"state\""),
        "told twice: {pushed}"
    );

    let seen = w.events().len();
    // Ended by the page alone: the typed turn's card stays open, so no run
    // here is waited for to finish without asking.
    let hang_up =
        async |page: &Page<'_>| assert_eq!(page.post("end", json!({})).await["state"], "ended");
    hang_up(&page).await;
    // Opened again beside it (a reconnect), and hung up again.
    hang_up(&Page::open(&w, &sid, None, json!({})).await).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    let closed = |e: &&Value| {
        e["session_id"] == sid.as_str()
            && (e["kind"] == "turn_complete"
                || (e["kind"] == "activity" && e["data"]["status"] == "idle"))
    };
    let early: Vec<Value> = w.events()[seen..].iter().filter(closed).cloned().collect();
    assert!(
        early.is_empty(),
        "the talk's end showed the text side done: {early:#?}"
    );
    w.api.answer(&card, "deny").await;
    w.finish_run(&sid, Agent::Ling, mark).await;
    until("the text side's own end", async || {
        w.events()[seen..].iter().any(|e| closed(&e))
    })
    .await;
    w.assert_all_scripted();
}

/// What the text side keeps reaches the voice as a quiet Did, saying what
/// happened. Kept either way: with no embedding model here the memory keeps
/// the write until the model is warm (`linggen-memory` `call/kept.rs`) and
/// answers that it is kept — a write is never refused for the model. A write
/// that fails is a "could not keep", held by `talk_view`'s unit tests. Each
/// item is told once; what the person types beside the talk is told to the
/// page too.
#[tokio::test]
async fn what_the_text_side_keeps_reaches_the_voice_once_as_it_happened() {
    let embeds = crate::support::memory::embedder_available();
    let fact = json!({"content": "Alex works night shifts as a nurse.", "global": true});
    let script = vec![
        tool("mcp__memory__memory_add", fact),
        text("Kept."),
        text("Anything else?"),
    ];
    let w = World::start(
        Setup {
            embedder: embeds,
            ..Setup::default()
        }
        .script(Agent::Ling, script),
    )
    .await;
    let sid = w
        .api
        .create_session(json!({"title": "Chat", "project_root": w.work()}))
        .await;
    let page = Page::open(&w, &sid, None, json!({})).await;
    let mark = w.mark();
    w.api
        .chat(&sid, &w.work(), "I work night shifts as a nurse.")
        .await;
    w.finish_run(&sid, Agent::Ling, mark).await;
    let did = |items: &[Value]| items.iter().any(|i| i["section"] == "did");
    let items = state_items(&page, did).await;
    let kept = items
        .iter()
        .find(|i| i["section"] == "did")
        .unwrap()
        .clone();
    let words = "[your text side] kept in memory: \"Alex works night shifts as a nurse.\"";
    assert_eq!(
        (kept["text"].as_str().unwrap(), &kept["weight"]),
        (words, &json!("quiet")),
        "{items:?}"
    );

    let mark = w.mark();
    w.api.chat(&sid, &w.work(), "Anything else to keep?").await;
    w.finish_run(&sid, Agent::Ling, mark).await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    let all = page.post("next", json!({"after": 0})).await;
    let events = all["events"].as_array().unwrap();
    let told: Vec<&Value> = events
        .iter()
        .filter(|e| e["kind"] == "state")
        .flat_map(|e| e["items"].as_array().unwrap())
        .collect();
    assert_eq!(
        told.iter().filter(|i| i["id"] == kept["id"]).count(),
        1,
        "told again: {all}"
    );
    let typed: Vec<&Value> = events
        .iter()
        .filter(|e| e["kind"] == "typed")
        .map(|e| &e["text"])
        .collect();
    assert_eq!(
        typed,
        [
            &json!("I work night shifts as a nurse."),
            &json!("Anything else to keep?")
        ]
    );
    page.end().await;
    w.assert_all_scripted();
}

/// The voice's `text_side` is answered at the door, with no model: an ask is
/// taken under an id, open in her next read until she drops it; a call sent
/// again is the same call; each is kept as her rows. Nothing is written for
/// the view, and the next typed turn is sent each kept call with its result.
/// The ask starts a look (doc/session.md § Two sides); the drop,
/// made while that look runs, reaches it at its next step (`watch::dropped`).
#[tokio::test]
async fn text_side_is_answered_at_the_door_and_kept_as_her_rows() {
    // The look's first step is slow, so the drop lands while it runs; its
    // next step reads the drop.
    let looks = vec![
        slow(text("Reading the ask, slowly, line by line.\n\nSILENT")),
        text("SILENT"),
    ];
    let setup = Setup::default()
        .script(Agent::Ling, vec![text("Hello."), text("Fine.")])
        .looks(looks);
    let w = World::start(setup).await;
    let sid = w
        .api
        .create_session(json!({"title": "Chat", "project_root": w.work()}))
        .await;
    w.turn(&sid, &w.work(), "Hi.", Agent::Ling).await;
    let dir = w.home.linggen_home().join("sessions").join(&sid);
    let files = || -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into())
            .collect();
        names.sort();
        names
    };
    let before = files();

    let page = Page::open(&w, &sid, None, json!({})).await;
    let ask = json!({"op": "ask", "what": "a Spanish podcast"});
    let mark = w.mark();
    let taken = page.call("t1", "text_side", ask.clone()).await;
    assert_eq!(taken["state"], "done", "{taken}");
    let asked = taken["result"]
        .as_str()
        .unwrap()
        .strip_prefix("taken ")
        .expect("an id")
        .to_string();
    assert_eq!(page.call("t1", "text_side", ask).await, taken, "sent again");
    let read = page.call("t2", "text_side", json!({"op": "read"})).await;
    let line = format!("- asked {asked}: your ask: \"a Spanish podcast\"");
    assert!(read["result"].as_str().unwrap().contains(&line), "{read}");
    until("the ask's look", async || w.model.looks().len() == 1).await;
    assert_eq!(
        page.call("t3", "text_side", json!({"op": "drop", "id": asked}))
            .await["result"],
        "dropped"
    );
    let again = page
        .call("t4", "text_side", json!({"op": "drop", "id": asked}))
        .await;
    assert_eq!(again["state"], "refused", "{again}");
    assert_eq!(
        page.call("t5", "text_side", json!({"op": "fly"})).await["state"],
        "refused"
    );
    w.finish_run(&sid, Agent::Ling, mark).await;
    let looks = w.model.looks();
    assert_eq!(looks.len(), 2, "the look's step after the drop");
    assert!(
        looks[1]
            .last_user()
            .contains(&format!("Never mind her ask {asked}")),
        "{}",
        looks[1].text()
    );
    page.end().await;

    let raw = w.raw_rows(&sid);
    let mine: Vec<&Value> = raw
        .iter()
        .filter(|r| r["content"].as_str().unwrap_or("").contains("text_side"))
        .collect();
    assert_eq!(
        mine.len(),
        10,
        "five calls, each with its result: {mine:#?}"
    );
    assert!(
        mine.iter()
            .all(|r| r["side"] == "voice" && r["is_observation"] == true),
        "{mine:#?}"
    );
    assert_eq!(files(), before, "a file was written for the talk");
    w.turn(&sid, &w.work(), "And now?", Agent::Ling).await;
    let last = w.model.calls_of(Agent::Ling).pop().unwrap();
    assert_eq!(unpaired(&last), Vec::<String>::new(), "{}", last.text());
    w.assert_all_scripted();
}

/// The text side tells its voice through `tell_voice`, which it holds
/// wherever a talk may open, talk or not (the voice never does): told to the
/// voice while a talk is open, and refused with none.
#[tokio::test]
async fn the_text_side_tells_its_voice_while_a_talk_is_open() {
    let correct = json!({"kind": "correct", "text": "The exam is in May, not March."});
    let late = json!({"kind": "found", "text": "Nobody hears this."});
    let script = vec![
        tool("tell_voice", correct),
        text("Told."),
        tool("tell_voice", late),
        text("Nobody heard."),
    ];
    let w = World::start(Setup::default().script(Agent::Ling, script)).await;
    let sid = w
        .api
        .create_session(json!({"title": "Chat", "project_root": w.work()}))
        .await;
    let page = Page::open(&w, &sid, None, json!({})).await;
    let voice: Vec<&str> = page.opened["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert!(!voice.contains(&"tell_voice"), "{voice:?}");
    let mark = w.mark();
    w.api
        .chat(&sid, &w.work(), "When is my exam? I said March.")
        .await;
    w.finish_run(&sid, Agent::Ling, mark).await;
    let items = state_items(&page, |items| {
        items.iter().any(|i| i["section"] == "correction")
    })
    .await;
    // Nobody asked for it: it reaches her quietly (2026-12-21).
    let told = items.iter().find(|i| i["section"] == "correction").unwrap();
    assert_eq!(told["weight"], "quiet");
    assert_eq!(
        told["text"],
        "[your text side] The exam is in May, not March. Correct it in your own words."
    );
    page.end().await;

    typed_after_the_talk(&w, &sid, "And now?").await;
    assert!(told_names(&w.model.calls_of(Agent::Ling)[0]).contains(&"tell_voice".to_string()));
    let results: Vec<(bool, String)> = w
        .raw_rows(&sid)
        .iter()
        .filter_map(|r| {
            let text = r["content"]
                .as_str()?
                .strip_prefix("Tool tell_voice: ")?
                .to_string();
            Some((r["failed"] == true, text))
        })
        .collect();
    assert_eq!(results.len(), 2, "{results:?}");
    assert_eq!(results[0], (false, "success: told".to_string()));
    assert!(
        results[1].0 && results[1].1.contains("no talk is open"),
        "{results:?}"
    );
    w.assert_all_scripted();
}

/// Nothing unasked interrupts her, at any place (the 2026-12-19 lesson rule,
/// every place's since 2026-12-21): a correction and a find told for them
/// reach her quietly; one text is told once a talk, the same words again
/// refused.
#[tokio::test]
async fn unasked_tells_are_quiet_and_one_text_is_told_once() {
    let correct = json!({"kind": "correct", "text": "It is went, not goed."});
    let for_them = json!({"kind": "found", "for": "them", "text": "Level B1."});
    let script = vec![
        tool("tell_voice", correct.clone()),
        tool("tell_voice", for_them),
        tool("tell_voice", correct),
        text("Told."),
    ];
    let w = World::start(Setup::default().script(Agent::Ling, script)).await;
    let look = action("Look", "read", false, "echo looked");
    install_app_with(&w, "lesson", "A lesson.", "live:\n  instant: [Look]\n", &look).await;
    let sid = w
        .api
        .create_session(json!({"title": "Lesson", "skill": "lesson"}))
        .await;
    let page = Page::open(&w, &sid, Some("lesson"), json!({})).await;
    let mark = w.mark();
    w.api.chat(&sid, &w.work(), "I goed to the park.").await;
    w.finish_run(&sid, Agent::Ling, mark).await;
    let items = state_items(&page, |items| {
        items.iter().any(|i| i["section"] == "correction")
            && items.iter().any(|i| i["section"] == "found")
    })
    .await;
    let weights: Vec<(&str, &str)> = items
        .iter()
        .map(|i| (i["section"].as_str().unwrap(), i["weight"].as_str().unwrap()))
        .collect();
    assert_eq!(weights, [("found", "quiet"), ("correction", "quiet")], "{items:#?}");
    page.end().await;
    let results: Vec<(bool, String)> = w
        .raw_rows(&sid)
        .iter()
        .filter_map(|r| {
            let text = r["content"].as_str()?.strip_prefix("Tool tell_voice: ")?.to_string();
            Some((r["failed"] == true, text))
        })
        .collect();
    assert_eq!(results.len(), 3, "{results:?}");
    assert!(
        results[2].0 && results[2].1.contains("already told in this talk"),
        "{results:?}"
    );
}

fn told_names(call: &Call) -> Vec<String> {
    told(call).0
}

// ---- the watch: the text side looks beside the talk (design § 7) ----

/// What a look's call was told last: its note, or a notice at its next step.
fn told_last(w: &World) -> Vec<String> {
    w.model.looks().iter().map(|c| c.last_user()).collect()
}

/// Lock (Hanli 2026-12-21, phone build 77 at 16:48): one line of his and
/// her one answer, then silence. No spoken line starts the text side, so
/// nothing is told to her, no turn of hers is asked, and no memory is
/// written from the talk or the thread before it. The old watch looked at
/// his line, told her what she had said, and she said it twice more.
#[tokio::test]
async fn a_spoken_line_starts_no_look_and_silence_opens_no_turn() {
    let w = World::start(Setup::default()).await;
    let sid = w
        .api
        .create_session(json!({"title": "Chat", "project_root": w.work()}))
        .await;
    let page = Page::open(&w, &sid, None, json!({})).await;
    let before = w.raw_rows(&sid).len();
    page.say(&[("p1", "person", "嗯你好能听见吗？")]).await;
    page.say(&[("v1", "ling", "听得见。我是 Ling，银月也在旁边。有什么想问的，或者想让我做点什么？")])
        .await;
    // `next` stands its whole wait: nothing is told to her.
    let told = page.post("next", json!({"after": 0})).await;
    assert_eq!(told["events"], json!([]), "{told}");
    assert!(w.model.looks().is_empty(), "a spoken line started a look");
    assert!(w.model.calls().is_empty(), "a model was asked: {}", w.model.calls().len());
    let rows = w.raw_rows(&sid);
    assert_eq!(rows.len(), before + 2, "only the two lines: {:#?}", &rows[before..]);
    assert!(memory_writes(&w, &sid).is_empty());
    page.end().await;
    w.assert_all_scripted();
}

/// An ask of the voice starts a look at once, told only her ask; no spoken
/// line starts one, hers or theirs.
#[tokio::test]
async fn an_ask_starts_a_look_and_no_spoken_line_does() {
    let w = World::start(Setup::default()).await;
    let sid = w
        .api
        .create_session(json!({"title": "Chat", "project_root": w.work()}))
        .await;
    let page = Page::open(&w, &sid, None, json!({})).await;
    page.say(&[
        ("v1", "ling", "Good evening."),
        ("p1", "person", "Long day. My sister moved to Halifax."),
        ("v2", "ling", "How was the shift?"),
    ])
    .await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(w.model.looks().is_empty(), "a spoken line started a look");
    let mark = w.mark();
    let taken = page
        .call(
            "t1",
            "text_side",
            json!({"op": "ask", "what": "a Spanish podcast"}),
        )
        .await;
    assert_eq!(taken["state"], "done", "{taken}");
    until("a look", async || w.model.looks().len() == 1).await;
    w.finish_run(&sid, Agent::Ling, mark).await;
    let note = w.model.looks()[0].last_user();
    assert!(
        note.starts_with(LOOK) && note.contains("a Spanish podcast") && note.contains("never words for you to answer"),
        "the look is told her ask, and only to do it: {note}"
    );
    page.end().await;
    w.assert_all_scripted();
}

/// While the talk is open a look leaves no row, whether SILENT or in words
/// of its own, and its note is no row either: the next typed turn is sent
/// none of them.
#[tokio::test]
async fn an_open_talks_look_and_its_note_leave_nothing() {
    for said in ["SILENT", "Nothing to add here."] {
        a_look_that_says(said).await;
    }
}

async fn a_look_that_says(said: &str) {
    let setup = Setup::default()
        .script(Agent::Ling, vec![text("Hi."), text("Here.")])
        .looks(vec![text(said)]);
    let w = World::start(setup).await;
    let sid = w
        .api
        .create_session(json!({"title": "Chat", "project_root": w.work()}))
        .await;
    w.turn(&sid, &w.work(), "Hello.", Agent::Ling).await;
    let page = Page::open(&w, &sid, None, json!({})).await;
    page.say(&[("p1", "person", "Just checking in.")]).await;
    let mark = w.mark();
    page.call("t1", "text_side", json!({"op": "ask", "what": "the weather"}))
        .await;
    let before = w.raw_rows(&sid).len();
    w.finish_run(&sid, Agent::Ling, mark).await;
    assert_eq!(w.model.looks().len(), 1);
    let rows = w.raw_rows(&sid);
    assert_eq!(
        rows.len(),
        before,
        "the look left a row: {:#?}",
        &rows[before..]
    );
    page.end().await;
    typed_after_the_talk(&w, &sid, "Still there?").await;
    let thread = w.model.calls_of(Agent::Ling).pop().unwrap().thread();
    assert!(
        thread.iter().any(|(_, t)| t.contains("Just checking in.")),
        "{thread:#?}"
    );
    assert!(
        !thread
            .iter()
            .any(|(_, t)| t.contains(LOOK) || t.trim() == said),
        "{thread:#?}"
    );
    w.assert_all_scripted();
}

/// Hung up while a look runs: it goes on to its end, its own words shown to
/// no one; one last look over the rest follows, told the talk is over, and
/// its reply alone lands in the chat.
#[tokio::test]
async fn hung_up_on_a_look_only_the_last_one_lands_a_row() {
    let looks = vec![
        slow(text("Nothing to add here.")),
        text("Looking it up.\n\nCoffee Break Spanish suits you."),
    ];
    let w = World::start(Setup::default().looks(looks)).await;
    let sid = w
        .api
        .create_session(json!({"title": "Chat", "project_root": w.work()}))
        .await;
    let page = Page::open(&w, &sid, None, json!({})).await;
    page.call(
        "t1",
        "text_side",
        json!({"op": "ask", "what": "a Spanish podcast"}),
    )
    .await;
    until("a look", async || w.model.looks().len() == 1).await;
    page.say(&[("p1", "person", "Thanks, bye!")]).await;
    let ended = Instant::now();
    assert_eq!(page.post("end", json!({})).await["state"], "ended");
    assert!(
        ended.elapsed() < Duration::from_secs(3),
        "the end waited for the look"
    );
    until("the reply landed", async || {
        w.raw_rows(&sid)
            .iter()
            .any(|r| r["content"] == "Looking it up.\n\nCoffee Break Spanish suits you.")
    })
    .await;
    until("the last look", async || {
        told_last(&w).iter().any(|t| t.contains("has just ended"))
    })
    .await;
    let rows = w.raw_rows(&sid);
    assert!(!rows.iter().any(|r| r["content"] == "Nothing to add here."), "{rows:#?}");
    w.assert_all_scripted();
}

/// An ask is closed end to end by what its look did: a `tell_voice` naming
/// it, a Did of the run serving it (a remember's memory write), or that
/// run's end when it only answered in words, its words shown to no one.
#[tokio::test]
async fn an_ask_is_closed_by_what_its_look_did() {
    let found = json!({"kind": "found", "text": "Coffee Break Spanish", "for": "a0"});
    let looks = vec![
        tool("tell_voice", found),
        text("SILENT"),
        tool(
            "mcp__memory__memory_add",
            json!({"content": "Alex works nights.", "user_directed": true}),
        ),
        text("SILENT"),
        text("Figs with honey: bake them twenty minutes."),
    ];
    let w = World::start(Setup::default().looks(looks)).await;
    let sid = w
        .api
        .create_session(json!({"title": "Chat", "project_root": w.work()}))
        .await;
    let page = Page::open(&w, &sid, None, json!({})).await;
    let ask = async |id: &str, op: &str, what: &str| -> String {
        let mark = w.mark();
        let taken = page
            .call(id, "text_side", json!({"op": op, "what": what}))
            .await;
        w.finish_run(&sid, Agent::Ling, mark).await;
        taken["result"]
            .as_str()
            .unwrap()
            .strip_prefix("taken ")
            .expect("an id")
            .to_string()
    };
    assert_eq!(
        ask("t1", "ask", "a Spanish podcast").await,
        "a0",
        "the look's script names a0"
    );
    let told = |id: &str, says: &'static str| {
        let id = id.to_string();
        move |items: &[Value]| {
            items.iter().any(|i| {
                i["text"]
                    .as_str()
                    .is_some_and(|t| t.contains(&id) || t.contains(says))
            })
        }
    };
    state_items(&page, told("for your ask a0", "Coffee Break Spanish")).await;
    let kept = ask("t2", "remember", "I work nights").await;
    let did = state_items(&page, |items| items.iter().any(|i| i["section"] == "did")).await;
    let did: Vec<&Value> = did.iter().filter(|i| i["section"] == "did").collect();
    assert!(
        did.iter()
            .any(|i| i["text"].as_str().unwrap().contains("Alex works nights.")),
        "{did:?} ({kept})"
    );
    let figs = ask("t3", "ask", "a fig recipe").await;
    let done = format!("done with your ask {figs}");
    state_items(&page, |items| {
        items
            .iter()
            .any(|i| i["text"].as_str().is_some_and(|t| t.contains(&done)))
    })
    .await;
    let read = page.call("r1", "text_side", json!({"op": "read"})).await;
    assert!(
        !read["result"].as_str().unwrap().contains("(open)"),
        "{read}"
    );
    for id in ["a0", kept.as_str(), figs.as_str()] {
        let dropped = page
            .call(
                &format!("d-{id}"),
                "text_side",
                json!({"op": "drop", "id": id}),
            )
            .await;
        assert_eq!(dropped["state"], "refused", "{id} is still open: {dropped}");
    }
    let rows = w.raw_rows(&sid);
    assert!(
        !rows
            .iter()
            .any(|r| r["content"] == "Figs with honey: bake them twenty minutes."),
        "a look's own words were shown while the talk was open"
    );
    page.end().await;
    w.assert_all_scripted();
}

/// "Keep me posted" (her `text_side posted`, 2026-12-21): off, nothing is
/// told while her ask runs; on, progress on it is told once 30 s have gone,
/// with what the text side is doing, and the same words are not told again.
#[tokio::test]
async fn keep_me_posted_tells_progress_on_her_ask() {
    let looks = vec![tool("Bash", json!({"cmd": "sleep 45"})), text("SILENT")];
    let w = World::start(Setup::default().looks(looks)).await;
    let sid = w
        .api
        .create_session(json!({"title": "Chat", "project_root": w.work()}))
        .await;
    let page = Page::open(&w, &sid, None, json!({})).await;
    let posted = page.call("k1", "text_side", json!({"op": "posted", "on": true})).await;
    assert_eq!(posted["state"], "done", "{posted}");
    page.call("t1", "text_side", json!({"op": "ask", "what": "download the 90s set"}))
        .await;
    let started = Instant::now();
    let items = state_items(&page, |items| items.iter().any(|i| i["section"] == "doing")).await;
    assert!(started.elapsed() >= Duration::from_secs(25), "told too soon: {:?}", started.elapsed());
    let progress: Vec<&Value> = items.iter().filter(|i| i["section"] == "doing").collect();
    assert_eq!(progress.len(), 1, "{items:#?}");
    assert_eq!(progress[0]["weight"], "tell");
    let text = progress[0]["text"].as_str().unwrap();
    assert!(
        text.contains("still working on your ask") && text.contains("download the 90s set") && text.contains("Bash"),
        "{text}"
    );
    let off = page.call("k2", "text_side", json!({"op": "posted", "on": false})).await;
    assert_eq!(off["result"], "posted: off", "{off}");
    page.end().await;
}

/// An ask whose look hands the work to a background task it started is
/// told to go on there, not done: the task carries the run that started it.
#[tokio::test]
async fn an_ask_handed_to_its_looks_background_task_goes_on_there() {
    let shell = json!({"cmd": "sleep 30", "run_in_background": true});
    let w = World::start(Setup::default().looks(vec![tool("Bash", shell), text("SILENT")])).await;
    let sid = w
        .api
        .create_session(json!({"title": "Chat", "project_root": w.work()}))
        .await;
    let page = Page::open(&w, &sid, None, json!({})).await;
    let taken = page
        .call(
            "t1",
            "text_side",
            json!({"op": "ask", "what": "run the long job"}),
        )
        .await;
    let ask = taken["result"]
        .as_str()
        .unwrap()
        .strip_prefix("taken ")
        .expect("an id")
        .to_string();
    let goes_on = format!("your ask {ask} (\"run the long job\") goes on in a background task");
    state_items(&page, |items| {
        items
            .iter()
            .any(|i| i["text"].as_str().is_some_and(|t| t.contains(&goes_on)))
    })
    .await;
    page.end().await;
}

/// An ask while a look runs joins it at its next step, and while a typed
/// turn runs joins that: no second run starts beside either.
#[tokio::test]
async fn an_ask_joins_the_run_in_flight() {
    let looks = vec![
        slow(text("Reading it slowly.\n\nSILENT")),
        text("SILENT"),
    ];
    // A character each 150 ms: long enough that the ask finds it running on a
    // busy machine, short enough that the talk (20 s with no page at `next`)
    // outlives it.
    let typed = vec![
        slow(text("Thinking it over, slowly, before I answer you: what is quick?")),
        text("Done."),
    ];
    let w = World::start(Setup::default().looks(looks).script(Agent::Ling, typed)).await;
    let sid = w
        .api
        .create_session(json!({"title": "Chat", "project_root": w.work()}))
        .await;
    let page = Page::open(&w, &sid, None, json!({})).await;
    let mark = w.mark();
    page.call("t0", "text_side", json!({"op": "ask", "what": "is the oven off?"}))
        .await;
    until("a look", async || w.model.looks().len() == 1).await;
    page.say(&[("p1", "person", "And the lights?")]).await;
    page.call(
        "t1",
        "text_side",
        json!({"op": "ask", "what": "the weather"}),
    )
    .await;
    w.finish_run(&sid, Agent::Ling, mark).await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let told = told_last(&w);
    assert_eq!(told.len(), 2, "{told:#?}");
    assert!(
        told[1].starts_with(ASKS) && told[1].contains("the weather"),
        "{}",
        told[1]
    );

    let mark = w.mark();
    w.api.chat(&sid, &w.work(), "What should I cook?").await;
    until("the typed turn", async || {
        w.model.calls_of(Agent::Ling).len() == 1
    })
    .await;
    page.call(
        "t2",
        "text_side",
        json!({"op": "ask", "what": "a fig recipe"}),
    )
    .await;
    w.finish_run(&sid, Agent::Ling, mark).await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(
        w.model.looks().len(),
        2,
        "a look started beside the typed turn"
    );
    let typed = w.model.calls_of(Agent::Ling);
    assert_eq!(typed.len(), 2);
    assert!(
        typed[1].last_user().starts_with(ASKS) && typed[1].last_user().contains("a fig recipe")
    );
    page.end().await;
    w.assert_all_scripted();
}

/// Typed words while a look runs are a person's turn of their own, steered
/// or not: the look never takes them in at its next step (its reply is held
/// for the watch, and may be SILENT); they run alone once it ends.
#[tokio::test]
async fn typed_words_are_never_taken_into_a_look() {
    let looks = vec![tool("Bash", json!({"cmd": "sleep 5"})), text("SILENT")];
    let w = World::start(
        Setup::default()
            .looks(looks)
            .script(Agent::Ling, vec![text("Typed answer.")]),
    )
    .await;
    let sid = w
        .api
        .create_session(json!({"title": "Chat", "project_root": w.work()}))
        .await;
    let page = Page::open(&w, &sid, None, json!({})).await;
    page.call("t1", "text_side", json!({"op": "ask", "what": "is the oven off?"}))
        .await;
    until("a look", async || w.model.looks().len() == 1).await;
    assert_eq!(
        w.api.chat(&sid, &w.work(), "TYPED-WORDS").await["status"],
        "queued"
    );
    // Steer, as the chat offers it: the running turn is told to take it now.
    let mut queued = None;
    until("the typed words queued", async || {
        let items = w
            .events()
            .into_iter()
            .filter_map(|e| e["data"]["items"].as_array().cloned())
            .flatten();
        queued = items
            .filter(|i| i["preview"] == "TYPED-WORDS")
            .find_map(|i| i["id"].as_str().map(str::to_string));
        queued.is_some()
    })
    .await;
    w.api
        .post_with_status("/api/queue/steer", json!({"id": queued}))
        .await;
    until("her answer kept", async || {
        kept(&w, &sid)
            .last()
            .is_some_and(|l| l == "ling: Typed answer.")
    })
    .await;
    let typed = w.model.calls_of(Agent::Ling);
    assert_eq!(typed.len(), 1);
    assert!(
        typed[0].last_user().contains("TYPED-WORDS"),
        "{}",
        typed[0].last_user()
    );
    assert!(
        !typed[0].text().contains(LOOK),
        "the look took the typed words in: {}",
        typed[0].text()
    );
    assert_eq!(
        w.model.looks().len(),
        2,
        "the look went on with its own next step"
    );
    page.end().await;
    w.assert_all_scripted();
}

// ---- a card answered aloud (design-one-agent-many-models § 11.1) ----

/// Stand at `next` until the talk tells that `card` closed.
async fn told_closed(page: &Page<'_>, card: &str) {
    told_event(page, "card_closed", card).await;
}

/// Stand at `next` until the talk tells an event of `kind` about `card`.
async fn told_event(page: &Page<'_>, kind: &str, card: &str) {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let all = page.post("next", json!({"after": 0})).await;
        let events = all["events"].as_array().cloned().unwrap_or_default();
        if events.iter().any(|e| e["kind"] == kind && e["id"] == card) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "never told {kind} of {card}: {all}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// The text side's card answered aloud: refused before the person said a
/// word since it opened; then the choice they said answers it as a tap
/// would, the run goes on, the page is told it closed, and a second answer
/// (or a tap) finds it answered. The same call sent again is answered the
/// same.
#[tokio::test]
async fn a_card_is_answered_aloud_once_they_said_it() {
    let script = vec![
        tool("Write", json!({"path": "notes.md", "content": "figs"})),
        text("Written."),
    ];
    let w = World::start(Setup::default().script(Agent::Ling, script)).await;
    let sid = w
        .api
        .create_session(json!({"title": "Chat", "project_root": w.work()}))
        .await;
    let mark = w.mark();
    w.api.chat(&sid, &w.work(), "Write the notes.").await;
    let crate::support::engine::RunEnd::Asked(card) = w.wait_run(&sid, Agent::Ling, mark).await
    else {
        panic!("not asked")
    };
    let id = format!("card-{}", card["question_id"].as_str().unwrap());
    let choice = card["questions"][0]["options"][0]["label"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(choice.starts_with("grant:at:edit:"), "{card}");
    let page = Page::open(&w, &sid, None, json!({})).await;
    assert!(
        page.opened["instruction"].as_str().unwrap().contains(&id),
        "{}",
        page.opened["instruction"]
    );
    let answer = json!({"op": "answer", "card": id, "choice": choice});
    page.asks("y1", &id, "May I write the notes to that folder?")
        .await;
    // Nobody spoke since she asked: refused once the moment for their line is over.
    let asked = Instant::now();
    let early = page.call("v1", "text_side", answer.clone()).await;
    assert_eq!(early["state"], "refused", "{early}");
    assert!(
        early["result"]
            .as_str()
            .unwrap()
            .contains("not answered it aloud"),
        "{early}"
    );
    assert!(
        asked.elapsed() >= Duration::from_secs(4),
        "{:?}",
        asked.elapsed()
    );
    // Her call comes before their line is kept: it waits for it.
    let mark = w.mark();
    let (taken, _) = tokio::join!(page.call("v2", "text_side", answer.clone()), async {
        tokio::time::sleep(Duration::from_millis(800)).await;
        page.say(&[("y2", "person", "Yes, that folder.")]).await
    });
    assert_eq!(taken["state"], "done", "{taken}");
    assert!(
        w.api.pending(&sid, None).await.is_empty(),
        "the card was taken"
    );
    assert_eq!(
        page.call("v2", "text_side", answer.clone()).await,
        taken,
        "the same call, the same answer"
    );
    told_closed(&page, &id).await;
    let again = page.call("v3", "text_side", answer).await;
    assert!(
        again["result"]
            .as_str()
            .unwrap()
            .contains("already answered"),
        "{again}"
    );
    w.finish_run(&sid, Agent::Ling, mark).await;
    assert_eq!(
        std::fs::read_to_string(std::path::Path::new(&w.work()).join("notes.md")).unwrap(),
        "figs"
    );
    page.end().await;
}

/// A card is answered aloud only once she asked it: shown and never asked,
/// the person's words answer nothing; their words before her line that
/// asked it answer nothing; their words after it do.
#[tokio::test]
async fn a_card_never_asked_aloud_is_not_answered_aloud() {
    let script = vec![
        tool("Write", json!({"path": "notes.md", "content": "figs"})),
        text("Written."),
    ];
    let w = World::start(Setup::default().script(Agent::Ling, script)).await;
    let sid = w
        .api
        .create_session(json!({"title": "Chat", "project_root": w.work()}))
        .await;
    let mark = w.mark();
    w.api.chat(&sid, &w.work(), "Write the notes.").await;
    let crate::support::engine::RunEnd::Asked(card) = w.wait_run(&sid, Agent::Ling, mark).await
    else {
        panic!("not asked")
    };
    let id = format!("card-{}", card["question_id"].as_str().unwrap());
    let choice = card["questions"][0]["options"][0]["label"]
        .as_str()
        .unwrap()
        .to_string();
    let page = Page::open(&w, &sid, None, json!({})).await;
    let answer = json!({"op": "answer", "card": id, "choice": choice});
    // Shown as the talk opened; they speak; she never asked it.
    page.say(&[("y1", "person", "Yes, sure.")]).await;
    let never = page.call("v1", "text_side", answer.clone()).await;
    assert_eq!(never["state"], "refused", "{never}");
    assert!(
        never["result"].as_str().unwrap().contains("not asked them"),
        "{never}"
    );
    // The page is told to ask it again, so her next line is the marked ask.
    told_event(&page, "card_unasked", &id).await;
    // Asked now: their words before it answer nothing.
    page.asks("y2", &id, "May I write the notes to that folder?")
        .await;
    let before = page.call("v2", "text_side", answer.clone()).await;
    assert_eq!(before["state"], "refused", "{before}");
    assert_eq!(w.api.pending(&sid, None).await.len(), 1, "the card stays");
    let mark = w.mark();
    page.say(&[("y3", "person", "Yes, that folder.")]).await;
    let taken = page.call("v3", "text_side", answer).await;
    assert_eq!(taken["state"], "done", "{taken}");
    w.finish_run(&sid, Agent::Ling, mark).await;
    page.end().await;
}

/// One tool call that reaches two folders raises a card for each, one after
/// the other, with the same words. The yes the person said to the first,
/// asked aloud, stands for the next card of that call; a card of another
/// call starts unasked.
#[tokio::test]
async fn a_calls_next_card_takes_the_yes_said_to_its_first() {
    let script = vec![
        tool("Bash", json!({"cmd": "ls ~/out-a; ls ~/out-b"})),
        tool("Bash", json!({"cmd": "ls ~/out-c"})),
        text("Looked."),
    ];
    let w = World::start_with_home(Setup::default().script(Agent::Ling, script), |home| {
        for name in ["out-a", "out-b", "out-c"] {
            std::fs::create_dir_all(home.home().join(name)).unwrap();
        }
    })
    .await;
    let sid = w
        .api
        .create_session(json!({"title": "Chat", "project_root": w.work()}))
        .await;
    let mark = w.mark();
    w.api.chat(&sid, &w.work(), "Look in those folders.").await;
    let crate::support::engine::RunEnd::Asked(first) = w.wait_run(&sid, Agent::Ling, mark).await
    else {
        panic!("not asked")
    };
    let first_id = format!("card-{}", first["question_id"].as_str().unwrap());
    let page = Page::open(&w, &sid, None, json!({})).await;
    page.asks("y0", &first_id, "May I look in the first folder?")
        .await;
    page.say(&[("y1", "person", "Yes, look.")]).await;
    let choice = |card: &Value| {
        card["questions"][0]["options"][0]["label"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let taken = page
        .call(
            "v1",
            "text_side",
            json!({"op": "answer", "card": first_id, "choice": choice(&first)}),
        )
        .await;
    assert_eq!(taken["state"], "done", "{taken}");
    // The same call reaches its second folder: a new card, shown to the voice.
    let second = next_card(&w, &sid, &first).await;
    let second_id = format!("card-{}", second["question_id"].as_str().unwrap());
    state_items(&page, |items| {
        items.iter().any(|i| i["id"] == second_id.as_str())
    })
    .await;
    let again = page
        .call(
            "v2",
            "text_side",
            json!({"op": "answer", "card": second_id, "choice": choice(&second)}),
        )
        .await;
    assert_eq!(again["state"], "done", "no new ask, no new words: {again}");
    // Another call's card starts unasked.
    let third = next_card(&w, &sid, &second).await;
    let third_id = format!("card-{}", third["question_id"].as_str().unwrap());
    state_items(&page, |items| {
        items.iter().any(|i| i["id"] == third_id.as_str())
    })
    .await;
    let other = page
        .call(
            "v3",
            "text_side",
            json!({"op": "answer", "card": third_id, "choice": choice(&third)}),
        )
        .await;
    assert_eq!(other["state"], "refused", "{other}");
    assert!(
        other["result"].as_str().unwrap().contains("not asked them"),
        "{other}"
    );
    w.api.answer(&third, &choice(&third)).await;
    w.finish_run(&sid, Agent::Ling, mark).await;
    page.end().await;
}

/// The card on the screen once `old` is gone.
async fn next_card(w: &World, sid: &str, old: &Value) -> Value {
    loop {
        let card = card_in(w, sid).await;
        if card["question_id"] != old["question_id"] {
            return card;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// A page that opens again (a reconnect) never asks again a question that
/// was heard: their words in the new talk answer the card she asked in the
/// talk before.
#[tokio::test]
async fn a_card_asked_before_a_reconnect_is_answered_after_it() {
    let script = vec![
        tool("Write", json!({"path": "notes.md", "content": "figs"})),
        text("Written."),
    ];
    let w = World::start(Setup::default().script(Agent::Ling, script)).await;
    let sid = w
        .api
        .create_session(json!({"title": "Chat", "project_root": w.work()}))
        .await;
    let mark = w.mark();
    w.api.chat(&sid, &w.work(), "Write the notes.").await;
    let crate::support::engine::RunEnd::Asked(card) = w.wait_run(&sid, Agent::Ling, mark).await
    else {
        panic!("not asked")
    };
    let id = format!("card-{}", card["question_id"].as_str().unwrap());
    let choice = card["questions"][0]["options"][0]["label"]
        .as_str()
        .unwrap()
        .to_string();
    let first = Page::open(&w, &sid, None, json!({})).await;
    first
        .asks("y1", &id, "May I write the notes to that folder?")
        .await;
    let second = Page::open(&w, &sid, None, json!({})).await;
    assert_ne!(first.talk(), second.talk());
    let mark = w.mark();
    second.say(&[("y2", "person", "Yes, that folder.")]).await;
    let taken = second
        .call(
            "v1",
            "text_side",
            json!({"op": "answer", "card": id, "choice": choice}),
        )
        .await;
    assert_eq!(taken["state"], "done", "{taken}");
    w.finish_run(&sid, Agent::Ling, mark).await;
    second.end().await;
}

/// "Yes, allow it" names no choice: she is told what a plain yes allows, and
/// it opens the narrowest folder the card offers, nothing wider.
#[tokio::test]
async fn a_plain_yes_allows_the_narrowest_choice() {
    let script = vec![
        tool("Write", json!({"path": "deep/er/notes.md", "content": "figs"})),
        text("Written."),
    ];
    let w = World::start(Setup::default().script(Agent::Ling, script)).await;
    let sid = w
        .api
        .create_session(json!({"title": "Chat", "project_root": w.work()}))
        .await;
    std::fs::create_dir_all(std::path::Path::new(&w.work()).join("deep/er")).unwrap();
    let mark = w.mark();
    w.api.chat(&sid, &w.work(), "Write the notes.").await;
    let crate::support::engine::RunEnd::Asked(card) = w.wait_run(&sid, Agent::Ling, mark).await
    else {
        panic!("not asked")
    };
    let id = format!("card-{}", card["question_id"].as_str().unwrap());
    let page = Page::open(&w, &sid, None, json!({})).await;
    let told = page.opened["instruction"].as_str().unwrap();
    assert!(told.contains("A plain yes: choice \"yes\", which allows only this:"), "{told}");
    page.asks("y0", &id, "May I write in that folder?").await;
    page.say(&[("y1", "person", "Yes, allow it.")]).await;
    let mark = w.mark();
    let answer = json!({"op": "answer", "card": id, "choice": "yes"});
    let done = page.call("v1", "text_side", answer).await;
    assert_eq!(done["state"], "done", "{done}");
    w.finish_run(&sid, Agent::Ling, mark).await;
    page.end().await;
    // The folder of that one file is open for writing, and nothing above it.
    let file = w.home.linggen_home().join("sessions").join(&sid).join("permission.json");
    let kept: Value = serde_json::from_str(&std::fs::read_to_string(file).unwrap()).unwrap();
    let edits: Vec<&str> = kept["path_modes"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|grant| grant["mode"] == "edit")
        .map(|grant| grant["path"].as_str().unwrap())
        .collect();
    assert!(matches!(edits[..], [only] if only.ends_with("/work/deep/er")), "{kept}");
}

/// An allow at admin (here, removing a folder) is a tap only: said aloud,
/// it is refused with why, and the card stays; a Deny said aloud is taken.
#[tokio::test]
async fn a_tap_only_allow_is_never_answered_aloud() {
    let script = vec![
        tool("Bash", json!({"cmd": "rm -rf there"})),
        text("Left as it is."),
    ];
    let w = World::start(Setup::default().script(Agent::Ling, script)).await;
    // In the default workspace: no coding session, where `rm` in its own
    // folder needs edit only (permission-spec § Coding sessions).
    let sid = w.api.create_session(json!({"title": "Chat"})).await;
    let mark = w.mark();
    w.api.chat(&sid, "", "Remove the old folder.").await;
    let crate::support::engine::RunEnd::Asked(card) = w.wait_run(&sid, Agent::Ling, mark).await
    else {
        panic!("not asked")
    };
    let id = format!("card-{}", card["question_id"].as_str().unwrap());
    let page = Page::open(&w, &sid, None, json!({})).await;
    page.asks("y0", &id, "May I remove the old folder?").await;
    page.say(&[("y1", "person", "Yes, remove it.")]).await;
    let grant = card["questions"][0]["options"][0]["label"]
        .as_str()
        .unwrap();
    assert!(grant.starts_with("grant:at:admin:"), "{card}");
    // Named, or a plain yes: neither opens it.
    for (call, choice) in [("v1", grant), ("v1b", "yes")] {
        let answer = json!({"op": "answer", "card": id, "choice": choice});
        let allow = page.call(call, "text_side", answer).await;
        assert_eq!(allow["state"], "refused", "{allow}");
        let why = allow["result"].as_str().unwrap();
        assert!(why.contains("a tap on the screen"), "{allow}");
    }
    assert_eq!(w.api.pending(&sid, None).await.len(), 1, "the card stays");
    let mark = w.mark();
    let deny = page
        .call(
            "v2",
            "text_side",
            json!({"op": "answer", "card": id, "choice": "Deny"}),
        )
        .await;
    assert_eq!(deny["state"], "done", "{deny}");
    w.finish_run(&sid, Agent::Ling, mark).await;
    page.end().await;
}

/// A tap and a spoken answer to one card: the first wins. Tapped first, the
/// voice is told it closed and her answer finds it answered.
#[tokio::test]
async fn a_tap_and_a_spoken_answer_the_first_wins() {
    let script = vec![
        tool("Write", json!({"path": "notes.md", "content": "figs"})),
        text("Written."),
    ];
    let w = World::start(Setup::default().script(Agent::Ling, script)).await;
    let sid = w
        .api
        .create_session(json!({"title": "Chat", "project_root": w.work()}))
        .await;
    let mark = w.mark();
    w.api.chat(&sid, &w.work(), "Write the notes.").await;
    let crate::support::engine::RunEnd::Asked(card) = w.wait_run(&sid, Agent::Ling, mark).await
    else {
        panic!("not asked")
    };
    let id = format!("card-{}", card["question_id"].as_str().unwrap());
    let page = Page::open(&w, &sid, None, json!({})).await;
    page.asks("y0", &id, "May I write the notes?").await;
    page.say(&[("y1", "person", "Deny it.")]).await;
    let mark = w.mark();
    w.api.answer(&card, "grant:at").await;
    told_closed(&page, &id).await;
    let late = page
        .call(
            "v1",
            "text_side",
            json!({"op": "answer", "card": id, "choice": "Deny"}),
        )
        .await;
    assert_eq!(late["state"], "refused", "{late}");
    assert!(
        late["result"]
            .as_str()
            .unwrap()
            .contains("already answered"),
        "{late}"
    );
    w.finish_run(&sid, Agent::Ling, mark).await;
    assert!(
        std::path::Path::new(&w.work()).join("notes.md").exists(),
        "the tap's answer stood"
    );
    page.end().await;
}

/// A card a look raises (the text side at work on the voice's ask) reaches
/// the voice as a Question with its card and choices; answered aloud, the
/// look goes on and its result is told for the ask.
#[tokio::test]
async fn a_looks_card_is_asked_aloud_and_answered_aloud() {
    let looks = vec![
        tool("Write", json!({"path": "notes.md", "content": "figs"})),
        tool(
            "tell_voice",
            json!({"kind": "found", "for": "a0", "text": "the notes are written"}),
        ),
        text("SILENT"),
    ];
    let w = World::start(Setup::default().looks(looks)).await;
    let sid = w
        .api
        .create_session(json!({"title": "Chat", "project_root": w.work()}))
        .await;
    let page = Page::open(&w, &sid, None, json!({})).await;
    let taken = page
        .call(
            "a1",
            "text_side",
            json!({"op": "ask", "what": "write my notes"}),
        )
        .await;
    assert_eq!(taken["state"], "done", "{taken}");
    let card = card_in(&w, &sid).await;
    let id = format!("card-{}", card["question_id"].as_str().unwrap());
    let items = state_items(&page, |items| items.iter().any(|i| i["id"] == id.as_str())).await;
    let question = items.iter().find(|i| i["id"] == id.as_str()).unwrap();
    assert_eq!(
        (question["section"].as_str(), question["weight"].as_str()),
        (Some("question"), Some("tell")),
        "{question}"
    );
    let choice = card["questions"][0]["options"][0]["label"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(
        question["text"]
            .as_str()
            .unwrap()
            .contains(&format!("\"{choice}\"")),
        "{question}"
    );
    page.asks("y1", &id, "May I write your notes there?").await;
    page.say(&[("y2", "person", "Yes, go ahead.")]).await;
    let answered = page
        .call(
            "v1",
            "text_side",
            json!({"op": "answer", "card": id, "choice": choice}),
        )
        .await;
    assert_eq!(answered["state"], "done", "{answered}");
    let told = state_items(&page, |items| {
        items.iter().any(|i| {
            i["text"]
                .as_str()
                .is_some_and(|t| t.contains("the notes are written"))
        })
    })
    .await;
    let found = told
        .iter()
        .find(|i| {
            i["text"]
                .as_str()
                .is_some_and(|t| t.contains("the notes are written"))
        })
        .unwrap();
    assert_eq!(found["weight"], "tell", "{found}");
    assert_eq!(
        std::fs::read_to_string(std::path::Path::new(&w.work()).join("notes.md")).unwrap(),
        "figs"
    );
    page.end().await;
}

/// The talk's run, read off the first event the page's session carries a run
/// on. The event can land just after `Page::open` returns, so wait for it.
async fn talk_run_on_page(w: &World, sid: &str) -> String {
    let start = std::time::Instant::now();
    while start.elapsed() < std::time::Duration::from_secs(20) {
        let found = w.events().iter().find_map(|e| {
            (e["session_id"] == sid)
                .then(|| e["run_id"].as_str().map(str::to_string))
                .flatten()
        });
        if let Some(run) = found {
            return run;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("the talk's run on the page never came");
}

/// The page's state of `sid` at the page of `app` (none: home): what it is
/// told of the session, its runs and whether a talk may be held there
/// (`takes_talk`).
async fn session_state(w: &World, sid: &str, app: Option<&str>) -> Value {
    let mut peer = Peer::connect(&w.engine.base_url(), None).await;
    peer.send(json!({"type": "set_view_context", "view": "main", "session_id": sid, "project_root": w.work(), "skill": app}));
    let pushed = peer
        .message(|msg| msg["kind"] == "page_state" && msg["data"]["session_id"] == sid)
        .await;
    pushed["data"].clone()
}

/// Send `words` in `sid`, said aloud (the page's writer marks them `heard`)
/// or typed; while Ling's turn runs, whether the page is told its run is
/// listened to (`aloud`, before its first word); then wait for it to end.
async fn line_listened_to(
    w: &World,
    sid: &str,
    words: &str,
    heard: bool,
    unheard: Option<&str>,
) -> bool {
    let mark = w.mark();
    let line = json!({"session_id": sid, "project_root": w.work(), "message": words, "heard": heard, "unheard": unheard});
    let sent = w.api.post("/api/chat", line).await;
    assert_eq!(sent["agent_id"], "ling", "routed elsewhere: {sent}");
    let mut run = Value::Null;
    until("the turn's run on the page", async || {
        let runs = session_state(w, sid, None).await["agent_runs"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        run = runs
            .into_iter()
            .find(|r| r["status"] == "running" && r["parent_run_id"].is_null())
            .unwrap_or_default();
        !run.is_null()
    })
    .await;
    w.finish_run(sid, Agent::Ling, mark).await;
    run["aloud"] == true
}

/// The note a turn the person listens to is given (`prompts/voice.toml` `[aloud]`).
const ALOUD_NOTE: &str = "They said this aloud and are listening.";

/// Ling ends a talk by `hang_up`, in both modes, where its page said it ends
/// one so: the engine only says the call is taken, and the talk stays open
/// for her goodbye. Elsewhere, and with no talk open, the call is refused.
#[tokio::test]
async fn she_hangs_up_where_the_page_ends_the_talk() {
    let hangs = || tool("hang_up", json!({}));
    let replies = vec![hangs(), slow(text("Good night.")), hangs(), slow(text("None is open."))];
    let w = World::start(Setup::default().script(Agent::Ling, replies)).await;
    let sid = w
        .api
        .create_session(json!({"title": "Chat", "project_root": w.work()}))
        .await;
    let holds = |page: &Page<'_>| {
        let tools = page.opened["tools"].as_array().unwrap();
        tools.iter().any(|t| t["name"] == "hang_up")
    };

    let older = Page::open(&w, &sid, None, json!({})).await;
    assert!(!holds(&older), "{}", older.opened["tools"]);
    assert_ne!(older.call("c0", "hang_up", json!({})).await["state"], "done");
    older.end().await;

    let voice = Page::open(&w, &sid, None, json!({"hangs_up": true})).await;
    assert!(holds(&voice), "{}", voice.opened["tools"]);
    let taken = voice.call("c1", "hang_up", json!({})).await;
    assert_eq!(taken["state"], "done", "{taken}");
    assert!(taken["result"].as_str().unwrap().contains("one short goodbye"), "{taken}");
    let still = voice.post("next", json!({"after": 0})).await;
    assert!(still.get("ended").is_none(), "the page ends it: {still}");
    voice.end().await;

    let work = Page::open(&w, &sid, None, json!({"mode": "cascade", "hangs_up": true})).await;
    line_listened_to(&w, &sid, "Good night, Ling.", true, None).await;
    assert_eq!(work.post("end", json!({})).await["state"], "ended");
    line_listened_to(&w, &sid, "Hang up.", false, None).await;
    let answers: Vec<(bool, String)> = w
        .raw_rows(&sid)
        .iter()
        .filter_map(|r| {
            let said = r["content"].as_str()?.strip_prefix("Tool hang_up: ")?;
            Some((r["failed"] == true, said.to_string()))
        })
        .collect();
    let [.., (work_failed, _), (none_failed, none)] = &answers[..] else {
        panic!("{answers:?}");
    };
    assert_eq!((*work_failed, *none_failed), (false, true), "{answers:?}");
    assert!(none.contains("no talk is open"), "{answers:?}");
}

/// A cascade talk (工作模式) holds the session's floor and nothing else: no
/// voice, so the voice's doors refuse it; a line said aloud is an ordinary
/// turn of the session's model, told in a note of its own that they listen
/// (with what their voice cut off), and its run is marked for the page to
/// read aloud; a typed line beside it is answered as ever. Ended, nothing is
/// listened to.
#[tokio::test]
async fn a_cascade_talk_answers_its_lines_said_aloud_for_the_ear() {
    let nobody = json!({"kind": "found", "text": "No voice hears this."});
    let replies = vec![
        tool("tell_voice", nobody),
        slow(text("Fixing it now.")),
        slow(text("Typed reply.")),
        text("After."),
    ];
    let w = World::start(Setup::default().script(Agent::Ling, replies)).await;
    let sid = w
        .api
        .create_session(json!({"title": "Chat", "project_root": w.work()}))
        .await;
    let state = session_state(&w, &sid, None).await;
    // A chat in a project folder codes, so its talk starts as cascade.
    assert_eq!(
        state["takes_talk"],
        json!({"default": "cascade", "allowed": ["realtime", "cascade"]}),
        "{state}"
    );

    let page = Page::open(&w, &sid, None, json!({"mode": "cascade"})).await;
    assert_eq!(page.opened["mode"], "cascade", "{}", page.opened);
    assert!(
        page.opened.get("instruction").is_none(),
        "no voice is told anything: {}",
        page.opened
    );
    for (door, body) in [
        ("call", json!({"id": "c1", "name": "Look", "args": {}})),
        ("rows", json!({"rows": []})),
    ] {
        let mut body = body;
        body["session_id"] = json!(sid);
        body["talk"] = json!(page.talk());
        let (status, refused) = w
            .api
            .post_with_status(&format!("/api/live/{door}"), body)
            .await;
        assert_eq!(
            (status, &refused["error"]),
            (409, &json!("mode_not_here")),
            "{door}"
        );
    }
    // The page stands at `next`; nothing is told of a talk with no voice.
    assert_eq!(
        page.post("next", json!({"after": 0})).await["events"],
        json!([])
    );

    assert!(
        line_listened_to(
            &w,
            &sid,
            "Fix the failing test.",
            true,
            Some("and the build is green")
        )
        .await
    );
    assert!(!line_listened_to(&w, &sid, "And this one typed.", false, None).await);
    let calls = w.model.calls_of(Agent::Ling);
    let note = told_aloud(&calls[0])
        .unwrap_or_else(|| panic!("no aloud note: {}", calls[0].body["messages"]));
    assert!(
        note.contains("They did not hear: \"and the build is green\""),
        "{note}"
    );
    let system = calls[0].body["messages"][0]["content"].to_string();
    assert!(
        !system.contains(ALOUD_NOTE),
        "the note is the turn's, never the system prompt's"
    );
    assert!(
        told_aloud(&calls[1]).is_some(),
        "told on at the turn's next step"
    );
    assert_eq!(
        told_aloud(&calls[2]),
        None,
        "a typed line is not listened to"
    );
    // No voice holds the talk: her text side tells none.
    let told: Vec<(bool, String)> = w
        .raw_rows(&sid)
        .iter()
        .filter_map(|r| {
            Some((
                r["failed"] == true,
                r["content"]
                    .as_str()?
                    .strip_prefix("Tool tell_voice: ")?
                    .to_string(),
            ))
        })
        .collect();
    assert!(
        told.len() == 1 && told[0].0 && told[0].1.contains("no talk is open"),
        "{told:?}"
    );

    assert_eq!(page.post("end", json!({})).await["state"], "ended");
    w.turn(&sid, &w.work(), "Said after the talk.", Agent::Ling)
        .await;
    let last = w.model.calls_of(Agent::Ling).pop().unwrap();
    assert_eq!(told_aloud(&last), None, "no talk, no listener");
}

/// The aloud note a call's turn was given: the message just before its
/// person's line (`prompt::insert_before_turn`).
fn told_aloud(call: &Call) -> Option<String> {
    let messages = call.body["messages"].as_array()?;
    let line = messages.iter().rposition(|m| m["role"] == "user")?;
    let before = messages.get(line.checked_sub(1)?)?["content"]
        .as_str()?
        .to_string();
    before.contains(ALOUD_NOTE).then_some(before)
}

/// A switch is an open in the other mode: the realtime talk ends as opened
/// again, the cascade one holds the floor, and the pick sticks for the
/// session. A person holds one talk: a talk opened in another of their
/// sessions ends this one.
#[tokio::test]
async fn a_switch_is_an_open_and_a_person_holds_one_talk() {
    let w = World::start(Setup::default()).await;
    let sid = w
        .api
        .create_session(json!({"title": "Chat", "project_root": w.work()}))
        .await;
    let voice = Page::open(&w, &sid, None, json!({})).await;
    assert_eq!(voice.opened["mode"], "realtime");
    let work = Page::open(&w, &sid, None, json!({"mode": "cascade"})).await;
    assert_eq!(voice.ended().await, "opened_again");
    assert_eq!(
        session_state(&w, &sid, None).await["takes_talk"]["default"],
        "cascade",
        "the switch sticks"
    );

    let other = w
        .api
        .create_session(json!({"title": "Other", "project_root": w.work()}))
        .await;
    let elsewhere = Page::open(&w, &other, None, json!({"mode": "cascade"})).await;
    assert_eq!(work.ended().await, "opened_again", "one talk per person");
    let (status, refused) = try_open(&w, &other, None, json!({"mode": "telepathy"})).await;
    assert_eq!((status, &refused["error"]), (400, &json!("bad_request")));
    assert_eq!(elsewhere.post("end", json!({})).await["state"], "ended");
}

/// A place takes the modes its app declares (`live.modes`), and a coding
/// session's talk (a chat in a project folder) starts in cascade.
#[tokio::test]
async fn a_place_takes_the_modes_its_app_declares_and_code_starts_in_cascade() {
    let w = World::start(Setup::default()).await;
    install_app_with(
        &w,
        "lessons",
        "A lesson.",
        "live:\n  modes: [realtime]\n",
        &action("Look", "read", false, "echo looked"),
    )
    .await;
    let sid = w
        .api
        .create_session(json!({"title": "Lesson", "skill": "lessons"}))
        .await;
    let (status, refused) = try_open(&w, &sid, Some("lessons"), json!({"mode": "cascade"})).await;
    assert_eq!((status, &refused["error"]), (409, &json!("mode_not_here")));
    // The page is told what the door says.
    let at_the_app = session_state(&w, &sid, Some("lessons")).await;
    assert_eq!(
        at_the_app["takes_talk"],
        json!({"default": "realtime", "allowed": ["realtime"]}),
        "{at_the_app}"
    );

    let code = w
        .api
        .create_session(json!({"title": "Code", "project_root": w.work()}))
        .await;
    assert_eq!(
        session_state(&w, &code, None).await["takes_talk"]["default"],
        "cascade"
    );
    // Its realtime voice is told the project her text side works in.
    let voice = Page::open(&w, &code, None, json!({"mode": "realtime"})).await;
    let project = std::path::Path::new(&w.work())
        .file_name()
        .unwrap()
        .to_string_lossy()
        .to_string();
    let said = voice.opened["instruction"].as_str().unwrap();
    assert!(
        said.contains(&format!(
            "This is a coding session, on the project {project}."
        )),
        "{said}"
    );
    assert_eq!(voice.post("end", json!({})).await["state"], "ended");
    // A chat in no project of its own (the default workspace) is none.
    let plain = w.api.create_session(json!({"title": "Plain"})).await;
    let chat = Page::open(&w, &plain, None, json!({})).await;
    assert!(!chat.opened["instruction"]
        .as_str()
        .unwrap()
        .contains("This is a coding session"));
}
