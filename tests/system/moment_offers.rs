//! An app moment may carry a button under her line (doc/perception-spec.md §5,
//! doc/agent-spec.md § App moments): the moment names a key of its own app's
//! `offers:` declarations, she is shown those places to open and labels one,
//! and her line goes out with it — on her bubble's cue and on her row, whose
//! words keep no marker. A tool under the key, or another app's declaration
//! of it, is never offered; a line she labels nothing on is said bare; a
//! silent one leaves nothing. A moment takes no condition's rule: with only
//! the app's own page in front, her line is out.

use crate::support::model::{Agent, Reply};
use crate::support::{say, text, Setup, World};
use serde_json::{json, Value};
use std::time::Duration;

const LINE: &str = "The herbs on the terrace are ripe.";

/// Two made-up apps with pages that both declare `ripe`: the garden a place
/// and a tool, the orchard a place of its own.
async fn install_gardens(w: &World) {
    for (name, offers) in [
        (
            "garden",
            "  ripe:\n    - { open: field }\n    - { tool: Harvest }\n",
        ),
        ("orchard", "  ripe:\n    - { open: trees }\n"),
    ] {
        let dir = w.home.linggen_home().join(format!("skills/{name}"));
        std::fs::create_dir_all(&dir).expect("app dir");
        std::fs::write(dir.join("index.html"), "<!doctype html><title>x</title>").expect("page");
        let text = format!(
            "---\nname: {name}\ndescription: A made-up {name}.\ncwd: {dir}\napp:\n  launcher: web\n  entry: index.html\n\
             offers:\n{offers}tools:\n  - name: Harvest\n    description: Harvest it.\n    cmd: \"echo harvested\"\n    tier: edit\n---\n\nYou run {name}.\n",
            dir = dir.display()
        );
        std::fs::write(dir.join("SKILL.md"), text).expect("SKILL.md");
    }
    w.api.post("/api/skills/reload", json!({})).await;
}

/// The garden's own page in front — no Linggen page: a condition would wait.
async fn garden_in_front(w: &World) {
    let body = json!({"surface": "garden-page", "focused": true, "typing": false, "idle_ms": 10_000, "app": "garden"});
    w.api.post("/api/presence", body).await;
}

async fn ripe_moment(w: &World) {
    let mark = w.mark();
    garden_in_front(w).await;
    let moment = json!({"app": "garden", "text": "The terrace herbs ripened.", "big": true, "news": true, "offers": "ripe"});
    assert_eq!(w.api.post("/api/yinyue/event", moment).await, json!("ok"));
    w.wait_agent(Agent::Yinyue, mark).await;
}

fn setup(reply: Reply) -> Setup {
    Setup::default().script(Agent::Yinyue, vec![reply])
}

/// Her rows of every session, parsed.
fn her_rows(w: &World) -> Vec<(String, Value)> {
    let dir = w.home.linggen_home().join("sessions");
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let sid = entry.file_name().to_string_lossy().to_string();
        let rows = std::fs::read_to_string(entry.path().join("messages.jsonl")).unwrap_or_default();
        for row in rows
            .lines()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        {
            if row["from_id"] == "yinyue" {
                out.push((sid.clone(), row));
            }
        }
    }
    out
}

#[tokio::test]
async fn a_moments_line_carries_her_label_on_its_own_apps_place() {
    let w = World::start(setup(text(&format!(
        "<say>{LINE}</say> [offer 1: Go to the field]"
    ))))
    .await;
    install_gardens(&w).await;
    ripe_moment(&w).await;

    // She was shown the garden's place alone, numbered, and how to label it.
    let kickoff = w
        .model
        .calls_of(Agent::Yinyue)
        .pop()
        .expect("her wake")
        .text();
    assert!(
        kickoff.contains("1. open the garden page at field"),
        "{kickoff}"
    );
    assert!(
        kickoff.contains("[offer N: label]"),
        "the labelling contract is missing: {kickoff}"
    );
    assert!(
        !kickoff.contains("Harvest") && !kickoff.contains("orchard"),
        "a tool or another app's place was offered: {kickoff}"
    );

    // Her bubble's cue: her words, one button, no problem to answer.
    let events = w
        .events_when(|e| {
            e.iter()
                .any(|x| x["kind"] == "pet_speak" && x["text"] == LINE)
        })
        .await;
    let cue = events
        .iter()
        .find(|x| x["kind"] == "pet_speak" && x["text"] == LINE)
        .unwrap();
    assert_eq!(
        cue["data"]["offers"][0]["label"], "Go to the field",
        "{cue}"
    );
    assert_eq!(cue["data"]["offers"][0]["view"], "field", "{cue}");
    assert!(
        cue["data"]["problem"].is_null(),
        "a moment raises no problem: {cue}"
    );

    // Her row: the words alone, the button beside them — on disk and on the wire.
    tokio::time::sleep(Duration::from_secs(1)).await;
    let rows = her_rows(&w);
    let (sid, row) = rows
        .iter()
        .find(|(_, r)| r["content"] == LINE)
        .expect("her row");
    assert!(
        !row["content"].as_str().unwrap().contains("[offer"),
        "{row}"
    );
    assert_eq!(row["offers"][0]["label"], "Go to the field", "{row}");
    let state = w
        .api
        .get(&format!(
            "/api/workspace/state?session_id={sid}&project_root="
        ))
        .await;
    let shown = state["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m[1] == LINE)
        .unwrap_or_else(|| panic!("her row on the wire: {state}"));
    assert_eq!(
        shown[0]["offers"],
        json!([{ "label": "Go to the field", "kind": "open", "skill": "garden", "tool": null, "args": null, "tier": null, "view": "field" }])
    );
    // With the day's session on, her line stands in the app's place: on Linggen's
    // main page it is folded with the app's stretch (ui `dayFold`), open in the
    // app's own chat. Pinned here so a change to where it lands is seen.
    assert_eq!(shown[0]["place"], "garden", "{shown}");
    // The live message of her row carries it too.
    let live = w.events();
    let msg = live
        .iter()
        .find(|x| x["kind"] == "message" && x["text"] == LINE)
        .expect("her live row");
    assert_eq!(msg["data"]["offers"][0]["view"], "field", "{msg}");
}

#[tokio::test]
async fn a_line_she_labels_nothing_on_still_opens_its_app_and_silence_leaves_nothing() {
    let w = World::start(setup(say(LINE))).await;
    install_gardens(&w).await;
    ripe_moment(&w).await;
    w.events_when(|e| {
        e.iter()
            .any(|x| x["kind"] == "pet_speak" && x["text"] == LINE)
    })
    .await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    let rows = her_rows(&w);
    let (_, row) = rows
        .iter()
        .find(|(_, r)| r["content"] == LINE)
        .expect("her bare row");
    // An app's news always carries the button that opens it; the page words
    // one she gave no label.
    assert_eq!(
        row["offers"],
        json!([{ "label": "", "offer": { "kind": "open", "skill": "garden", "view": "field" } }]),
        "{row}"
    );

    // No envelope: nothing said (the event contract's silence).
    let w = World::start(setup(text("Nothing worth a word."))).await;
    install_gardens(&w).await;
    let before = her_rows(&w).len();
    ripe_moment(&w).await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(
        her_rows(&w).len(),
        before,
        "silence left a row: {:?}",
        her_rows(&w)
    );
    assert!(
        !w.events().iter().any(|x| x["kind"] == "pet_speak"),
        "silence reached her bubble"
    );
}
