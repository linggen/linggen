use crate::server::{ServerEvent, ServerState};
use axum::{
    extract::{Query, State},
    http::StatusCode,
    response::IntoResponse,
    Json,
};
use std::path::PathBuf;
use std::sync::Arc;

use super::types::{
    AskUserResponseRequest, ClearChatRequest, CompactChatRequest, CompactConfigRequest,
    SystemPromptQuery,
};
use crate::engine::session_spec::Driver;
use crate::engine::ActivationMode;

pub(crate) async fn clear_chat_history_api(
    State(state): State<Arc<ServerState>>,
    Json(req): Json<ClearChatRequest>,
) -> impl IntoResponse {
    let session_id = req
        .session_id
        .clone()
        .unwrap_or_else(|| "default".to_string());
    // Clear ends the session's background shells and subagents (silently).
    crate::engine::background::end_session(&state.manager, &session_id).await;
    // project_root not needed — chat history is stored globally by session ID.
    // Skipping canonicalize avoids failures when the project directory is deleted.
    match state
        .manager
        .global_sessions
        .clear_chat_history(&session_id)
    {
        Ok(removed) => {
            // An old Claude session also loses what could bring the cleared
            // conversation back (its resume pointer, its subagents' records).
            if state
                .manager
                .global_sessions
                .get_session_meta(&session_id)
                .ok()
                .flatten()
                .is_some_and(|m| m.is_old_claude())
            {
                state.manager.global_sessions.forget_old_claude_files(&session_id);
            }
            if state.tasks.forget(&session_id) {
                crate::server::tasks::emit(&state, &session_id);
            }
            // Clear in-memory chat history for this session's engine.
            // Clone the engine out and drop the map guard before waiting on
            // it: the engine lock is held for a whole turn, and holding the
            // map meanwhile would stall every other session's lookup.
            for engine_mutex in state.manager.session_engines_of(&session_id).await {
                let mut engine = engine_mutex.lock().await;
                super::thread::forget(&mut engine);
                engine.forget_observations();
            }
            let _ = state.events_tx.send(ServerEvent::StateUpdated);
            Json(serde_json::json!({ "removed": removed })).into_response()
        }
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

pub(crate) async fn get_system_prompt_api(
    State(state): State<Arc<ServerState>>,
    Query(query): Query<SystemPromptQuery>,
) -> impl IntoResponse {
    let sid = query.session_id.as_deref().unwrap_or("default");
    // Resolve a usable filesystem root. Try, in order:
    //   1. The query's `project_root` (when non-empty) — usually what the UI sends.
    //   2. The session's stored `cwd` / `project` — for skill-embed sessions
    //      that send empty project_root.
    //   3. `"/"` — last-resort sentinel that always canonicalizes.
    // The person need not mend a stale root to export the prompt.
    // As a line typed there now finds it: a run's session answers with Ling.
    let session_meta = state
        .manager
        .global_sessions
        .get_session_meta(sid)
        .ok()
        .flatten()
        .map(|meta| super::hands::as_typed(&state.manager, meta).0);
    // An existing session's own cwd first: where its turns stand.
    let mut candidates: Vec<String> = Vec::new();
    if let Some(ref m) = session_meta {
        candidates.push(m.cwd.clone());
        if let Some(proj) = m.project.as_deref().filter(|s| !s.is_empty()) {
            candidates.push(proj.to_string());
        }
    }
    let q_root = query.project_root.trim();
    if !q_root.is_empty() {
        candidates.push(q_root.to_string());
    }
    candidates.push("/".to_string());
    let root = candidates
        .iter()
        .find_map(|p| PathBuf::from(p).canonicalize().ok())
        .unwrap_or_else(|| PathBuf::from("/"));

    // `agent_id=` selects the member whose prompt to preview. None named
    // (or a frontend that serialized "no agent"): the session's default
    // responder, the one a message naming nobody reaches.
    // Where the page's turn would stand: the page's app, else the session's
    // own (`TurnPlace::of_request`, as a chat turn asks it).
    let place = crate::engine::turn_place::TurnPlace::of_request(query.skill_name.as_deref(), session_meta.as_ref());
    let members = match &session_meta {
        Some(meta) => {
            let skill = match place.skill.as_deref() {
                Some(name) => state.manager.skills.get_skill(name).await,
                None => None,
            };
            super::members::effective(meta, skill.as_ref())
        }
        None => super::members::default_members(None),
    };
    let default = super::members::default_responder(&members);
    let agent_id = match query.agent_id.trim() {
        "" | "undefined" | "null" => default.as_str(),
        other => other,
    };

    // Build the prompt on a throwaway engine instead of locking the live one.
    // The live engine holds its lock for the duration of an agent turn —
    // long enough for the control-channel RPC (30s) to time out and leave the
    // Copy-System-Prompt button silently unusable. A fresh engine yields the
    // same prompt without touching live state.
    let not_found = || {
        (
            StatusCode::NOT_FOUND,
            format!("Agent '{}' not found", agent_id),
        )
            .into_response()
    };
    let Ok(mut engine) = state.manager.spawn_delegation_engine(&root, agent_id).await else {
        return not_found();
    };
    // A person's turn: the session's spec under the owner policy, as the
    // chat path applies it — the same creator rule a real turn follows (a
    // skill's session gets no core block and no memory protocol), and the
    // world as its creator decides.
    export_spec(session_meta.as_ref(), &place).driven_by(query.driver).apply(&mut engine);
    // The turn shown is one a person's words start: whose tools the
    // companion holds hangs on it (`turn_place::toolset`).
    engine.begin_turn(super::turn_start::TurnStart::Person.settings(Default::default()));
    // Seated as the member it is, on the model it runs on there.
    let at = session_meta.as_ref().map(|m| (m.id.as_str(), &place));
    seat_for_export(&state, &mut engine, (&root, at), &members, agent_id).await;

    // Apply the session-bound skill so the exported prompt matches what the
    // model actually sees during a chat turn. Without this, the export shows a
    // "cold engine" view missing SKILL.md.
    if let Some(meta) = session_meta {
        engine.withhold_session_tools(&state.manager.global_sessions, Some(&meta.id));
        // A place's folder is kept by session: unnamed, it would not be the
        // app's. The folders are this throwaway engine's own.
        engine.tools.builtins.set_session_id(Some(meta.id.clone()));
        // The page's place, entered as a real turn enters it (its memory
        // index, its tools, its SKILL.md, its folder).
        let skill = crate::engine::turn_place::skill_at(&state.manager, &meta.id, &place).await;
        engine.enter_place(place, skill, ActivationMode::Export).await;
    }

    export_prompt(engine)
}

/// The spec the export's engine is given: a turn typed at `place` of the
/// session under the owner policy; with no session, an unclaimed one's.
fn export_spec(
    meta: Option<&crate::state_fs::sessions::SessionMeta>,
    place: &crate::engine::turn_place::TurnPlace,
) -> crate::engine::session_spec::SessionSpec {
    use crate::engine::session_spec::{Memory, SessionSpec};
    let owner = super::policy::turn_policy(super::policy::TurnBy::Export);
    let Some(meta) = meta else {
        return SessionSpec::unclaimed(None).typed(owner, Memory::Full, None);
    };
    let turn_owner = super::turn_place::turn_creator(place);
    SessionSpec::of(meta).typed(owner, Memory::of_turn(turn_owner), None)
}

/// Seat the export's engine as its turn is seated (`members::seat_of`, at
/// `at`: the session and the place the page stands in); the companion gets
/// her Pet tuning; each runs on the model it has in the session.
async fn seat_for_export(
    state: &Arc<ServerState>,
    engine: &mut crate::engine::AgentEngine,
    (root, at): (&std::path::Path, Option<(&str, &crate::engine::turn_place::TurnPlace)>),
    members: &[crate::state_fs::sessions::SessionMember],
    agent_id: &str,
) {
    let home = crate::engine::turn_place::TurnPlace::home();
    let (sid, place) = at.unwrap_or(("", &home));
    // The lead is read as a turn's seat reads it: from the session's own
    // members (`handler::seat_member`).
    let seated = match at {
        Some(_) => super::members::as_typed(&state.manager, sid).await,
        None => members.to_vec(),
    };
    let seat = super::members::seat_of(&state.manager, root, &seated, agent_id, sid, place).await;
    if seat.is_some() {
        engine.seat_at(seat);
    }
    if super::members::is_companion(agent_id) {
        let pet = state.manager.get_config_snapshot().await.pet;
        crate::server::resident::tune_companion(engine, &pet);
    }
    let member = members
        .iter()
        .find(|m| m.id == agent_id)
        .cloned()
        .unwrap_or_else(|| crate::state_fs::sessions::SessionMember::new(agent_id));
    // A preview, not a turn: the model `members::model_of` names, for the
    // asker the export's own policy has (the owner's).
    let by = engine.asked_by();
    let Some(choice) = super::members::model_of(&state.manager, root, &member, by.asker()).await else {
        return;
    };
    engine.run_on(&choice, "prompt preview").await;
}

/// The prompt and tools `engine` would send, as the export shows them.
fn export_prompt(mut engine: crate::engine::AgentEngine) -> axum::response::Response {
    // Preview, not a turn: this export renders the prompt for a human to read,
    // and rendering the doorbell is what marks it read. Without this, clicking
    // "Copy System Prompt" makes the next real turn say "nothing new since you
    // last looked" about things the agent was never told.
    let (messages, allowed_tools, _) = engine.prepare_loop_messages(
        "(export)",
        true,
        crate::engine::prompt::PromptPurpose::Preview,
    );
    let system_prompt = messages
        .first()
        .map(|m| m.content.clone())
        .unwrap_or_default();
    // What rides beside the turn rather than in the system prompt — the
    // world block, the room — as the model gets it on a turn built now.
    let beside_turn: Vec<String> = messages
        .iter()
        .skip(1)
        .filter(|m| m.role == "system")
        .map(|m| m.content.clone())
        .collect();
    // A live voice's service is no chat provider, and no model is named. Its
    // tools are the plain `{name, description, parameters}` a page hands to
    // the service's own wrapping.
    if engine.session_spec().driver == Driver::LiveVoice {
        let tools = engine.tools_for_a_voice(allowed_tools.as_ref());
        return Json(serde_json::json!({
            "system_prompt": system_prompt,
            "beside_turn": beside_turn,
            "tools": tools,
            "driver": Driver::LiveVoice,
        }))
        .into_response();
    }
    // Tool schemas are delivered to the model via the native function-calling
    // `tools` API parameter — not embedded in the system prompt text. Expose
    // them alongside so the debug export shows the full model-facing surface.
    //
    // Provider-aware: route through the same `wire_tool_def` each provider
    // uses on the live request path. Single source of truth — the export
    // shape matches the wire shape exactly. Falls back to the canonical
    // OpenAI-nested form if the model_id isn't registered (rare).
    let canonical_tools = engine.offered_tool_definitions(allowed_tools.as_ref());
    let provider = engine
        .model_manager
        .provider_name(&engine.model_id)
        .unwrap_or("ollama");
    let tools: Vec<serde_json::Value> = canonical_tools
        .iter()
        .filter_map(|t| match provider {
            "ollama" => crate::provider::ollama::wire_tool_def(t),
            "anthropic" => crate::provider::anthropic::wire_tool_def(t),
            // Every other provider speaks the OpenAI-compatible API.
            _ => crate::provider::openai::wire_tool_def(t),
        })
        .collect();
    Json(serde_json::json!({
        "system_prompt": system_prompt,
        "beside_turn": beside_turn,
        "tools": tools,
        "provider": provider,
        "model_id": engine.model_id,
    }))
    .into_response()
}

/// `/compact`: the session's one summary, now (`compact_rows`). Every
/// member's cached thread starts over from it on its next turn.
pub(crate) async fn compact_chat_api(
    State(state): State<Arc<ServerState>>,
    Json(req): Json<CompactChatRequest>,
) -> impl IntoResponse {
    let session_id = req
        .session_id
        .clone()
        .unwrap_or_else(|| "default".to_string());
    if state
        .manager
        .global_sessions
        .get_session_meta(&session_id)
        .ok()
        .flatten()
        .is_some_and(|m| m.is_old_claude())
    {
        return (StatusCode::GONE, crate::server::old_claude::READ_ONLY).into_response();
    }
    let root = match PathBuf::from(&req.project_root).canonicalize() {
        Ok(r) => r,
        Err(e) => return (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    };
    let _turn = state.manager.session_turn(&session_id).lock_owned().await;
    let members = super::members::of_session(&state.manager, &session_id).await;
    // The summary is a call on this Mac's model: a household person's session
    // is summarized on the models the owner gave them, and only while their
    // turns may start (`people::turn_refusal`).
    let given = match crate::server::people::household_person_of_session(&state, &session_id) {
        Some(person) => {
            if let Some(why) = crate::server::people::turn_refusal(&state, &person).await {
                return Json(serde_json::json!({ "status": why.status(), "session_id": session_id })).into_response();
            }
            Some(crate::server::people::current().ceiling_of(&person, &[]).models)
        }
        None => None,
    };
    let by = crate::engine::model_choice::AskedBy::of(given);
    let Some(models) = super::compact_rows::session_models(&state.manager, &root, &members, by.asker()).await
    else {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            "no model to summarize with",
        )
            .into_response();
    };
    let focus = req.focus.clone().filter(|f| !f.is_empty()).or_else(|| {
        state
            .manager
            .global_sessions
            .get_session_meta(&session_id)
            .ok()
            .flatten()
            .and_then(|m| m.compact_focus)
    });
    let result = super::compact_rows::compact_session(
        &state.manager,
        &session_id,
        &models,
        focus.as_deref(),
    )
    .await;
    if result.is_some() {
        for engine in state.manager.session_engines_of(&session_id).await {
            let mut engine = engine.lock().await;
            super::thread::forget(&mut engine);
            engine.forget_observations();
        }
    }
    let _ = state.events_tx.send(ServerEvent::StateUpdated);

    match result {
        Some(summary) => {
            let referenced_files: Vec<String> = extract_file_references(&summary)
                .into_iter()
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .collect();
            Json(serde_json::json!({
                "compacted": true,
                "summary": summary,
                "referenced_files": referenced_files,
            }))
            .into_response()
        }
        None => Json(serde_json::json!({
            "compacted": false,
            "summary": "Nothing to compact — context is too small.",
        }))
        .into_response(),
    }
}

/// Set the per-session auto-compaction threshold and/or focus hint. Applied
/// to the live engine when one exists and persisted to session.yaml either
/// way, so ordering against the chat path's engine creation doesn't matter —
/// skills replay this call on iframe load (same pattern as runtime grants).
///
/// Both fields are independently optional:
/// - `threshold: Some(f)` overrides the default trigger (the window less a headroom).
/// - `threshold: None` keeps whatever override is currently active (no-op for that field).
/// - `focus: Some(s)` sets the per-session summarization focus hint.
/// - `focus: None` keeps whatever focus is currently active.
///
/// An empty `focus` clears it; nothing clears a `threshold`.
pub(crate) async fn compact_config_api(
    State(state): State<Arc<ServerState>>,
    Json(req): Json<CompactConfigRequest>,
) -> impl IntoResponse {
    let session_id = req
        .session_id
        .clone()
        .unwrap_or_else(|| "default".to_string());
    if crate::server::day_session::is_day(&session_id) {
        return days_compaction();
    }

    // Never create an engine here: engine creation belongs to the chat path,
    // which knows the session's real project root. Creating one from this
    // out-of-band call could pin the session to the wrong workspace. The
    // change is merged into session.yaml first (engine creation re-applies
    // it, agent/mod.rs), then a live engine takes what was kept.
    let kept = state.manager.global_sessions.update_compact_config(
        &session_id,
        req.threshold.map(|t| t.clamp(0.1, 0.99)),
        req.focus,
    );
    let (threshold, focus) = match kept {
        Ok(kept) => kept,
        Err(e) => {
            let status = match state.manager.global_sessions.get_session_meta(&session_id) {
                Ok(Some(_)) => StatusCode::INTERNAL_SERVER_ERROR,
                _ => StatusCode::NOT_FOUND,
            };
            return (status, Json(serde_json::json!({ "error": e.to_string() }))).into_response();
        }
    };
    // Each live engine takes the pair as the file holds it now, read under
    // the engine's lock: two changes at once leave it as they left the file.
    let store = &state.manager.global_sessions;
    for arc in state.manager.session_engines_of(&session_id).await {
        let mut engine = arc.lock().await;
        if let Ok(Some(meta)) = store.get_session_meta(&session_id) {
            engine.set_compaction(meta.compact_threshold, meta.compact_focus);
        }
    }

    Json(serde_json::json!({
        "ok": true,
        "threshold": threshold,
        "focus": focus,
    }))
    .into_response()
}

/// The day's session is every place's: a page's compaction settings set
/// nothing there — one app does not steer the summary of the whole day. The
/// day compacts at the global threshold, steered by the standing
/// `agent.compact_instructions` (`compaction::summary_prompt`), and a
/// `/compact <focus>` adds its focus for that one summary. It answers
/// success, so a page needs no change.
fn days_compaction() -> axum::response::Response {
    Json(serde_json::json!({ "ok": true, "threshold": null, "focus": null })).into_response()
}

/// Extract file paths referenced in message content (e.g. from Read/Edit/Write tool calls).
fn extract_file_references(content: &str) -> Vec<String> {
    let mut files = Vec::new();
    for line in content.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed
            .strip_prefix("Reading file ")
            .or_else(|| trimmed.strip_prefix("Editing file "))
            .or_else(|| trimmed.strip_prefix("Writing file "))
            .or_else(|| trimmed.strip_prefix("Read "))
            .or_else(|| trimmed.strip_prefix("Edit "))
            .or_else(|| trimmed.strip_prefix("Write "))
        {
            let path = rest
                .split_whitespace()
                .next()
                .unwrap_or("")
                .trim_matches('`');
            if !path.is_empty() {
                files.push(path.to_string());
            }
        }
        // Match file_path patterns from tool JSON.
        if let Some(start) = trimmed.find("file_path") {
            if let Some(colon) = trimmed[start..].find(':') {
                let after = trimmed[start + colon + 1..]
                    .trim()
                    .trim_matches('"')
                    .trim_matches(',');
                if !after.is_empty() && (after.contains('/') || after.contains('.')) {
                    files.push(after.to_string());
                }
            }
        }
    }
    files
}

pub(crate) async fn ask_user_response_handler(
    State(state): State<Arc<ServerState>>,
    Json(req): Json<AskUserResponseRequest>,
) -> impl IntoResponse {
    // A question someone may not answer stays pending for the one who may,
    // and looks exactly like an unknown id.
    let may = |entry: &crate::engine::tools::PendingAskUser| {
        if !may_answer(&state.manager.global_sessions, entry.session_id.as_deref(), &req.user_type, req.user_id.as_deref()) {
            return Err(());
        }
        // Before the waiting run hears them, so nothing it says comes first.
        keep_words(&state, entry, &req.answers);
        Ok(req.answers)
    };
    use crate::engine::tool_exec::{answer_card, NotAnswered};
    match answer_card((&state.pending_ask_user, &state.events_tx), &req.question_id, may).await {
        Ok(()) => Json(serde_json::json!({ "status": "ok" })).into_response(),
        Err(NotAnswered::Unknown | NotAnswered::Refused(())) => (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "error": "Unknown question_id" })),
        )
            .into_response(),
        Err(NotAnswered::Expired) => (
            StatusCode::GONE,
            Json(serde_json::json!({ "error": "Question already expired" })),
        )
            .into_response(),
    }
}

/// The words a person typed to a question of hers (in the message box while
/// it is open, or in the card's own field) are a line of theirs: kept and
/// shown as any line they type, live and after a reload. A picked option
/// stays the card's, and a permission card's answer is no line of the chat.
/// She reads the answer in her tool's result; this row is beside it.
fn keep_words(
    state: &ServerState,
    entry: &crate::engine::tools::PendingAskUser,
    answers: &[crate::engine::tools::AskUserAnswer],
) {
    let permission = |q: &crate::engine::tools::AskUserQuestion| q.permission.is_some() || q.header == "Permission";
    if entry.sender.is_closed() || entry.questions.iter().any(permission) {
        return;
    }
    let typed: Vec<&str> = answers.iter().filter_map(|a| a.custom_text.as_deref()).map(str::trim).filter(|t| !t.is_empty()).collect();
    if typed.is_empty() {
        return;
    }
    let line = super::helpers::Sent {
        agent_id: entry.agent_id.clone(),
        from: "user".to_string(),
        words: typed.join("\n"),
        client_id: None,
        via: None,
        via_note: None,
        images: Vec::new(),
    };
    super::helpers::persist_sent(&state.manager.global_sessions, &state.events_tx, entry.session_id.as_deref(), &line, false);
}

/// One rule for every widget — native AskUser, SDK permission, folder trust:
/// the owner and the owner's paired devices answer anything; a proxy-room
/// consumer answers only in a session it created; nobody else answers.
pub(super) fn may_answer(
    sessions: &crate::state_fs::sessions::SessionStore,
    session_id: Option<&str>,
    user_type: &str,
    user_id: Option<&str>,
) -> bool {
    // A question in a day is its own person's to answer.
    if session_id.is_some_and(|sid| !crate::server::day_session::may_enter(sid, &crate::server::person::Person::from_wire(user_id))) {
        return false;
    }
    match user_type {
        "owner" | "paired" => true,
        "consumer" => session_id
            .and_then(|sid| sessions.get_session_meta(sid).ok().flatten())
            .and_then(|meta| meta.user_id)
            .is_some_and(|owner| Some(owner.as_str()) == user_id),
        _ => false,
    }
}

/// Return any pending AskUser questions so the UI can restore the widget
/// after navigating away and back, or after a page refresh.
/// A question in a day is listed only to its own person (`user_id`, which
/// the channel and the LAN gate set).
pub(crate) async fn pending_ask_user_handler(
    State(state): State<Arc<ServerState>>,
    axum::extract::Query(asker): axum::extract::Query<crate::server::day_session::Asker>,
) -> impl IntoResponse {
    let pending = state.pending_ask_user.lock().await;
    let theirs = |sid: Option<&str>| {
        sid.is_none_or(|sid| crate::server::day_session::may_enter(sid, &crate::server::person::Person::from_wire(asker.user_id.as_deref())))
    };
    let items: Vec<serde_json::Value> = pending
        .iter()
        .filter(|(_, entry)| theirs(entry.session_id.as_deref()))
        .map(|(qid, entry)| crate::server::ui_events::pending_ask(qid, entry, &state.manager))
        .collect();
    Json(serde_json::json!(items))
}

#[cfg(test)]
mod tests {
    use super::may_answer;

    #[test]
    fn only_the_owner_side_or_the_sessions_own_consumer_answers_a_widget() {
        let dir = tempfile::tempdir().unwrap();
        let store = crate::state_fs::sessions::SessionStore::with_sessions_dir(dir.path().into());
        let mut room = crate::state_fs::sessions::SessionMeta { id: "sess-1-room".into(), ..Default::default() };
        room.user_id = Some("room-user".into());
        store.add_session(&room).unwrap();
        let owners = crate::state_fs::sessions::SessionMeta { id: "sess-2-owner".into(), ..Default::default() };
        store.add_session(&owners).unwrap();
        for who in ["owner", "paired"] {
            assert!(may_answer(&store, Some(&owners.id), who, None));
        }
        assert!(may_answer(
            &store,
            Some(&room.id),
            "consumer",
            Some("room-user")
        ));
        assert!(!may_answer(
            &store,
            Some(&room.id),
            "consumer",
            Some("someone")
        ));
        assert!(!may_answer(
            &store,
            Some(&owners.id),
            "consumer",
            Some("room-user")
        ));
        assert!(!may_answer(&store, None, "consumer", Some("room-user")));
        assert!(!may_answer(&store, Some(&owners.id), "pairing", None));
    }
}
