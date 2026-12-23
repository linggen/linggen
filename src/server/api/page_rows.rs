//! A session's saved rows as a page reads them: the one place a kept row
//! (`ChatMsg`) becomes a history row. Every history route — a project's
//! chat, an app's, a mission's — answers with [`of_session`], so a mark is
//! added here once, never reader by reader.

use crate::engine::answer_refs::view::refs_for;
use crate::server::chat::run_calls;
use crate::server::person::Person;
use crate::server::ServerState;
use crate::state_fs::sessions::{ChatMsg, SessionMeta};
use serde_json::{json, Value};

/// A session's history: each row its meta and its words.
#[derive(serde::Serialize)]
pub(super) struct PageRows {
    messages: Vec<(Value, String)>,
    /// The sources and pictures the answers show (`answer_refs::view`).
    refs: serde_json::Map<String, Value>,
}

/// The rows of session `sid` shown to `asker`: none of a session they may
/// not enter (`day_session::rows_for_page`), nor of no session.
pub(super) async fn of_session(state: &ServerState, sid: &str, asker: &Person) -> PageRows {
    if sid.is_empty() {
        return PageRows {
            messages: Vec::new(),
            refs: Default::default(),
        };
    }
    let (kept, day) = crate::server::day_session::rows_for_page(&state.manager, sid, asker);
    let running = run_calls::session_running(&state.manager, sid).await;
    let mut messages = run_calls::with_run_calls(
        kept,
        running,
        |m, calls| shown_row(sid, &m, calls, day.as_ref()),
        |run| (run.meta(), String::new()),
    );
    // A notice said aloud while the person was away marks its run's reply.
    crate::server::resident::mark_rows(sid, messages.iter_mut().map(|(meta, _)| meta));
    let refs = refs_for(
        &state.manager.global_sessions,
        sid,
        messages.iter().map(|(_, words)| words.as_str()),
    );
    PageRows { messages, refs }
}

/// Row `m` of session `sid` as a page reads it, with the `calls` made before
/// it; `None` for a row no page shows. `day`: the session's meta when it is
/// a day, whose rows say the place they were written in.
fn shown_row(
    sid: &str,
    m: &ChatMsg,
    calls: &[run_calls::RunCall],
    day: Option<&SessionMeta>,
) -> Option<(Value, String)> {
    if m.is_observation
        || crate::engine::prompt::world::is_world_row(m)
        || crate::server::resident::is_engine_prompt(&m.from_id, &m.content)
    {
        return None;
    }
    let silent = crate::server::resident::is_silent_reply(&m.from_id, &m.content);
    if silent && calls.is_empty() && m.from_id != crate::engine::agent::COMPANION_AGENT_ID {
        return None;
    }
    let shown = match silent {
        true => String::new(),
        false => words(
            &m.from_id,
            crate::engine::tool_render::sanitize_message_for_ui(&m.from_id, &m.content)?,
        ),
    };
    let meta = crate::server::day_session::with_place(meta_of(m, silent), m, day);
    let meta = crate::state_fs::session_images::with_urls(meta, sid, &m.images);
    Some((
        run_calls::with_tools(meta, m.run_id.as_deref(), calls),
        shown,
    ))
}

/// What a row shows beyond its words, read off the row: who and when, and
/// each mark it has. One it has not is left out. The one wire read of a
/// row's offers (`ChatMsg::offers`, locked in `structure_lock_tests.rs`).
fn meta_of(m: &ChatMsg, silent: bool) -> Value {
    let mut meta = json!({
        "type": "message",
        "id": format!("msg-{}", m.timestamp),
        "from": m.from_id,
        "to": m.to_id,
        "ts": m.timestamp,
        "task_id": null,
    });
    for (key, value) in [
        ("client_id", &m.client_id),
        ("via", &m.via),
        ("via_note", &m.via_note),
    ] {
        if let Some(value) = value {
            meta[key] = value.as_str().into();
        }
    }
    // Said aloud and heard: the page draws its small mark.
    for (key, on) in [("silent", silent), ("heard", m.heard)] {
        if on {
            meta[key] = true.into();
        }
    }
    // Her offers on her line: the page draws them as buttons under it, in
    // the shape her bubble's cue carries them.
    let offers = m.offers.clone();
    if !offers.is_empty() {
        meta["offers"] = crate::server::ui_events::offer_buttons(offers);
    }
    meta
}

/// A row's words as a page reads them. A line of hers kept before
/// 2026-12-20 holds her offer labels as `[offer N: label]` text: they are
/// taken out here, so no surface shows the marker (a 3.0 phone reads
/// `content` raw). Anyone else's words are as they are.
fn words(from_id: &str, words: String) -> String {
    if from_id != crate::engine::agent::COMPANION_AGENT_ID || !words.contains("[offer ") {
        return words;
    }
    crate::server::resident::without_offer_markers(&words)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::perception::offer::{Offer, Shown};

    fn row(from: &str, content: &str) -> ChatMsg {
        let mut msg: ChatMsg = serde_json::from_value(serde_json::json!({
            "agent_id": from, "from_id": from, "to_id": "user",
            "content": content, "timestamp": 1, "is_observation": false,
        }))
        .unwrap();
        msg.offers = vec![Shown {
            label: "去灵田".into(),
            offer: Offer::Open {
                skill: "lingjing".into(),
                view: Some("lingtian".into()),
            },
        }];
        msg
    }

    #[test]
    fn her_buttons_ride_the_meta_in_the_cues_shape() {
        let meta = meta_of(&row("yinyue", "熟了。"), false);
        assert_eq!(
            meta["offers"],
            serde_json::json!([{ "label": "去灵田", "kind": "open", "skill": "lingjing", "tool": null, "args": null, "tier": null, "view": "lingtian" }])
        );
        assert!(meta.get("heard").is_none());
        let mut plain = row("yinyue", "x");
        plain.offers.clear();
        assert_eq!(
            meta_of(&plain, false),
            json!({ "type": "message", "id": "msg-1", "from": "yinyue", "to": "user", "ts": 1, "task_id": null }),
            "a row with nothing to mark carries nothing"
        );
    }

    #[test]
    fn an_old_row_of_hers_loses_its_markers_and_no_one_elses_words_change() {
        let old = "Your Mac is nearly full. [offer 1: Open Files]";
        assert_eq!(words("yinyue", old.to_string()), "Your Mac is nearly full.");
        assert_eq!(
            words("user", old.to_string()),
            old,
            "a person's words are theirs"
        );
        assert_eq!(words("yinyue", "Just a line.".to_string()), "Just a line.");
    }
}
