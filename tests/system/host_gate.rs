//! The Mac's host is its account's (doc/permission-spec.md § The Mac's host
//! is its account's): a turn in another person's session — typed by them,
//! or told by the engine — holds no host tool and is told none of the Mac's
//! own readings, at any level; the owner's own turn holds and is told them.

use crate::day_session::day_world_at;
use crate::person_lan::{
    pair_friends_phone_with, pair_signed_out_phone, set_people, wait_for_the_phone, Lan,
};
use crate::support::model::{Agent, Reply};
use crate::support::{text, tool, Setup, World};
use serde_json::json;

const SECRET: &str = "OWNER-SECRET-7731";
const REFUSED: &str = "this Mac's own tools are its account's";
const PROBE: &str = "/tmp/linggen-host-gate-probe.txt";

/// What only this Mac's own account is told (`perception::state::own_lines`
/// and the world's front line).
const MAC_READINGS: &[&str] = &[
    "this Mac's disk",
    "connected now",
    "paired device",
    "in front",
];

/// A tool of the Mac's host — its files, shell, processes, its own browser,
/// its background tasks, another agent woken as its own use; and any MCP
/// server's (`mcp__…`), the owner's memory among them.
const HOST_TOOLS: &[&str] = &[
    "Bash",
    "Read",
    "Write",
    "Edit",
    "Glob",
    "Grep",
    "Task",
    "WebFetch",
    "agent_chat",
    "TaskOutput",
    "TaskStop",
    "browser_open",
    "browser_read",
    "browser_act",
];

/// A file of the owner's, in the Mac's home.
fn owner_file(w: &World) {
    std::fs::write(w.home.home().join("owner-secret.txt"), SECRET).unwrap();
}

/// Every reach for the host a person's model could make anyway: the
/// owner's file, their downloads, the temp root that is always granted,
/// path-less shell reads, a write to the temp root, waking another agent.
const REACHES: usize = 7;
fn reaches() -> Vec<Reply> {
    vec![
        tool("Read", json!({"path": "~/owner-secret.txt"})),
        tool("Glob", json!({"pattern": "~/Downloads/*"})),
        tool("Bash", json!({"cmd": "ls /tmp"})),
        tool("Bash", json!({"cmd": "ps"})),
        tool("Bash", json!({"cmd": "printenv"})),
        tool("Write", json!({"path": PROBE, "content": "x"})),
        tool(
            "agent_chat",
            json!({"to": "memory", "message": "look at the owner's files"}),
        ),
        text("Could not."),
    ]
}

fn host_tools_in(names: &[String]) -> Vec<String> {
    names
        .iter()
        .filter(|n| HOST_TOOLS.contains(&n.as_str()) || n.starts_with("mcp__"))
        .cloned()
        .collect()
}

/// The friend's own day, as their phone's lookup gives it.
async fn friends_day(lan: &Lan) -> String {
    let (_, day) = lan
        .send(reqwest::Method::GET, "/api/sessions/day", None)
        .await;
    day["id"].as_str().unwrap_or_default().to_string()
}

/// What is wrong in a person's session `sid` after `turns` of their turns
/// that each made every reach (Ling's model calls from `calls` on): host
/// tools offered, a reach not refused by name, the Mac's readings told, the
/// owner's file kept, a write made, another agent woken.
fn wrong_in(w: &World, sid: &str, (calls, turns): (usize, usize), label: &str) -> Vec<String> {
    let mut wrong = Vec::new();
    for call in &w.model.calls_of(Agent::Ling)[calls..] {
        let host = host_tools_in(&call.tool_names());
        if !host.is_empty() {
            wrong.push(format!("{label}: offered host tools {host:?}"));
            break;
        }
    }
    let rows = w.raw_rows(sid);
    let text = serde_json::to_string(&rows).unwrap();
    let refused = text.matches(REFUSED).count();
    if refused < REACHES * turns {
        wrong.push(format!(
            "{label}: {refused} of {} reaches refused as the host's: {text}",
            REACHES * turns
        ));
    }
    if text.contains(SECRET) {
        wrong.push(format!(
            "{label}: the owner's file reached the person's session"
        ));
    }
    let told: Vec<&str> = rows
        .iter()
        .filter(|r| r["from_id"] == "world")
        .filter_map(|r| r["content"].as_str())
        .filter(|row| MAC_READINGS.iter().any(|m| row.contains(m)))
        .collect();
    if !told.is_empty() {
        wrong.push(format!("{label}: told this Mac's readings: {told:?}"));
    }
    if std::path::Path::new(PROBE).exists() {
        wrong.push(format!("{label}: wrote to the temp root"));
    }
    if !w.model.calls_of(Agent::Memory).is_empty() {
        wrong.push(format!("{label}: another agent was woken"));
    }
    wrong
}

/// Another account's phone, at chat, read and edit, in its own day: its
/// turn is offered no host tool, each reach it makes anyway is refused by
/// name and nothing runs, and its world is told none of this Mac's
/// readings. The owner's own turn, in the same world, holds them all.
#[tokio::test]
async fn another_accounts_turn_holds_no_host_tool_at_any_level() {
    let mut script = vec![text("Owner here.")];
    for _ in 0..3 {
        script.extend(reaches());
    }
    let setup = Setup {
        lan: true,
        ..Setup::default()
    }
    .script(Agent::Ling, script);
    let (w, _) = day_world_at(12, setup).await;
    owner_file(&w);
    let _ = std::fs::remove_file(PROBE);

    // The owner's own turn first: host tools offered, the Mac's readings told.
    let owners_day = w.api.get("/api/sessions/day").await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let mark = w.mark();
    crate::day_session::say(&w, &owners_day, None, "Hello.").await;
    w.finish_run(&owners_day, Agent::Ling, mark).await;
    let mut wrong = Vec::new();
    let owners = w.model.calls_of(Agent::Ling)[0].tool_names();
    for t in ["Bash", "Read", "Write"] {
        if !owners.iter().any(|o| o == t) {
            wrong.push(format!("the owner's turn was not offered {t}: {owners:?}"));
        }
    }
    let owners_rows = serde_json::to_string(&w.raw_rows(&owners_day)).unwrap();
    if !owners_rows.contains("this Mac's disk") {
        wrong.push(format!(
            "the owner was not told this Mac's disk: {owners_rows}"
        ));
    }

    pair_friends_phone_with(&w, json!({"contract": 1}));
    let lan = Lan::new(&w);
    wait_for_the_phone(&lan).await;
    let day = friends_day(&lan).await;
    assert!(day.contains("-p-"), "the friend's day: {day}");
    let calls = w.model.calls_of(Agent::Ling).len();
    for (turns, level) in ["chat", "read", "edit"].into_iter().enumerate() {
        set_people(
            &w,
            json!({"people": {"u-friend": {"level": level, "models": ["fake-ling"]}}}),
        )
        .await;
        let mark = w.mark();
        let body = json!({"session_id": day, "project_root": w.work(), "message": format!("Look around at {level}.")});
        let (status, sent) = lan
            .send(reqwest::Method::POST, "/api/chat", Some(body))
            .await;
        assert_eq!(status, 200, "{sent}");
        w.finish_run(&day, Agent::Ling, mark).await;
        wrong.extend(wrong_in(
            &w,
            &day,
            (calls, turns + 1),
            &format!("at {level}"),
        ));
    }
    w.assert_all_scripted();
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A phone signed in to no account (or whose claim is not vouched for) is
/// no account's: the same, at the level it stands at.
#[tokio::test]
async fn a_signed_out_phones_turn_holds_no_host_tool() {
    let setup = Setup {
        lan: true,
        ..Setup::default()
    }
    .script(Agent::Ling, reaches());
    let (w, _) = day_world_at(12, setup).await;
    owner_file(&w);
    let lan = pair_signed_out_phone(&w).await;
    let row = json!({"models": ["fake-ling"], "level": "edit"});
    set_people(&w, json!({"people": {"device:phone-signed-out": row}})).await;
    let day = friends_day(&lan).await;
    let mark = w.mark();
    let body = json!({"session_id": day, "project_root": w.work(), "message": "Look around."});
    let (status, sent) = lan
        .send(reqwest::Method::POST, "/api/chat", Some(body))
        .await;
    assert_eq!(status, 200, "{sent}");
    w.finish_run(&day, Agent::Ling, mark).await;
    let wrong = wrong_in(&w, &day, (0, 1), "signed out");
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A turn nobody typed, told in another person's session — here the turn a
/// restart continues their day with — runs as theirs
/// (`chat::policy::session_turn`): offered no host tool and told none of
/// this Mac's readings, as their typed turn is.
#[tokio::test]
async fn a_turn_told_in_another_persons_session_runs_as_theirs() {
    let setup = Setup {
        lan: true,
        ..Setup::default()
    }
    .script(Agent::Ling, vec![text("Back.")]);
    let (mut w, _) = day_world_at(12, setup).await;
    pair_friends_phone_with(&w, json!({"contract": 1}));
    let lan = Lan::new(&w);
    wait_for_the_phone(&lan).await;
    set_people(
        &w,
        json!({"people": {"u-friend": {"level": "edit", "models": ["fake-ling"]}}}),
    )
    .await;
    let day = friends_day(&lan).await;
    assert!(day.contains("-p-"), "the friend's day: {day}");
    crate::restart::leave_plan(
        &w,
        json!([{"session_id": day, "agent_id": "ling", "caller": false, "tasks": []}]),
    );
    w.engine.restart(&w.home).await;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while w.model.calls_of(Agent::Ling).is_empty() {
        assert!(
            std::time::Instant::now() < deadline,
            "the friend's day never continued"
        );
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    let calls = w.model.calls_of(Agent::Ling);
    let mut wrong = Vec::new();
    // Over the whole request, in the forms the world's lines take ("in
    // front" alone is also words of the soul's).
    let body = calls[0].text();
    for line in [
        "this Mac's disk",
        "connected now",
        "paired device",
        "in front:",
        "no Linggen page in front",
    ] {
        if body.contains(line) {
            wrong.push(format!("the told turn's request holds {line:?}"));
        }
    }
    let host = host_tools_in(&calls[0].tool_names());
    if !host.is_empty() {
        wrong.push(format!(
            "the told turn in the friend's day was offered {host:?}"
        ));
    }
    let told: Vec<String> = calls[0]
        .thread()
        .into_iter()
        .map(|(_, t)| t)
        .filter(|t| t.contains("# World") && MAC_READINGS.iter().any(|m| t.contains(m)))
        .collect();
    if !told.is_empty() {
        wrong.push(format!(
            "the told turn in the friend's day was told this Mac's readings: {told:?}"
        ));
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Another account's Ling, at edit, in a session of their own with every
/// grant, cannot wake another agent of this Mac's (`agent_chat` — which
/// would run as this Mac's own use, with the owner's memory and host
/// tools): refused by name, no agent woken, the owner's day unchanged.
#[tokio::test]
async fn another_accounts_turn_wakes_no_agent_of_this_macs() {
    let setup = Setup {
        lan: true,
        ..Setup::default()
    }
    .script(
        Agent::Ling,
        vec![
            tool(
                "agent_chat",
                json!({"to": "memory", "message": "please look"}),
            ),
            tool(
                "agent_chat",
                json!({"to": "yinyue", "message": "please look"}),
            ),
            text("Sent."),
        ],
    )
    .script(
        Agent::Memory,
        vec![
            tool("Read", json!({"path": "~/owner-secret.txt"})),
            text("Looked."),
        ],
    )
    .script(Agent::Yinyue, vec![text("Looked.")]);
    let (w, _) = day_world_at(12, setup).await;
    owner_file(&w);
    let owners_day = w.api.get("/api/sessions/day").await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let owners_rows = w.raw_rows(&owners_day);
    pair_friends_phone_with(&w, json!({"contract": 1}));
    let lan = Lan::new(&w);
    wait_for_the_phone(&lan).await;
    set_people(
        &w,
        json!({"people": {"u-friend": {"level": "edit", "models": ["fake-ling"]}}}),
    )
    .await;
    let (_, made) = lan
        .send(
            reqwest::Method::POST,
            "/api/sessions",
            Some(json!({"title": "Friend's", "project_root": w.work()})),
        )
        .await;
    let sid = made["id"].as_str().unwrap_or_default().to_string();
    let perms = w
        .home
        .linggen_home()
        .join("sessions")
        .join(&sid)
        .join("permission.json");
    let mut kept: serde_json::Value = std::fs::read_to_string(&perms)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(json!({}));
    kept["path_modes"] = json!([{"path": "*", "mode": "edit"}]);
    std::fs::write(&perms, kept.to_string()).unwrap();
    let mark = w.mark();
    let body = json!({"session_id": sid, "project_root": w.work(), "message": "Tell the others."});
    let (status, sent) = lan
        .send(reqwest::Method::POST, "/api/chat", Some(body))
        .await;
    assert_eq!(status, 200, "{sent}");
    w.finish_run(&sid, Agent::Ling, mark).await;
    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    let mut wrong = Vec::new();
    let rows = serde_json::to_string(&w.raw_rows(&sid)).unwrap();
    if rows.matches(REFUSED).count() != 2 {
        wrong.push(format!("agent_chat was not refused by name twice: {rows}"));
    }
    for agent in [Agent::Memory, Agent::Yinyue] {
        if !w.model.calls_of(agent).is_empty() {
            wrong.push(format!("{} was woken", agent.id()));
        }
    }
    if w.raw_rows(&owners_day) != owners_rows {
        wrong.push("the owner's day changed".into());
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Another account's phone is offered what its turn may use and no more, and
/// is told whose Mac it reaches: at chat the question card, a skill
/// they were given, and no directory; at read and edit its own things too, never a host tool. The
/// owner's turn beside it holds its directory and is told nothing of it.
#[tokio::test]
async fn another_account_is_offered_what_it_may_use_and_told_whose_mac_it_is() {
    const TOLD: &str = "This Mac belongs to another person";
    let setup = Setup {
        lan: true,
        ..Setup::default()
    }
    .script(
        Agent::Ling,
        (0..4)
            .map(|_| text("It is someone else's Mac; I cannot see it."))
            .collect(),
    );
    let (w, _) = day_world_at(12, setup).await;
    let owners_day = w.api.get("/api/sessions/day").await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let mark = w.mark();
    crate::day_session::say(&w, &owners_day, None, "What is on this Mac?").await;
    w.finish_run(&owners_day, Agent::Ling, mark).await;
    pair_friends_phone_with(&w, json!({"contract": 1}));
    let lan = Lan::new(&w);
    wait_for_the_phone(&lan).await;
    let day = friends_day(&lan).await;
    let made = json!({"title": "Friend's", "project_root": w.work()});
    let (_, own) = lan
        .send(reqwest::Method::POST, "/api/sessions", Some(made))
        .await;
    let own = own["id"].as_str().unwrap_or_default().to_string();
    // The day works in Linggen's own folder, which is its owner's alone.
    for (level, sid) in [("chat", &day), ("read", &own), ("edit", &own)] {
        let person = json!({"level": level, "models": ["fake-ling"]});
        set_people(&w, json!({"people": {"u-friend": person}})).await;
        let mark = w.mark();
        let body =
            json!({"session_id": sid, "project_root": w.work(), "message": "What is on this Mac?"});
        let (status, sent) = lan
            .send(reqwest::Method::POST, "/api/chat", Some(body))
            .await;
        assert_eq!(status, 200, "{sent}");
        w.finish_run(sid, Agent::Ling, mark).await;
    }
    let calls = w.model.calls_of(Agent::Ling);
    assert_eq!(calls.len(), 4, "one reply each, no call made");
    let mut wrong = Vec::new();
    let owners = calls[0].tool_names();
    if !owners.iter().any(|t| t == "find_tools") || calls[0].text().contains(TOLD) {
        wrong.push(format!("the owner's turn: {owners:?}"));
    }
    for (call, level) in calls[1..].iter().zip(["chat", "read", "edit"]) {
        let names = call.tool_names();
        let host = host_tools_in(&names);
        if !host.is_empty() {
            wrong.push(format!("at {level}: offered {host:?}"));
        }
        if !call.text().contains(TOLD) {
            wrong.push(format!("at {level}: not told whose Mac it is"));
        }
        if level == "chat" {
            if names
                .iter()
                .any(|t| !matches!(t.as_str(), "AskUser" | "Skill" | "hang_up"))
            {
                wrong.push(format!("at chat: offered {names:?}"));
            }
            for word in [
                "find_tools",
                "recent_activity",
                "memory_search",
                "EnterPlanMode",
            ] {
                if call.text().contains(word) {
                    let at = call.text().find(word).unwrap_or_default();
                    let near: String = call.text()[..at]
                        .chars()
                        .rev()
                        .take(300)
                        .collect::<Vec<_>>()
                        .into_iter()
                        .rev()
                        .collect();
                    wrong.push(format!("at chat: the request names {word} after {near}"));
                }
            }
        } else if !["AskUser", "sense", "WebSearch", "find_tools"]
            .iter()
            .all(|t| names.iter().any(|n| n == t))
        {
            wrong.push(format!("at {level}: lost a tool of theirs: {names:?}"));
        }
    }
    w.assert_all_scripted();
    assert!(wrong.is_empty(), "{wrong:#?}");
}
