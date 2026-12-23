//! Her rolling session: one per day, a fresh segment when the day's thread
//! nears its context limit, seeded with where the last one left off.

use crate::state_fs::RowAuthor;
use super::*;

/// Whether `session_id` is one of her own rolling sessions.
pub(crate) fn is_own_session(session_id: &str) -> bool {
    crate::engine::session_spec::is_companion_thread(session_id)
}

/// Pick Yinyue's current rolling session id: one per calendar day, rolling to an
/// extra segment when the active day's live engine nears its context limit. A
/// fresh day (or an unloaded session) always has headroom; continuity across
/// rolls rides shared memory, not the transcript.
///
/// With the daily session on, her thread is the day's session
/// (`server::day_session`): she is seated there with Ling.
pub(super) async fn resolve_current_session(state: &Arc<ServerState>) -> String {
    if let Some(day) = crate::server::day_session::day_for(&state.manager, &crate::server::person::owner(), None).await {
        return day;
    }
    let today = crate::days::calendar_today();
    let base = format!("{}-{today}", yinyue_session_prefix());
    let mut seg = 1usize;
    loop {
        let sid = if seg == 1 {
            base.clone()
        } else {
            format!("{base}-{seg}")
        };
        // A segment another account made at this Mac is not hers here: the
        // next one is (`day_session::may_enter`).
        let theirs = crate::server::day_session::may_enter(&sid, &crate::server::person::owner());
        let full = !theirs
            || state
                .manager
                .session_context_fraction(&sid)
                .await
                .map(|f| f >= ROLL_TOKEN_FRACTION)
                .unwrap_or(false);
        if !full || seg >= 50 {
            return sid;
        }
        seg += 1;
    }
}

/// Create the session in the store (meta + empty transcript) if it doesn't exist
/// yet, so it persists and lists like any other session.
pub(super) fn ensure_session_exists(state: &Arc<ServerState>, sid: &str, root: &std::path::Path) {
    let exists = state
        .manager
        .global_sessions
        .get_session_meta(sid)
        .map(|m| m.is_some())
        .unwrap_or(false);
    if exists {
        return;
    }
    let label = sid
        .strip_prefix(&format!("{}-", yinyue_session_prefix()))
        .unwrap_or(sid);
    let meta = crate::state_fs::sessions::SessionMeta {
        id: sid.to_string(),
        title: format!("Yinyue · {label}"),
        created_at: crate::util::now_ts_secs(),
        creator: "agent".to_string(),
        cwd: root.to_string_lossy().to_string(),
        title_locked: true,
        withheld_tools: Vec::new(),
        model_fallback: None,
        effort: None,
        // Her daily thread is hers: she is its one member and its lead.
        agents: vec![crate::state_fs::sessions::SessionMember::new(YINYUE_AGENT)],
        ..Default::default()
    };
    if let Err(e) = state.manager.global_sessions.add_session(&meta) {
        tracing::warn!("[yinyue] could not create session {sid}: {e}");
    }
}

/// When this is the very first turn of a freshly rolled session (engine empty
/// AND no persisted history), seed a one-line "Previously" note from the prior
/// Yinyue session's last spoken line so a thread mid-flight doesn't snap across
/// a day/size roll.
pub(super) fn seed_previously_if_fresh(
    state: &Arc<ServerState>,
    engine: &mut crate::engine::AgentEngine,
    session_id: &str,
) {
    if !engine.chat_history.is_empty() {
        return; // engine already warm this process
    }
    let store = &state.manager.global_sessions;
    // Non-empty persisted history → existing session that restore will
    // rehydrate, not a fresh roll. (`unwrap_or(true)` errs toward "don't seed".)
    if store
        .get_chat_history(session_id)
        .map(|h| !h.is_empty())
        .unwrap_or(true)
    {
        return;
    }
    let Some(prev_line) = last_spoken_line(state, session_id) else {
        return;
    };
    crate::server::chat::thread::add(
        engine,
        crate::message::ChatMessage::new("system", format!("Before today, the last thing you said to them: {prev_line}\nThe rest of that day is read with past_talk, when you have it.")),
    );
}

/// The last spoken (assistant) line from the most recent *other* Yinyue session.
pub(super) fn last_spoken_line(state: &Arc<ServerState>, current_sid: &str) -> Option<String> {
    let store = &state.manager.global_sessions;
    let mut sessions = store.list_sessions().ok()?;
    let kind = thread_kind(current_sid);
    sessions.retain(|m| thread_kind(&m.id) == kind && m.id != current_sid);
    sessions.retain(|m| crate::server::day_session::may_enter_kept(m, &crate::server::person::owner()));
    sessions.sort_by_key(|m| std::cmp::Reverse(m.created_at));
    for meta in sessions {
        let Ok(history) = store.get_chat_history(&meta.id) else {
            continue;
        };
        let line = history.iter().rev().find(|m| {
            !m.is_observation
                && !matches!(
                    m.author(),
                    RowAuthor::Person
                        | RowAuthor::System
                        | RowAuthor::World
                        | RowAuthor::MemoryStart
                        | RowAuthor::Agent("memory")
                )
                && !m.content.trim().is_empty()
        });
        if let Some(m) = line {
            let line = m.content.trim();
            let capped: String = if line.chars().count() > 240 {
                line.chars().take(240).collect::<String>() + "…"
            } else {
                line.to_string()
            };
            return Some(capped);
        }
    }
    None
}

/// Which of her threads `session_id` is: a day's session, one of her own
/// rolling ones, or neither. A fresh thread is seeded from the last of its
/// own kind.
fn thread_kind(session_id: &str) -> Option<bool> {
    if crate::state_fs::day_session::is_day_session(session_id) {
        return Some(true);
    }
    session_id
        .starts_with(&yinyue_session_prefix())
        .then_some(false)
}

#[cfg(test)]
mod tests {
    use super::is_own_session;

    #[test]
    fn her_rolling_sessions_are_hers_and_an_apps_chat_is_not() {
        assert!(is_own_session("sess-yinyue-2026-09-24"));
        assert!(is_own_session("sess-yinyue-2026-09-24-2"));
        assert!(!is_own_session("sess-lingjing-1758700000"));
        assert!(!is_own_session("sess-yinyuex-1"));
    }

    /// One message, one run. The turn core begins and finishes the run it
    /// executes (`run_loop_with_tracking`); a caller that also began one
    /// wrapped it in a second "running" row (yinyue01 + yinyue02 for one
    /// `@银月 你好`, 2026-09-24), and the chat's stop could cancel the outer
    /// one, which the engine never checks.
    #[test]
    fn her_turns_leave_the_run_to_the_turn_core() {
        for (file, src) in [
            ("turn.rs", include_str!("turn.rs")),
            ("triggers.rs", include_str!("triggers.rs")),
        ] {
            let calls = src.matches(concat!(".begin_agent_run", "(")).count();
            assert_eq!(calls, 0, "{file} begins a run around the turn core");
        }
    }
}
