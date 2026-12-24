use super::*;

/// A row of the session as its writers keep it.
fn row(from: &str, to: &str, content: &str, side: Side) -> ChatMsg {
    ChatMsg {
        agent_id: "ling".into(),
        from_id: from.into(),
        to_id: to.into(),
        content: content.into(),
        timestamp: 0,
        is_observation: false,
        client_id: None,
        failed: false,
        via: None,
        via_note: None,
        images: Vec::new(),
        run_id: None,
        place: None,
        heard: false,
        side: side.on_row(),
        offers: Vec::new(),
        card: None,
    }
}

/// A call and its result, as the engine keeps them.
fn call(side: Side, tool: &str, args: Value, result: &str, failed: bool) -> [ChatMsg; 2] {
    let asked = json!({"type": "tool", "tool": tool, "args": args}).to_string();
    let call = ChatMsg {
        is_observation: true,
        ..row("ling", "user", &asked, side)
    };
    let answer = ChatMsg {
        is_observation: true,
        failed,
        ..row("system", "ling", &format!("Tool {tool}: {result}"), side)
    };
    [call, answer]
}

fn quiet() -> Live {
    Live {
        text_turn_runs: false,
        tasks: Vec::new(),
        cards: Vec::new(),
        app_writes: HashSet::new(),
        served: Served::default(),
    }
}

fn of(view: &TalkView, section: Section) -> Vec<&Item> {
    view.items()
        .into_iter()
        .filter(|item| item.section == section)
        .collect()
}

/// "Noted" only when it was: a memory the text side kept is a quiet Did, one
/// it could not keep a failed Did; the voice's own call is no Did of the text
/// side's, and a call still running is none yet.
#[test]
fn a_did_is_a_result_row_that_says_so() {
    let add = |content: &str| json!({"content": content});
    let rows: Vec<ChatMsg> = [
        call(
            Side::Text,
            "mcp__memory__memory_add",
            add("works as a nurse"),
            "kept",
            false,
        ),
        call(
            Side::Text,
            "mcp__memory__memory_add",
            add("moves to Toronto"),
            "the model is not loaded",
            true,
        ),
        call(
            Side::Voice,
            "mcp__memory__memory_add",
            add("spoken"),
            "kept",
            false,
        ),
    ]
    .concat()
    .into_iter()
    .chain([call(Side::Text, "Write", json!({"path": "notes.md"}), "", false)[0].clone()])
    .collect();
    let view = build(&rows, 10, &quiet());
    let did: Vec<(&str, &str, Weight)> = of(&view, Section::Did)
        .iter()
        .map(|i| (i.id.as_str(), i.text.as_str(), i.section.weight(i)))
        .collect();
    assert_eq!(
        did,
        [
            (
                "d12",
                "could not keep in memory: \"moves to Toronto\"",
                Weight::Quiet
            ),
            ("d10", "kept in memory: \"works as a nurse\"", Weight::Quiet),
        ]
    );
}

/// An ask is open until a `tell_voice` answers it or the voice drops it;
/// what answers it is told, and names it. A `tell_voice` refused (no talk
/// was open) tells nothing.
#[test]
fn an_ask_is_answered_by_what_names_it() {
    let ask = |what: &str, id: &str| json!({"op": "ask", "what": what, "asked": id});
    let tell =
        |kind: &str, text: &str, of: Option<&str>| json!({"kind": kind, "text": text, "for": of});
    let rows = [
        call(
            Side::Voice,
            TEXT_SIDE,
            ask("a Spanish podcast", "a0"),
            "taken a0",
            false,
        ),
        call(
            Side::Voice,
            TEXT_SIDE,
            ask("the weather", "a2"),
            "taken a2",
            false,
        ),
        call(
            Side::Voice,
            TEXT_SIDE,
            ask("a recipe", "a4"),
            "taken a4",
            false,
        ),
        call(
            Side::Voice,
            TEXT_SIDE,
            json!({"op": "drop", "id": "a4"}),
            "dropped",
            false,
        ),
        call(
            Side::Text,
            TELL_VOICE,
            tell("found", "Coffee Break Spanish", Some("a0")),
            "told",
            false,
        ),
        call(
            Side::Text,
            TELL_VOICE,
            tell("correct", "The exam is in May.", None),
            "told",
            false,
        ),
        call(
            Side::Text,
            TELL_VOICE,
            tell("found", "never heard", None),
            "no talk is open",
            true,
        ),
    ]
    .concat();
    let view = build(&rows, 0, &quiet());
    let asked: Vec<(&str, bool)> = of(&view, Section::Asked)
        .iter()
        .map(|i| (i.id.as_str(), i.open))
        .collect();
    assert_eq!(asked, [("a2", true), ("a4", false), ("a0", false)]);
    assert!(view.asked_is_open("a2") && !view.asked_is_open("a0") && !view.asked_is_open("a4"));
    let found = of(&view, Section::Found);
    assert_eq!(found.len(), 1);
    assert_eq!(
        found[0].text,
        "for your ask a0 (\"a Spanish podcast\"): Coffee Break Spanish"
    );
    assert_eq!(
        (
            found[0].answers.as_deref(),
            found[0].section.weight(found[0])
        ),
        (Some("a0"), Weight::Tell)
    );
    let correction = of(&view, Section::Correction);
    assert_eq!(
        correction[0].text,
        "The exam is in May. Correct it in your own words."
    );
    // Pushed: what reaches a voice unasked, once each, with the marker.
    let pushed = view.untold(&HashSet::new());
    let ids: Vec<&str> = pushed.iter().map(|(id, _)| id.as_str()).collect();
    assert_eq!(ids, ["c10", "f8"]);
    assert_eq!(pushed[1].1["weight"], "tell");
    assert!(pushed[1].1["text"]
        .as_str()
        .unwrap()
        .starts_with("[your text side] for your ask a0"));
    assert!(view
        .untold(&ids.iter().map(|id| id.to_string()).collect())
        .is_empty());
}

/// An ask is answered by a Did of the run that serves it, else by that run's
/// end: told either way, and the ask closed. A Did of another run answers
/// nothing; an ask whose run still runs stays open.
#[test]
fn an_ask_is_answered_by_its_runs_did_or_its_end() {
    let ask = |what: &str, id: &str, op: &str| json!({"op": op, "what": what, "asked": id});
    let by = |run: &str, rows: [ChatMsg; 2]| rows.map(|row| ChatMsg { run_id: Some(run.into()), ..row });
    let rows = [
        call(Side::Voice, TEXT_SIDE, ask("I am a nurse", "a0", "remember"), "taken a0", false),
        call(Side::Voice, TEXT_SIDE, ask("a podcast", "a2", "ask"), "taken a2", false),
        call(Side::Voice, TEXT_SIDE, ask("the weather", "a4", "ask"), "taken a4", false),
        call(Side::Voice, TEXT_SIDE, ask("a recipe", "a6", "ask"), "taken a6", false),
        by("r-other", call(Side::Text, "mcp__memory__memory_add", json!({"content": "likes figs"}), "kept", false)),
        by("r-look", call(Side::Text, "mcp__memory__memory_add", json!({"content": "works as a nurse"}), "kept", false)),
    ]
    .concat();
    let served = |run: Option<&str>, over: Option<bool>| (run.map(str::to_string), over);
    let live = Live {
        served: Served {
            asks: [
                ("a0".to_string(), served(Some("r-look"), None)),
                ("a2".to_string(), served(Some("r-done"), Some(false))),
                ("a4".to_string(), served(Some("r-fail"), Some(true))),
                ("a6".to_string(), served(None, None)),
            ]
            .into(),
            looking: Some(vec!["a0".to_string()]),
        },
        text_turn_runs: true,
        ..quiet()
    };
    let view = build(&rows, 0, &live);
    let asked: Vec<(&str, bool)> = of(&view, Section::Asked).iter().map(|i| (i.id.as_str(), i.open)).collect();
    assert_eq!(asked, [("a6", true), ("a4", false), ("a2", false), ("a0", false)]);
    let did: Vec<(&str, Option<&str>, Weight)> =
        of(&view, Section::Did).iter().map(|i| (i.text.as_str(), i.answers.as_deref(), i.section.weight(i))).collect();
    assert_eq!(
        did,
        [
            ("done with your ask a2 (\"a podcast\"); anything to show is in the chat", Some("a2"), Weight::Tell),
            ("could not finish your ask a4 (\"the weather\")", Some("a4"), Weight::Tell),
            ("kept in memory: \"works as a nurse\"", Some("a0"), Weight::Quiet),
            ("kept in memory: \"likes figs\"", None, Weight::Quiet),
        ]
    );
    // The look runs for her ask: that is what it is doing.
    let doing: Vec<&str> = of(&view, Section::Doing).iter().map(|i| i.text.as_str()).collect();
    assert_eq!(doing, ["working on your ask a0"]);
    // A look for no ask is no work to tell.
    let looking = Live { served: Served { looking: Some(Vec::new()), ..Default::default() }, text_turn_runs: true, ..quiet() };
    assert!(of(&build(&rows, 0, &looking), Section::Doing).is_empty());
}

/// An ask whose look handed the work to a background task is not told done
/// when the look ends: it goes on in that task, whose end tells it. A task
/// that ran before the ask is not it, nor one another run started.
#[test]
fn an_ask_handed_to_a_background_task_is_not_told_done() {
    let asked = call(Side::Voice, TEXT_SIDE, json!({"op": "ask", "what": "fix the test", "asked": "a0"}), "taken a0", false)
        .map(|row| ChatMsg { timestamp: 100, ..row });
    let task = |started_at: u64, run: &str| BackgroundTask {
        id: "t1".into(),
        owner_agent: None,
        child_owner: false,
        kind: "shell".into(),
        title: "cargo test".into(),
        status: "running".into(),
        started_at,
        ended_at: None,
        activity: None,
        summary: None,
        output_file: None,
        subagent_id: None,
        place: None,
        run: Some(run.into()),
    };
    let live = |started_at: u64, run: &str| Live {
        tasks: vec![task(started_at, run)],
        served: Served { asks: [("a0".to_string(), (Some("r-look".to_string()), Some(false)))].into(), looking: None },
        ..quiet()
    };
    let told = |started_at: u64, run: &str| of(&build(&asked, 0, &live(started_at, run)), Section::Did)[0].text.clone();
    let done = "done with your ask a0 (\"fix the test\"); anything to show is in the chat";
    assert_eq!(told(100_500, "r-look"), "your ask a0 (\"fix the test\") goes on in a background task (cargo test); its result is told when it ends");
    assert_eq!(told(99_000, "r-look"), done);
    assert_eq!(told(100_500, "r-typed"), done, "another run's task");
}

/// A Did of a run serving one open ask answers it; of a run serving
/// several it answers none of them: each closes by a `tell_voice` naming
/// it, or by the run's end.
#[test]
fn a_did_answers_an_ask_only_when_it_is_the_runs_one_open_ask() {
    let ask = |what: &str, id: &str| call(Side::Voice, TEXT_SIDE, json!({"op": "ask", "what": what, "asked": id}), &format!("taken {id}"), false);
    let by = |run: &str, rows: [ChatMsg; 2]| rows.map(|row| ChatMsg { run_id: Some(run.into()), ..row });
    let keep = |what: &str| by("r-look", call(Side::Text, "mcp__memory__memory_add", json!({"content": what}), "kept", false));
    let rows = [
        ask("I am a nurse", "a0"),
        keep("works as a nurse"),
        ask("a podcast", "a4"),
        ask("the weather", "a6"),
        keep("likes podcasts"),
        by("r-look", call(Side::Text, TELL_VOICE, json!({"kind": "found", "text": "sunny", "for": "a6"}), "told", false)),
        keep("checks the weather"),
    ]
    .concat();
    let open = |id: &str| (id.to_string(), (Some("r-look".to_string()), None));
    let live = Live { served: Served { asks: [open("a0"), open("a4"), open("a6")].into(), looking: None }, ..quiet() };
    let view = build(&rows, 0, &live);
    let did: Vec<(&str, Option<&str>)> = of(&view, Section::Did).iter().map(|i| (i.text.as_str(), i.answers.as_deref())).collect();
    assert_eq!(
        did,
        [
            ("kept in memory: \"checks the weather\"", Some("a4")),
            ("kept in memory: \"likes podcasts\"", None),
            ("kept in memory: \"works as a nurse\"", Some("a0")),
        ]
    );
}

/// Live facts: the running turn (what was typed, its newest call), its tasks,
/// and the cards that are not the voice's own call's.
#[test]
fn doing_and_questions_are_what_runs_now() {
    let mut rows = vec![row("user", "ling", "run the tests", Side::Text)];
    rows.push(call(Side::Text, "Bash", json!({"cmd": "cargo test"}), "", false)[0].clone());
    let task = |id: &str| BackgroundTask {
        id: id.into(),
        owner_agent: None,
        child_owner: false,
        kind: "shell".into(),
        title: format!("job {id}"),
        status: "running".into(),
        started_at: 0,
        ended_at: None,
        activity: None,
        summary: None,
        output_file: None,
        subagent_id: None,
        place: None,
        run: None,
    };
    let card = |id: &str, voice: bool| OpenCard {
        id: id.into(),
        question: Some(crate::engine::permission::build_outward_question(&format!("May I {id}?"), &crate::engine::permission::PermissionMode::Edit, "/p")),
        asks: format!("May I {id}?"),
        voice,
        call: None,
    };
    let live = Live {
        text_turn_runs: true,
        tasks: ["1", "2", "3", "4"].map(task).to_vec(),
        cards: vec![card("change notes.md", false), card("burn it", true)],
        app_writes: HashSet::new(),
        served: Served::default(),
    };
    let view = build(&rows, 40, &live);
    let doing: Vec<&str> = of(&view, Section::Doing)
        .iter()
        .map(|i| i.text.as_str())
        .collect();
    assert_eq!(doing.len(), 4, "one turn and three tasks: {doing:?}");
    assert!(
        doing.contains(&"working on \"run the tests\"; now: Bash"),
        "{doing:?}"
    );
    let asked: Vec<&str> = of(&view, Section::Question)
        .iter()
        .map(|i| i.text.as_str())
        .collect();
    assert_eq!(
        asked,
        ["needs their yes: \"May I change notes.md?\" (card-change notes.md). Choices: \"Allow\" (Run this one command; it leaves this machine), a tap on the screen only; \"Deny\" (Block this action)"]
    );
    assert!(view.render().contains("needs their yes"));
    assert_eq!(
        view.untold(&HashSet::new()).len(),
        1,
        "a card is told; what runs is only read"
    );
}

/// Live items share one order: they are said as they were built, the same
/// each time (a hash map's order once decided it).
#[test]
fn items_of_one_order_stay_as_built() {
    let sections = [Section::Doing, Section::Asked, Section::Did];
    let made = || sections.iter().enumerate().map(|(n, s)| Item::new(format!("i{n}"), *s, "x".into(), 7)).collect();
    for _ in 0..50 {
        let ids: Vec<String> = capped(made()).into_iter().map(|i| i.id).collect();
        assert_eq!(ids, ["i0", "i1", "i2"]);
    }
}

/// Each section keeps its newest few; the render is whole lines, open first,
/// and never longer than a voice is given.
#[test]
fn the_caps_hold_and_the_render_fits() {
    let long = "x".repeat(400);
    let mut rows = Vec::new();
    for n in 0..12 {
        rows.extend(call(
            Side::Text,
            "mcp__memory__memory_add",
            json!({"content": format!("{n} {long}")}),
            "kept",
            false,
        ));
    }
    rows.extend(call(
        Side::Voice,
        TEXT_SIDE,
        json!({"op": "ask", "what": "OPEN-ASK", "asked": "a99"}),
        "taken",
        false,
    ));
    let view = build(&rows, 0, &quiet());
    let did = of(&view, Section::Did);
    assert_eq!(did.len(), 8);
    assert!(did.iter().all(|i| i.text.chars().count() <= 200));
    assert!(
        did[0].text.starts_with("kept in memory: \"11 "),
        "{}",
        did[0].text
    );
    let render = view.render();
    assert!(
        render.chars().count() <= RENDER_CHARS,
        "{}",
        render.chars().count()
    );
    assert!(
        render.starts_with("[your text side]\n- asked a99: your ask: \"OPEN-ASK\""),
        "{render}"
    );
    assert_eq!(
        TalkView::default().render(),
        "[your text side] nothing under way and nothing new."
    );
}

#[test]
fn opening_marks_only_rendered_items_told() {
    let items = (0..8).map(|n| Item::new(format!("d{n}"), Section::Did, "x".repeat(200), n)).collect();
    let view = TalkView { items, progress: None };
    let (opening, ids) = view.at_open().unwrap();
    assert!(ids.len() < 8);
    for id in &ids { assert!(opening.contains(&format!("did {id}:"))); }
    assert_eq!(view.untold(&ids.into_iter().collect()).len(), 8 - opening.matches("\n- did ").count());
}

/// The view's start: the first row of the newest text turn, typed or the
/// engine's; a spoken line is not one.
#[test]
fn the_view_starts_at_the_newest_text_turn() {
    let rows = [
        row("user", "ling", "typed once", Side::Text),
        row("ling", "user", "answered", Side::Text),
        row("user", "ling", "[HIDDEN] a page's kickoff", Side::Text),
        row("ling", "user", "done", Side::Text),
        row("user", "ling", "spoken", Side::Voice),
    ];
    assert_eq!(rows.iter().rposition(starts_a_text_turn), Some(2));
}

// ---- locks (design-one-agent-many-models § 12) ----

/// Files (with a count each) whose production code holds `needle`.
fn found(needle: &str) -> Vec<(String, usize)> {
    let mut out: Vec<(String, usize)> =
        crate::server::lock_scan::production_code(&["src", "crates/linggen-engine/src"])
            .into_iter()
            .filter(|(rel, _)| !rel.ends_with("tests.rs"))
            .map(|(rel, code)| {
                let n = code.matches(needle).count();
                (rel, n)
            })
            .filter(|(_, n)| *n > 0)
            .collect();
    out.sort();
    out
}

fn here(n: usize) -> Vec<(String, usize)> {
    vec![("src/server/talk_view.rs".to_string(), n)]
}

/// One builder and one renderer: a `TalkView` is made in one place (`build`,
/// which `talk_view` calls), its text is written in this file alone, and
/// every reader calls `talk_view`.
#[test]
fn talk_view_is_the_only_builder_and_renderer() {
    assert_eq!(found("TalkView { items"), here(1));
    assert_eq!(found("impl TalkView"), here(1));
    let marked = found("[your text side]");
    assert!(
        marked.len() == 1 && marked[0].0 == "src/server/talk_view.rs",
        "{marked:?}"
    );
    assert_eq!(
        found("talk_view(state"),
        [
            ("src/server/live_talk/text_side.rs".to_string(), 2),
            ("src/server/live_talk/turn.rs".to_string(), 2),
            ("src/server/live_talk/watch.rs".to_string(), 1),
            ("src/server/talk_view.rs".to_string(), 1),
        ]
    );
}

/// `Section::weight` is the one decision of how an item reaches a voice: no
/// other code names a weight.
#[test]
fn section_weight_is_the_only_weight_decision() {
    for weight in ["Weight::Quiet", "Weight::Tell"] {
        let all = found(weight);
        assert_eq!(all.len(), 1, "{weight}: {all:?}");
        assert_eq!(all[0].0, "src/server/talk_view.rs");
    }
    let code = crate::server::lock_scan::without_tests(include_str!("../talk_view.rs"));
    let decision =
        &code[code.find("pub(crate) fn weight(").unwrap()..code.find("fn word(").unwrap()];
    for weight in ["Weight::Quiet", "Weight::Tell"] {
        assert_eq!(
            code.matches(weight).count(),
            decision.matches(weight).count(),
            "{weight} outside the decision"
        );
    }
}

/// No file is written for the view: it reads the session and keeps nothing.
#[test]
fn no_file_is_written_for_the_view() {
    let code = crate::server::lock_scan::without_tests(include_str!("../talk_view.rs"));
    for writer in [
        "std::fs",
        "fs::write",
        "File::create",
        "add_chat_message",
        "rewrite_chat_history",
        ".edit(",
    ] {
        assert!(!code.contains(writer), "the view writes with {writer}");
    }
}

/// `live.told` is gone (2026-12-21): one rule tells her at every place.
/// An app that still writes it loads as ever, its instant tools read.
#[test]
fn an_app_that_still_declares_told_loads() {
    let text = "---\nname: zz-lesson\ndescription: A lesson.\nlive:\n  instant: [write_board]\n  told: asked\n---\nRULES.";
    let app = crate::extensions::skills::parse_skill_text(text, crate::engine::skill::SkillSource::Global).unwrap();
    assert_eq!(app.live.instant, ["write_board"]);
}

/// The weight is one rule for every place: a found told for them, a
/// correction and an unasked question reach her quietly; only the first
/// answer to her ask, a card and progress she asked for are told (Hanli
/// 2026-12-21: the text side never answers the talk itself).
#[test]
fn the_text_side_never_answers_the_talk_itself() {
    let item = |section, set: fn(&mut Item)| {
        let mut item = Item::new("x".into(), section, String::new(), 0);
        set(&mut item);
        section.weight(&item)
    };
    assert_eq!(item(Section::Found, |i| i.for_them = true), Weight::Quiet);
    assert_eq!(item(Section::Correction, |_| {}), Weight::Quiet);
    assert_eq!(item(Section::Question, |_| {}), Weight::Quiet);
    assert_eq!(item(Section::Found, |_| {}), Weight::Quiet);
    assert_eq!(item(Section::Found, |i| i.answers = Some("a0".into())), Weight::Tell);
    assert_eq!(item(Section::Found, |i| (i.answers, i.again) = (Some("a0".into()), true)), Weight::Quiet);
    assert_eq!(item(Section::Did, |i| (i.answers, i.memory) = (Some("a0".into()), true)), Weight::Quiet);
    assert_eq!(item(Section::Doing, |_| {}), Weight::Never);
    assert_eq!(item(Section::Doing, |i| i.progress = true), Weight::Tell);
}
