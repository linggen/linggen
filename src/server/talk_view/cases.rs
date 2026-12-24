//! The view's cases, exported for the phone's text side.
//!
//! The phone's Ling runs her own text side beside a realtime talk (design
//! C1): `PhoneTalkView`, `text_side`, `tell_voice`. What she tells her voice
//! must be what the Mac's tells it. This file builds a set of cases through
//! the one builder ([`build`]) and the one renderer, with the view's
//! constants, its weights, the voice's ops and refusals, and keeps them in
//! `src/server/live_talk/talk_view_cases.json`, beside `page_cases.json`. The
//! phone's tests read a copy of that file (`linggen-mobile`); this test fails
//! when the file is not what the engine says now.
//!
//! Rewrite it after a change on purpose:
//! `LINGGEN_WRITE_CASES=1 scripts/scratch-test.sh talk_view::cases`.
//!
//! A case's input is in neither side's storage shape: rows are a list of
//! `{side, person}` and `{side, ling}` lines and `{side, tool, args, result?, failed?, run?,
//! place?, when?}` calls (a call with no `result` still runs); `live` is the
//! engine's live facts (`Live`).

use super::*;
use crate::server::live_talk::text_side::{Refused, OPS};

const FILE: &str = "src/server/live_talk/talk_view_cases.json";

/// A row of a case, as its writers keep it.
fn row(from: &str, to: &str, content: &str, line: &Value) -> ChatMsg {
    let side = match line["side"].as_str() {
        Some("voice") => Side::Voice,
        _ => Side::Text,
    };
    let text = |key: &str| line[key].as_str().map(str::to_string);
    ChatMsg {
        agent_id: "ling".into(),
        from_id: from.into(),
        to_id: to.into(),
        content: content.into(),
        timestamp: line["when"].as_u64().unwrap_or(0),
        is_observation: false,
        client_id: None,
        failed: false,
        via: None,
        via_note: None,
        images: Vec::new(),
        run_id: text("run"),
        place: text("place"),
        heard: false,
        side: side.on_row(),
        offers: Vec::new(),
        card: None,
    }
}

/// The rows of a case's lines.
fn rows_of(lines: &Value) -> Vec<ChatMsg> {
    let mut rows = Vec::new();
    for line in lines.as_array().unwrap() {
        if let Some(words) = line["person"].as_str() {
            rows.push(row("user", "ling", words, line));
            continue;
        }
        if let Some(words) = line["ling"].as_str() {
            rows.push(row("ling", "user", words, line));
            continue;
        }
        let tool = line["tool"].as_str().unwrap();
        let asked = json!({"type": "tool", "tool": tool, "args": line["args"]}).to_string();
        rows.push(ChatMsg {
            is_observation: true,
            ..row("ling", "user", &asked, line)
        });
        if let Some(result) = line["result"].as_str() {
            let failed = line["failed"].as_bool().unwrap_or(false);
            let answer = row("system", "ling", &format!("Tool {tool}: {result}"), line);
            rows.push(ChatMsg {
                is_observation: true,
                failed,
                ..answer
            });
        }
    }
    rows
}

/// The live facts of a case.
fn live_of(live: &Value) -> Live {
    let task = |t: &Value| BackgroundTask {
        id: t["id"].as_str().unwrap().into(),
        owner_agent: None,
        child_owner: false,
        kind: "shell".into(),
        title: t["title"].as_str().unwrap().into(),
        status: "running".into(),
        started_at: t["started_at"].as_u64().unwrap_or(0),
        ended_at: None,
        activity: t["activity"].as_str().map(str::to_string),
        summary: None,
        output_file: None,
        subagent_id: None,
        place: None,
        run: t["run"].as_str().map(str::to_string),
    };
    let card = |c: &Value| OpenCard {
        id: c["id"].as_str().unwrap().into(),
        question: serde_json::from_value(c["question"].clone()).ok(),
        asks: c["asks"].as_str().unwrap().into(),
        voice: c["voice"].as_bool().unwrap_or(false),
        call: None,
    };
    let list = |key: &str| live[key].as_array().cloned().unwrap_or_default();
    let served = &live["served"];
    let asks = served["asks"].as_object().cloned().unwrap_or_default();
    Live {
        text_turn_runs: live["text_turn_runs"].as_bool().unwrap_or(false),
        tasks: list("tasks").iter().map(task).collect(),
        cards: list("cards").iter().map(card).collect(),
        app_writes: list("app_writes")
            .iter()
            .map(|pair| {
                (
                    pair[0].as_str().unwrap().into(),
                    pair[1].as_str().unwrap().into(),
                )
            })
            .collect(),
        served: Served {
            asks: asks
                .into_iter()
                .map(|(id, by)| (id, (by[0].as_str().map(str::to_string), by[1].as_bool())))
                .collect(),
            looking: serde_json::from_value(served["looking"].clone()).unwrap_or(None),
        },
    }
}

/// What the view of a case says: its items as a page is told them (open
/// first, then newest), its render, and what a voice is told as it opens.
/// The watch's case file reads it too (`live_talk::watch::cases`).
pub(crate) fn outcome(case: &Value) -> Value {
    let view = build(
        &rows_of(&case["rows"]),
        case["from_row"].as_u64().unwrap_or(0) as usize,
        &live_of(&case["live"]),
    );
    let items: Vec<Value> = view
        .items()
        .into_iter()
        .map(|item| {
            let mut told = item.told();
            told["open"] = json!(item.open);
            told["answers"] = json!(item.answers);
            told["waits"] = json!(item.waits);
            told
        })
        .collect();
    let pushed: Vec<String> = view
        .untold(&HashSet::new())
        .into_iter()
        .map(|(id, _)| id)
        .collect();
    let at_open = view
        .at_open()
        .map(|(text, ids)| json!({"text": text, "ids": ids}));
    json!({"items": items, "pushed": pushed, "render": view.render(), "at_open": at_open})
}

fn call(side: &str, tool: &str, args: Value, result: Option<&str>, failed: bool) -> Value {
    json!({"side": side, "tool": tool, "args": args, "result": result, "failed": failed})
}

fn ask(op: &str, what: &str, id: &str) -> Value {
    call(
        "voice",
        TEXT_SIDE,
        json!({"op": op, "what": what, "asked": id}),
        Some(&format!("taken {id}")),
        false,
    )
}

fn tell(kind: &str, text: &str, of: Option<&str>) -> Value {
    call(
        "text",
        TELL_VOICE,
        json!({"kind": kind, "text": text, "for": of}),
        Some("told"),
        false,
    )
}

/// A card's question: plain choices, or a permission card's.
fn question(asks: &str, permission: bool) -> Value {
    let built = crate::engine::permission::build_outward_question(
        asks,
        &crate::engine::permission::PermissionMode::Edit,
        "/p",
    );
    match permission {
        true => serde_json::to_value(built).unwrap(),
        false => json!({"question": asks, "header": "Pick", "options": [
            {"label": "Tea", "description": "hot"}, {"label": "Coffee"}
        ]}),
    }
}

/// A lesson's talk: her asks answered, once and again, and what the text
/// side tells unasked. The same at every place (Hanli 2026-12-21: the
/// 2026-12-19 lesson rule is every place's now).
fn lesson() -> Value {
    let rows = json!([
        {"side": "voice", "person": "I goed to the park yesterday."},
        ask("ask", "note their level", "a0"),
        {"side": "text", "tool": "Fact", "args": {"fact": "level B1"}, "result": "kept", "run": "r1", "place": "lingyu"},
        tell("found", "Kept: level B1.", Some("a0")),
        tell("found", "They like parks.", None),
        tell("found", "Drop the drilling and chat.", Some(FOR_THEM)),
        tell("correct", "It is went, not goed.", None),
        tell("ask_them", "Do they want a break?", None),
        ask("ask", "a word for very tired", "a2"),
        tell("found", "exhausted", Some("a2")),
        ask("ask", "their weak points", "a4"),
    ]);
    let live = json!({
        "app_writes": [["lingyu", "Fact"]],
        "served": {"asks": {"a0": ["r1", null], "a4": ["r3", false]}},
        "cards": [{"id": "w1", "asks": "May I write /p/notes.md?", "question": question("May I write /p/notes.md?", true)}],
    });
    let name = "only the first answer to each of her asks, and a card, are said aloud; a correction, a question, a find for them and a second answer reach her quietly";
    json!({"name": name, "rows": rows, "live": live})
}

/// The talk of 2026-12-21 16:48 on the phone (build 77): one line of his,
/// her answer, then nothing. Nothing the text side holds reaches her, so
/// nothing opens a turn of hers; the view is empty.
fn the_1648_talk() -> Value {
    json!({"name": "his one line and her answer leave nothing to tell her: silence after a reply opens no turn (16:48, build 77)", "empty": true, "rows": [
        {"side": "voice", "person": "嗯你好能听见吗？"},
        {"side": "voice", "ling": "听得见。我是 Ling，银月也在旁边。有什么想问的，或者想让我做点什么？"},
    ], "live": {}})
}

/// The cases: each part of the view, alone and together.
fn inputs() -> Vec<Value> {
    let quiet = json!({});
    let long = "a long finding about the weather this week, ".repeat(14);
    vec![
        json!({"name": "an empty view says nothing is under way", "empty": true, "rows": [], "live": quiet}),
        json!({"name": "a Did is a text side's result row that says so; the voice's own call and a call still running are none", "from_row": 10, "rows": [
            call("text", "mcp__memory__memory_add", json!({"content": "works as a nurse"}), Some("kept"), false),
            call("text", "mcp__memory__memory_add", json!({"content": "moves to Toronto"}), Some("the model is not loaded"), true),
            call("voice", "mcp__memory__memory_add", json!({"content": "spoken"}), Some("kept"), false),
            call("text", "mcp__memory__memory_update", json!({"id": "m1", "content": ""}), Some("changed"), false),
            call("text", "Edit", json!({"path": "notes.md"}), Some("ok"), false),
            call("text", "Task", json!({"task": "tidy the notes"}), Some("done"), false),
            call("text", "Read", json!({"path": "notes.md"}), Some("figs"), false),
            call("text", "Write", json!({"path": "draft.md"}), None, false),
        ], "live": quiet}),
        json!({"name": "an app's write action is a Did; its read is not", "rows": [
            {"side": "text", "tool": "Plant", "args": {}, "result": "planted", "place": "garden"},
            {"side": "text", "tool": "Look", "args": {}, "result": "seen", "place": "garden"},
        ], "live": {"app_writes": [["garden", "Plant"]]}}),
        json!({"name": "an ask is open until what names it answers it, or it is dropped; a tell_voice refused tells nothing", "rows": [
            ask("ask", "a Spanish podcast", "a0"),
            ask("ask", "the weather", "a2"),
            ask("remember", "they like figs", "a4"),
            call("voice", TEXT_SIDE, json!({"op": "drop", "id": "a4"}), Some("dropped"), false),
            tell("found", "Coffee Break Spanish", Some("a0")),
            tell("correct", "The exam is in May.", None),
            tell("ask_them", "Which day suits them?", None),
            call("text", TELL_VOICE, json!({"kind": "found", "text": "never heard"}), Some("no talk is open"), true),
        ], "live": quiet}),
        json!({"name": "an ask nothing else answered is answered by its run's end, or goes on in its run's background task", "rows": [
            {"side": "voice", "tool": TEXT_SIDE, "args": {"op": "ask", "what": "run the tests", "asked": "a0"}, "result": "taken a0", "when": 100},
            {"side": "voice", "tool": TEXT_SIDE, "args": {"op": "ask", "what": "book a table", "asked": "a2"}, "result": "taken a2", "when": 100},
            {"side": "voice", "tool": TEXT_SIDE, "args": {"op": "ask", "what": "find a flight", "asked": "a4"}, "result": "taken a4", "when": 100},
        ], "live": {"served": {"asks": {"a0": ["r1", false], "a2": ["r2", true], "a4": ["r3", false]}},
                    "tasks": [{"id": "t1", "title": "cargo test", "run": "r1", "started_at": 101_000}]}}),
        json!({"name": "the text side never answers the talk: a find told for them, a find and a deed nobody asked for all stay quiet; a Did names what it did, with no place on the phone", "rows": [
            {"side": "voice", "person": "Play me 听海."},
            {"side": "text", "tool": "dj_play", "args": {"songs": ["张惠妹 - 听海.mp3"], "shuffle": false}, "result": "playing"},
            tell("found", "Playing 听海 by 张惠妹 now.", Some(FOR_THEM)),
            tell("found", "They liked 张惠妹 last spring.", None),
        ], "live": {"app_writes": [["", "dj_play"]]}}),
        json!({"name": "a Did of the one run serving an ask answers it", "rows": [
            ask("ask", "save my notes", "a0"),
            {"side": "text", "tool": "Write", "args": {"path": "notes.md"}, "result": "ok", "run": "r1"},
        ], "live": {"served": {"asks": {"a0": ["r1", null]}}}}),
        json!({"name": "Doing: the typed turn, its newest call, and the first three background tasks", "rows": [
            {"side": "text", "person": "Clean up the notes folder and tell me what changed"},
            call("text", "Glob", json!({"pattern": "*.md"}), None, false),
        ], "live": {"text_turn_runs": true, "tasks": [
            {"id": "1", "title": "job 1", "activity": "compiling"}, {"id": "2", "title": "job 2"},
            {"id": "3", "title": "job 3"}, {"id": "4", "title": "job 4"},
        ]}}),
        json!({"name": "a look for asks is work told; a look at what is said is none", "rows": [ask("ask", "the weather", "a0")],
            "live": {"text_turn_runs": true, "served": {"looking": ["a0"]}}}),
        json!({"name": "a look at what is said shows nothing at work", "empty": true, "rows": [], "live": {"text_turn_runs": true, "served": {"looking": []}}}),
        json!({"name": "open cards: choices (a permission card's taps marked), several questions answered on the screen, the voice's own not shown", "rows": [], "live": {"cards": [
            {"id": "w1", "asks": "Tea or coffee?", "question": question("Tea or coffee?", false)},
            {"id": "w2", "asks": "May I write /p/notes.md?", "question": question("May I write /p/notes.md?", true)},
            {"id": "w3", "asks": "Two things to ask", "question": null},
            {"id": "w4", "asks": "Its own call's card", "question": question("Its own call's card", false), "voice": true},
        ]}}),
        json!({"name": "each section keeps its newest few; the render stops at its size, whole lines", "rows": (0..10).map(|n| call("text", "Edit", json!({"path": format!("file{n}.md")}), Some("ok"), false))
            .chain((0..7).map(|n| tell("found", &format!("{n}: {long}"), None)))
            .chain((0..4).map(|n| tell("correct", &format!("Wrong {n}."), None)))
            .collect::<Vec<_>>(), "live": quiet}),
        json!({"name": "a Did of the run still serving her ask waits for its words; her text side's words, when they come, are the answer and the Did gives way", "rows": [
            ask("ask", "write my notes", "a0"),
            {"side": "text", "tool": "Write", "args": {"path": "notes.md"}, "result": "ok", "run": "r1"},
            ask("ask", "save the draft", "a2"),
            {"side": "text", "tool": "Edit", "args": {"path": "draft.md"}, "result": "ok", "run": "r2"},
            tell("found", "The draft is saved.", Some("a2")),
        ], "live": {"served": {"asks": {"a0": ["r1", null], "a2": ["r2", null]}}}}),
        json!({"name": "memory kept for her remember ask is quiet: it answers the ask, nothing is said", "rows": [
            ask("remember", "they like figs", "a0"),
            {"side": "text", "tool": "mcp__memory__memory_add", "args": {"content": "likes figs"}, "result": "kept", "run": "r1"},
        ], "live": {"served": {"asks": {"a0": ["r1", null]}}}}),
        json!({"name": "her text side's own \"saved\" after the memory was kept is quiet: she said she would keep it, and says no more", "rows": [
            ask("remember", "their dentist is Dr. Boyle", "a0"),
            {"side": "text", "tool": "mcp__memory__memory_add", "args": {"content": "Their dentist is Dr. Boyle."}, "result": "kept", "run": "r1"},
            tell("found", "Saved it: their dentist is Dr. Boyle.", Some("a0")),
        ], "live": {"served": {"asks": {"a0": ["r1", null]}}}}),
        json!({"name": "a remember that was not kept is told, once", "rows": [
            ask("remember", "they like figs", "a0"),
            {"side": "text", "tool": "mcp__memory__memory_add", "args": {"content": "likes figs"}, "result": "refused", "failed": true, "run": "r1"},
            ask("remember", "they like dates", "a2"),
            {"side": "text", "tool": "mcp__memory__memory_add", "args": {"content": "likes dates"}, "result": "refused", "failed": true, "run": "r2"},
            tell("found", "I could not keep that they like dates.", Some("a2")),
        ], "live": {"served": {"asks": {"a0": ["r1", false], "a2": ["r2", false]}}}}),
        json!({"name": "an ask for work that also keeps a memory still has its result told", "rows": [
            ask("ask", "find my dentist's number and keep it", "a0"),
            {"side": "text", "tool": "mcp__memory__memory_add", "args": {"content": "The dentist's number."}, "result": "kept", "run": "r1"},
            tell("found", "The number is in your contacts.", Some("a0")),
        ], "live": {"served": {"asks": {"a0": ["r1", false]}}}}),
        lesson(),
        the_1648_talk(),
    ]
}

/// "Keep me posted": what progress says and whether it is told, after
/// `since_secs` since it was turned on or last told, with `last` the words
/// told last. Rows and live as the view's cases.
fn progress_cases() -> Vec<Value> {
    let rows = json!([
        ask("ask", "download the 90s set", "a0"),
        {"side": "text", "tool": "dj_search", "args": {"q": "90s"}, "run": "r1"},
    ]);
    let live = json!({"served": {"asks": {"a0": ["r1", null]}}, "tasks": [{"id": "t1", "title": "download 12 songs", "activity": "3 of 12", "run": "r1"}]});
    let case = |name: &str, rows: &Value, since: u64, last: Option<&str>| json!({"name": name, "rows": rows, "live": live, "since_secs": since, "last": last});
    let open = "still working on your ask a0 (\"download the 90s set\"); now: dj_search; background task: download 12 songs (3 of 12)";
    let answered = json!([
        ask("ask", "download the 90s set", "a0"),
        tell("found", "All 12 songs are in.", Some("a0")),
    ]);
    vec![
        case(
            "with an ask open, progress is told 30 s after it was turned on",
            &rows,
            30,
            None,
        ),
        case("not before", &rows, 29, None),
        case("the same words are never told twice", &rows, 45, Some(open)),
        case(
            "new words are told",
            &rows,
            45,
            Some("still working on your ask a0 (\"download the 90s set\")"),
        ),
        case(
            "with no ask open there is nothing to tell",
            &answered,
            60,
            None,
        ),
    ]
    .into_iter()
    .map(|mut case| {
        let view = build(&rows_of(&case["rows"]), 0, &live_of(&case["live"]));
        let since = Duration::from_secs(case["since_secs"].as_u64().unwrap());
        let due = progress_due(since, view.progress(), case["last"].as_str());
        let item = due.then(|| view.progress_item(1).unwrap().told());
        case["gets"] = json!({"line": view.progress(), "due": due, "item": item});
        case
    })
    .collect()
}

/// The file as the engine says it now.
fn exported() -> Value {
    let sections: Vec<Value> = [
        Section::Doing,
        Section::Did,
        Section::Found,
        Section::Correction,
        Section::Question,
        Section::Asked,
    ]
    .into_iter()
    .map(|section| {
        let caps = section.caps();
        let cap = |n: usize| {
            if n == usize::MAX {
                Value::Null
            } else {
                json!(n)
            }
        };
        let weight = |set: fn(&mut Item)| {
            let mut item = Item::new("x".into(), section, String::new(), 0);
            set(&mut item);
            section.weight(&item)
        };
        json!({"section": section, "items": cap(caps.items), "chars": cap(caps.chars),
               "weight": weight(|_| {}),
               "weight_answering": weight(|i| i.answers = Some("a0".into())),
               "weight_again": weight(|i| (i.answers, i.again) = (Some("a0".into()), true)),
               "weight_for_them": weight(|i| i.for_them = true),
               "weight_memory": weight(|i| (i.answers, i.memory) = (Some("a0".into()), true)),
               "weight_progress": weight(|i| i.progress = true)})
    })
    .collect();
    let ops: Vec<Value> = OPS
        .iter()
        .map(|(op, fields)| json!({"op": op, "fields": fields}))
        .collect();
    let refusals: Vec<Value> = samples()
        .into_iter()
        .map(|why| json!({"why": why.word(), "text": why.text()}))
        .collect();
    let cases: Vec<Value> = inputs()
        .into_iter()
        .map(|mut case| {
            case["gets"] = outcome(&case);
            case
        })
        .collect();
    json!({
        "about": "The view a voice's text side keeps (src/server/talk_view.rs), as cases: built by the engine's test (talk_view::cases) and read by the phone's text side (linggen-mobile: the same file). Rows: {side, person} lines and {side, tool, args, result?, failed?, run?, place?, when?} calls; live: the engine's live facts. Gets: items open first then newest, each told with the marker; pushed: what reaches a voice unasked; render: what text_side{read} answers; at_open: what a voice is told as it opens. sections: each section's caps and its weight for an item that answers nothing, answers her ask, answers it again, is told for them, is memory kept for her ask, is progress. progress: keep me posted (text_side posted): the line, whether it is due since_secs after it was turned on or last told, with last the words told last, and the item told.",
        "marker": MARKER,
        "render_chars": RENDER_CHARS,
        "limits": {"doing_tasks": DOING_TASKS, "asked_closed": ASKED_CLOSED, "memory_chars": MEMORY_CHARS, "typed_chars": TYPED_CHARS, "progress_every_secs": PROGRESS_EVERY.as_secs()},
        "sections": sections,
        "ops": ops,
        "refusals": refusals,
        "cases": cases,
        "progress": progress_cases(),
    })
}

/// One of each refusal, with sample words.
fn samples() -> Vec<Refused> {
    let all = vec![
        Refused::BadOp,
        Refused::SayWhat,
        Refused::NoOpenAsk("a12".into()),
        Refused::CardNotShown("card-w1".into()),
        Refused::CardAnswered("card-w1".into()),
        Refused::NotAskedAloud,
        Refused::NotAnsweredAloud,
        Refused::OnTheScreen,
        Refused::NoSuchChoice(vec!["Tea".into(), "Coffee".into()]),
        Refused::ATap,
    ];
    // Every kind, once: a new one is not here until it is listed above.
    let index = |why: &Refused| match why {
        Refused::BadOp => 0,
        Refused::SayWhat => 1,
        Refused::NoOpenAsk(_) => 2,
        Refused::CardNotShown(_) => 3,
        Refused::CardAnswered(_) => 4,
        Refused::NotAskedAloud => 5,
        Refused::NotAnsweredAloud => 6,
        Refused::OnTheScreen => 7,
        Refused::NoSuchChoice(_) => 8,
        Refused::ATap => 9,
    };
    assert_eq!(
        all.iter().map(index).collect::<Vec<_>>(),
        (0..10).collect::<Vec<_>>()
    );
    all
}

/// Lock: the case file is what the engine says now. A case's view is
/// empty only where it says so, so a case that stops meaning anything is
/// found.
#[test]
fn the_case_file_for_the_phone_is_current() {
    let now = exported();
    for case in now["cases"].as_array().unwrap() {
        let empty = case["gets"]["items"] == json!([]);
        assert_eq!(empty, case["empty"] == true, "{}", case["name"]);
    }
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(FILE);
    let text = format!("{}\n", serde_json::to_string_pretty(&now).unwrap());
    if std::env::var_os("LINGGEN_WRITE_CASES").is_some() {
        std::fs::write(&path, &text).unwrap();
    }
    let kept: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap_or_default())
        .unwrap_or_default();
    assert!(kept == now, "{FILE} is not what the engine says now: rewrite it (LINGGEN_WRITE_CASES=1) and give the phone its copy");
}

/// Every op the file names is one the voice's tool takes, with its fields;
/// the refusal of a bad op names every op.
#[test]
fn the_ops_are_the_tools_own() {
    let bad_op = Refused::BadOp.text();
    for (op, fields) in OPS {
        assert!(bad_op.contains(op), "{op}");
        let mut args = json!({"op": op});
        for field in fields {
            // `posted` takes a yes or no; every other field is words.
            args[field] = if *field == "on" {
                json!(true)
            } else {
                json!("x")
            };
        }
        assert!(crate::server::live_talk::text_side::takes(&args), "{args}");
        if let Some(field) = fields.first() {
            args.as_object_mut().unwrap().remove(*field);
            assert!(
                !crate::server::live_talk::text_side::takes(&args),
                "{op} without {field}"
            );
        }
    }
}
