//! One turn of hers, through the shared turn-core, on her model: on her own
//! rolling thread, or — woken by an app moment — at the app chat's table as
//! one of its members.

use super::*;

/// Run one Yinyue turn on her current rolling session and return her final line
/// (trimmed; `None` if she produced no text). The single place that drives the
/// Yinyue agent — used by the event-reactive watch above and by the "talk to
/// her" endpoint (`api::yinyue::chat_handler`).
///
/// She is an ordinary session running the `yinyue` agent: the turn goes through
/// the **shared turn-core** (`chat::run_session_turn`), so she gets the same
/// persistence, restart-reload, auto-recall, capture, and compaction as Ling.
/// The only Yinyue-specific bits are the rolling session id, the spoken output
/// (handled by callers via `emit_speak`), and her narrow tool list (`yinyue.md`).
pub(crate) async fn run_yinyue_turn(
    state: &Arc<ServerState>,
    task: String,
    origin: Origin,
) -> Option<Turned> {
    run_home(state, task, crate::server::chat::TurnStart::at_her_door(origin), TurnBounds::Open, None, None).await
}

/// A person's words to her avatar, typed or spoken (`start`:
/// `TurnStart::at_her_avatar`), on her own thread. `heard`: the words as
/// heard, when they were spoken — what a relayed answer to a waiting question
/// is weighed against (`start` keeps them only for a spoken turn).
pub(crate) async fn run_avatar_turn(
    state: &Arc<ServerState>,
    task: String,
    start: crate::server::chat::TurnStart,
    heard: Option<String>,
) -> Option<Turned> {
    run_home(state, task, start, TurnBounds::Open, None, heard).await
}

/// Her turn woken by an app moment: her line is all she gives — spoken — or
/// SILENT. She reaches no other agent from it ([`TurnBounds::Sealed`]). `table`:
/// the app chat the moment names — her turn runs there, a member at its
/// table, reading its whole thread, and her line is a row of it (a moment is
/// a turn like any other, `doc/session.md`). `None`: on her own
/// thread. `language`: the app's own, when it named one — her line is in it.
pub(crate) async fn run_moment_turn(
    state: &Arc<ServerState>,
    (task, table): (String, Option<super::Table>),
    origin: Origin,
    language: Option<String>,
) -> Option<Turned> {
    match table {
        Some(table) => run_at_table(state, table, task, origin, language).await,
        None => run_home(state, task, crate::server::chat::TurnStart::at_her_door(origin), TurnBounds::Sealed, language, None).await,
    }
}

/// What a turn of hers may reach past her own line.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum TurnBounds {
    /// Her ordinary turns: she may message another agent (`agent_chat`).
    Open,
    /// An app moment: she speaks, or is SILENT. The one exchange with an
    /// app's agent is the moment's `converse` path, never hers to start — a
    /// message from her lands in the app's chat and wakes that agent
    /// (2026-09-24: an idle moment's turn relayed its kickoff to Ling, which
    /// started her loop in the Lingjing chat).
    Sealed,
    /// A quiet turn (a glance, a woken note): it reads proven read-only
    /// senses and keeps her own notes ([`QUIET_TOOLS`]), nothing else.
    SpeakOnly,
}

/// The tools a sealed turn withholds: the ones that reach another agent.
const SEALED_WITHHOLDS: &[&str] = &["agent_chat"];

/// Everything a quiet turn — a glance, a woken note — may use: it may speak
/// and ask, never act. Two senses that only read, and her own notes, which
/// change nothing but what she sees next time.
pub(super) const QUIET_TOOLS: &[&str] = &["sense", "recent_activity", "note_write", "note_done"];

/// The tools withheld from a turn with this reach.
pub(super) fn withheld_for(reach: TurnBounds) -> std::collections::HashSet<String> {
    match reach {
        TurnBounds::Open => Default::default(),
        TurnBounds::Sealed => SEALED_WITHHOLDS.iter().map(|t| t.to_string()).collect(),
        TurnBounds::SpeakOnly => Default::default(),
    }
}

/// Her turn on her own rolling thread, with the given reach.
pub(super) async fn run_home(
    state: &Arc<ServerState>,
    task: String,
    start: crate::server::chat::TurnStart,
    reach: TurnBounds,
    language: Option<String>,
    heard: Option<String>,
) -> Option<Turned> {
    let origin = start.origin();
    let root = her_root();

    // Pet settings (Settings → General → Pet). Disabled → she doesn't run at all.
    let pet = state.manager.get_config_snapshot().await.pet;
    if !pet.enabled || !here(state).await {
        return None;
    }

    // Rolling session: one per day, segmented when a day's thread fills up.
    let session_id = resolve_current_session(state).await;
    ensure_session_exists(state, &session_id, &root);
    crate::server::day_session::seat_her(&state.manager, &session_id).await;

    let language = language_of_turn(state, &session_id, origin, language).await;
    // Her own thread holds no skill: home.
    let place = crate::server::chat::turn_place::of_session_id(&state.manager, &session_id);
    let turn = Turn {
        session_id,
        root,
        reach,
        home: true,
        language,
        heard,
        place,
    };
    run_at(state, &turn, &pet, task, start).await
}

/// The place her turn at `table` stands in: in a day's session the app the
/// moment came from, elsewhere the session's own.
pub(super) fn table_place(state: &Arc<ServerState>, table: &super::Table) -> crate::engine::turn_place::TurnPlace {
    let meta = state.manager.global_sessions.get_session_meta(&table.session).ok().flatten();
    match crate::server::day_session::is_day(&table.session) {
        true => crate::engine::turn_place::TurnPlace::of_request(table.app.as_deref(), meta.as_ref()),
        false => crate::engine::turn_place::TurnPlace::of_session(meta.as_ref()),
    }
}

/// Her moment turn at an app chat's table: seated there (for good, as an
/// addressed member is), woken by a hidden kickoff that is hers alone —
/// another member never reads it (`chat::thread`).
///
/// In a day's session every app is at the one table: her turn stands in the
/// place of the app the moment came from, and runs from her own folder.
async fn run_at_table(
    state: &Arc<ServerState>,
    table: super::Table,
    task: String,
    origin: Origin,
    language: Option<String>,
) -> Option<Turned> {
    let session_id = table.session;
    let pet = state.manager.get_config_snapshot().await.pet;
    if !pet.enabled {
        return None;
    }
    let meta = state
        .manager
        .global_sessions
        .get_session_meta(&session_id)
        .ok()??;
    // Not there (any more) in that app's world: no turn at its table — the
    // gate is read again as the wake comes, not only when the moment was
    // posted.
    if crate::server::chat::presence::absent_in_session(&state.manager, &session_id, YINYUE_AGENT)
        .await
    {
        return None;
    }
    crate::server::chat::members::seat(&state.manager, &session_id, YINYUE_AGENT).await;
    let day = crate::server::day_session::is_day(&session_id);
    let root = match day {
        true => her_root(),
        false => crate::util::resolve_path(std::path::Path::new(&meta.cwd)),
    };
    let language = language_of_turn(state, &session_id, origin, language).await;
    // No page sent it: she stands in the table's own app — in a day's
    // session, the app the moment came from.
    let place = match day {
        true => crate::engine::turn_place::TurnPlace::of_request(table.app.as_deref(), Some(&meta)),
        false => crate::engine::turn_place::TurnPlace::of_session(Some(&meta)),
    };
    let turn = Turn {
        session_id,
        root,
        reach: TurnBounds::Sealed,
        home: false,
        language,
        heard: None,
        place,
    };
    run_at(state, &turn, &pet, task, crate::server::chat::TurnStart::at_her_door(origin)).await
}

/// Her own folder: where her turns run, and what her permissions cover.
fn her_root() -> std::path::PathBuf {
    crate::util::resolve_path(std::path::Path::new("~/.linggen"))
}

/// Where one of her turns runs.
#[derive(Clone)]
struct Turn {
    session_id: String,
    root: std::path::PathBuf,
    reach: TurnBounds,
    /// Her own rolling thread (kept short, seeded across a roll) — else an
    /// app chat's table.
    home: bool,
    /// The language this turn answers in, when its caller names one (an app
    /// moment's `lang`); `None` is the Linggen language.
    language: Option<String>,
    /// The words the person spoke, as heard, when they started this turn by
    /// voice (`TurnSettings::heard`).
    heard: Option<String>,
    /// The place her turn stands in (`TurnPlace::of_session`).
    place: crate::engine::turn_place::TurnPlace,
}

/// One turn of hers, through the shared turn-core, on her model. Returns
/// her final text, trimmed; `None` when she produced none.
async fn run_at(
    state: &Arc<ServerState>,
    turn: &Turn,
    pet: &crate::config::PetConfig,
    task: String,
    start: crate::server::chat::TurnStart,
) -> Option<Turned> {
    let origin = start.origin();
    let Turn {
        session_id, root, ..
    } = turn;
    // Her turn runs as whoever's session it is told in: in another
    // person's, theirs (`chat::policy::session_turn`).
    let judged = match crate::server::chat::policy::session_turn(state, session_id).await {
        Ok(judged) => judged,
        Err(why) => {
            tracing::info!("[yinyue] no turn in {session_id}: {}", why.status());
            return None;
        }
    };
    // An engine-authored kickoff is a hidden row (a person's words are left
    // alone); the speaking contract is attached as the turn reads it
    // (`ChatRunCtx::labeled_msg`).
    let task = origin.kickoff(task);
    let agent = match state
        .manager
        .get_or_create_session_agent(session_id, root, YINYUE_AGENT)
        .await
    {
        Ok(a) => a,
        Err(e) => {
            tracing::warn!("[yinyue] could not create Yinyue agent: {e}");
            return None;
        }
    };

    // No run is begun here: the turn core tracks its own
    // (`run_loop_with_tracking`), and a second one around it was a second
    // "running" row per message — the stop button could pick the outer one,
    // which the engine never checks (seen 2026-09-24: yinyue01 + yinyue02).
    let spoken = {
        // Past a restart's snapshot her turn waits in its plan instead.
        let (held, gate) = her_place(state, turn, &task, origin).await?;
        // Recorded the moment the lock is ours: a person's message that comes
        // now finds a held turn to end, and a restart's plan reads its origin.
        let running = RunningOrigin::at_lock(session_id, origin, held.asked_at());
        // A person's message was waiting for the session: this turn does not
        // run, and nothing of it is published (what it carried is kept as on
        // any unpublished return).
        if running.as_ref().is_some_and(RunningOrigin::was_ended) {
            return None;
        }
        let _mark = crate::server::chat::turn_place::mark_turn(&state.manager, session_id, crate::engine::side::Side::Text, &turn.place);
        // Persist the incoming message to the session store so it survives
        // reload and every member's thread holds it. (The turn core only
        // mirrors it into in-memory history.) Inside the turn lock: two
        // wakes racing keep each kickoff next to its own turn.
        crate::server::chat::helpers::persist_user_line(
            &state.manager,
            YINYUE_AGENT,
            &task,
            Some(session_id),
            start.asked_aloud(),
        );
        drop(gate);
        let mut engine = agent.lock().await;
        // Loop-break: if this turn was woken by an agent_chat, mark the session so
        // the agent_chat tool refuses to relay onward (one hop; user re-arms).
        // Mark/clear INSIDE the lock so the flag's lifetime matches exactly the
        // turn holding the engine — a concurrent same-session turn can't observe
        // or clear another turn's mark.
        if origin == Origin::AgentChat {
            state.manager.mark_agent_chat_session(session_id);
        }
        let (policy, cap) = prepare_her_engine(state, &mut engine, turn, pet, &judged).await;

        let ctx = crate::server::chat::ChatRunCtx {
            via: None,
            state: state.clone(),
            manager: state.manager.clone(),
            events_tx: state.events_tx.clone(),
            root: root.clone(),
            agent_id: YINYUE_AGENT.to_string(),
            session_id: Some(session_id.clone()),
            clean_msg: task,
            images: Vec::new(),
            policy,
            sender: None,
            // A turn the engine started shows and keeps nothing itself: what
            // she chose to say is published by the finalizer (`spoken`).
            start,
            place: turn.place.clone(),
            turn: turn_settings(turn, origin),
        };
        crate::server::chat::run_session_turn(
            &ctx,
            &mut engine,
            &state.manager,
            cap,
            (crate::engine::turn_place::entrance::LiveState::ReadAtTheDoor, crate::server::chat::ModelBy::TheDoorBeforeTheTurn),
        )
        .await;

        judged.count(state, &mut engine).await;
        if origin == Origin::AgentChat {
            state.manager.clear_agent_chat_session(session_id);
        }
        // A person's message ended this turn: nothing of it is said.
        match running.as_ref().is_some_and(RunningOrigin::was_ended) {
            true => None,
            false => engine.last_assistant_text.clone(),
        }
    };

    // The turn core handles + persists its own errors and its run; an empty
    // reply means "nothing to say".
    spoken
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(|text| Turned::of_started(text, start))
}

/// Her engine set up for one turn the engine started: her recall and her
/// model (the one road), her memory scope at a table that is not a person's,
/// the "Previously" note on a fresh rolling thread. Returns the policy the
/// turn runs under and how many live messages her thread keeps (`None`: no
/// cap). Her own door (`run_at`) and a turn told to her through another door
/// (`prepare_told_turn`) both come through here.
async fn prepare_her_engine(
    state: &Arc<ServerState>,
    engine: &mut crate::engine::AgentEngine,
    turn: &Turn,
    pet: &crate::config::PetConfig,
    judged: &crate::server::chat::policy::SessionTurn,
) -> (crate::engine::session_policy::SessionPolicy, Option<usize>) {
    let policy = ready_for_turn(engine, turn, pet, judged);
    apply_her_model(state, engine, &turn.session_id, pet).await;
    // At an app's table the session's recall policy is the app's: no
    // biography, no core block (`chat::turn_place::turn_creator`). In
    // another person's session she carries none of the owner's memory.
    let owners = judged.person().is_none();
    if owners && !turn.home && table_is_not_a_persons(state, turn) {
        engine.respec(|spec| spec.memory = crate::engine::session_spec::Memory::CoreAndApp);
    }
    // First turn of a freshly rolled session: bridge the day/size roll with
    // a one-line "Previously" note so a thread mid-flight doesn't snap.
    // Deeper continuity rides shared memory (auto-recall + core), injected
    // by the turn core.
    if turn.home {
        seed_previously_if_fresh(state, engine, &turn.session_id);
    }
    (policy, turn.home.then_some(YINYUE_MAX_LIVE_MSGS))
}

/// A turn told to her by the engine or a host — a task's end, an
/// `agent_run` continued in her session, a restart's continue turn — in
/// whatever session it is told: prepared as her own door prepares an
/// engine-started turn (`prepare_her_engine`), her recall and her model
/// among it, as `judged` says whose session it is. `place`: where the turn
/// stands. The policy it runs under, and her live-message cap.
pub(crate) async fn prepare_told_turn(
    state: &Arc<ServerState>,
    engine: &mut crate::engine::AgentEngine,
    (session_id, root, place): (&str, &std::path::Path, &crate::engine::turn_place::TurnPlace),
    language: Option<String>,
    judged: &crate::server::chat::policy::SessionTurn,
) -> (crate::engine::session_policy::SessionPolicy, Option<usize>) {
    let pet = state.manager.get_config_snapshot().await.pet;
    let turn = Turn {
        session_id: session_id.to_string(),
        root: root.to_path_buf(),
        reach: TurnBounds::Open,
        home: super::is_own_session(session_id),
        language,
        heard: None,
        place: place.clone(),
    };
    prepare_her_engine(state, engine, &turn, &pet, judged).await
}

/// Her place in the session's turn line, with the admission gate to hold
/// until her kickoff is kept; `None` when a restart kept it in its plan
/// meanwhile (or could not, which is logged).
async fn her_place(
    state: &Arc<ServerState>,
    turn: &Turn,
    task: &str,
    origin: Origin,
) -> Option<(
    crate::engine::agent::turn_line::HeldTurn,
    crate::server::admission::Gate,
)> {
    let place = state.manager.session_turn(&turn.session_id).lock_owned();
    let incoming = crate::server::admission::Incoming {
        session: &turn.session_id,
        agent: YINYUE_AGENT,
        text: task,
        images: &[],
        sender: (origin != Origin::Person).then_some("system"),
        place: None,
    };
    let again = || {
        resend_hers(
            state.clone(),
            turn.clone(),
            task.to_string(),
            origin,
        )
    };
    match crate::server::admission::admit_in_line(&state.admission, place, incoming, again).await {
        Ok(held) => held,
        Err(error) => {
            tracing::error!("[yinyue] turn in {} not kept: {error}", turn.session_id);
            None
        }
    }
}

/// Her turn kept in a restart's plan, run again as it came if this engine
/// outlives the restart. A person's turn is answered as ever. An engine-started
/// one reaches the finalizer's checks only where it started (the question still
/// waiting, a page in front, the last word): replayed here those are out of
/// reach, and a line published without them is a second, unchecked way out — so
/// it is not run at all (a model turn only to drop its line), and the thing
/// that woke it wakes again.
fn resend_hers(
    state: Arc<ServerState>,
    turn: Turn,
    task: String,
    origin: Origin,
) -> crate::server::admission::Resend {
    Box::new(move || {
        Box::pin(async move {
            if !replays(origin) {
                tracing::info!("[yinyue] {}: a turn kept in a restart's plan is dropped, not run", origin.name());
                return;
            }
            tokio::spawn(async move {
                let pet = state.manager.get_config_snapshot().await.pet;
                let Some(reply) = run_at(&state, &turn, &pet, task, crate::server::chat::TurnStart::resent_at_her_door(origin)).await else {
                    return;
                };
                let Some(answer) = reply.answer() else {
                    return;
                };
                let at = crate::server::api::yinyue::SaidAt {
                    session: Some(&turn.session_id),
                    app: turn.place.skill.as_deref(),
                    ..Default::default()
                };
                super::speak_reply(&state, answer, at);
            });
        })
    })
}

/// Whether a turn of this origin, kept in a restart's plan, is run again:
/// only a person's (or an answer they asked for) — the rest is dropped.
fn replays(origin: Origin) -> bool {
    !origin.held()
}

/// The language this turn's words are in: the one its caller names (an app
/// moment's `lang`); else — for a turn the engine started — the language the
/// person writes in, the latest line they typed here, whatever language the
/// kickoff is in; with none to read, the UI language stands. Set for every
/// turn of hers in this one place, the light path included.
pub(crate) async fn language_of_turn(
    state: &Arc<ServerState>,
    session_id: &str,
    origin: Origin,
    named: Option<String>,
) -> Option<String> {
    if named.is_some() || !origin.held() {
        return named;
    }
    let sample = super::triggers::last_user_line(state, session_id).await;
    sample.as_deref().and_then(super::spoken::language_of_sample)
}

/// The language of the latest line the person TYPED to her (a line they
/// spoke is the hearing's own output, so it is not evidence for the next one),
/// when it can be told from the line (`spoken::language_of_sample`: Chinese or
/// nothing). What `api::stt::language_to_hear` reads under Auto. Her thread is
/// the day's session, so the first press of a day finds no line.
pub(crate) async fn language_person_typed_to_her(state: &Arc<ServerState>) -> Option<String> {
    let session = super::session_roll::resolve_current_session(state).await;
    let line = super::triggers::last_typed_line(state, &session).await;
    line.as_deref().and_then(super::spoken::language_of_sample)
}

/// Whether her turn at this table stands in an app, or the table is a
/// mission's — not a person's own chat.
fn table_is_not_a_persons(state: &Arc<ServerState>, turn: &Turn) -> bool {
    turn.place.skill.is_some()
        || state
            .manager
            .global_sessions
            .get_session_meta(&turn.session_id)
            .ok()
            .flatten()
            .is_some_and(|m| m.mission_id.is_some())
}

/// Her model in this session: the one the session keeps for her, else her
/// Pet setting (`pet.model`), else her default — each only when this
/// machine has it.
async fn apply_her_model(
    state: &Arc<ServerState>,
    engine: &mut crate::engine::AgentEngine,
    session_id: &str,
    pet: &crate::config::PetConfig,
) {
    let members = crate::server::chat::members::of_session(&state.manager, session_id).await;
    let kept = members
        .iter()
        .find(|m| m.id == YINYUE_AGENT)
        .and_then(|m| m.model.clone());
    let pinned = kept.is_some();
    let wanted = kept.or_else(|| resolve_pet_model(&pet.model));
    engine.read_live_state(&state.manager).await;
    let may_switch = engine.switching(Some(session_id)).session_allows();
    let choice = her_choice(engine, wanted.as_deref(), may_switch);
    engine.run_on(&choice, "[yinyue]").await;
    // A kept model she cannot run is cleared, as a chat turn clears it: the
    // session then shows the model she answers on.
    if pinned && choice.clears_pin() {
        crate::server::chat::members::set_model(&state.manager, session_id, YINYUE_AGENT, None)
            .await;
    }
}

/// Her model by the one rule (`model_choice::resolve`). Her standing model
/// is her own default, not whatever an earlier turn left her on.
fn her_choice(
    engine: &crate::engine::AgentEngine,
    wanted: Option<&str>,
    may_switch: bool,
) -> crate::engine::model_choice::Choice {
    use crate::engine::model_choice::{resolve, Asker, Rule};
    let rule = Rule {
        asker: Asker::Owner,
        may_switch,
    };
    resolve(&engine.model_manager, wanted, &engine.default_model_id, rule)
}

/// What her turn sets for itself, put back when it ends: what its reach
/// withholds (a quiet turn only speaks), the moment's language, and whether
/// its kickoff tells a fault — so the next one hears its doorbell whole.
fn turn_settings(turn: &Turn, origin: Origin) -> crate::engine::turn_place::TurnSettings {
    crate::engine::turn_place::TurnSettings {
        heard: turn.heard.clone(),
        withheld: withheld_for(turn.reach),
        allowlist: (turn.reach == TurnBounds::SpeakOnly)
            .then(|| QUIET_TOOLS.iter().map(|t| t.to_string()).collect()),
        language: turn.language.clone(),
        fault: origin == Origin::Fault,
        ..Default::default()
    }
}

/// Set her engine up for one turn. Idempotent — her engine outlives the
/// turn, and this picks up live settings edits. Returns the policy the turn
/// runs under: whose session it is told in says (`judged`).
fn ready_for_turn(
    engine: &mut crate::engine::AgentEngine,
    turn: &Turn,
    pet: &crate::config::PetConfig,
    judged: &crate::server::chat::policy::SessionTurn,
) -> crate::engine::session_policy::SessionPolicy {
    use crate::server::chat::policy::{turn_policy, TurnBy};
    engine.set_parent_agent(None);

    // Her turn is a person's session, not a task: its policy's profile,
    // applied to the engine (a fresh engine's default profile frames the
    // turn as an autonomous task — a second "Task:" message). In the
    // owner's session the owner's, with the owner's memory; in another
    // person's theirs, under their level, with none of it.
    let policy = turn_policy(TurnBy::InSession(judged));
    let typed = policy.clone();
    let ceiling = judged.ceiling();
    engine.respec(|spec| *spec = spec.clone().typed(typed, crate::engine::session_spec::Memory::Full, ceiling));

    // Her memory tools act for the session she speaks in: a write is stamped
    // with it (`source_session`), and a table whose skill keeps memory holds
    // her reads and writes to that skill's dir, as it holds its own agent's
    // (`memory_mcp::memory_place`).
    engine
        .tools
        .builtins
        .set_session_id(Some(turn.session_id.clone()));
    tune_companion(engine, pet);
    policy
}

/// Her recall, tuned from the Pet settings (default: one high-relevance
/// record at ≥0.8) — on her engine's own cfg, in any session she speaks in,
/// so Ling's full-store recall is untouched.
pub(crate) fn tune_companion(
    engine: &mut crate::engine::AgentEngine,
    pet: &crate::config::PetConfig,
) {
    engine.tune_recall(pet.recall_count.max(1), Some(pet.recall_min_score));
}

/// Resolve Yinyue's model from the `pet.model` setting. An explicit id wins;
/// "auto" uses the metered Linggen Cloud model for signed-in (paid/free) users
/// and leaves the engine default for BYOK users (who pick their own). Returns
/// `None` to mean "her default model".
pub(crate) fn resolve_pet_model(setting: &str) -> Option<String> {
    let s = setting.trim();
    if !s.is_empty() && !s.eq_ignore_ascii_case("auto") {
        return Some(s.to_string());
    }
    if crate::account::resolve_token().is_some() {
        Some(CLOUD_DEFAULT_MODEL.to_string())
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Her turns here are told in the owner's own session.
    const OWNERS: crate::server::chat::policy::SessionTurn =
        crate::server::chat::policy::SessionTurn::Owners;

    /// Her engine as her turn starts: made ready, and begun with what the
    /// turn sets for itself (`run_session_turn` begins it).
    fn ready(engine: &mut crate::engine::AgentEngine, turn: &Turn) {
        ready_for_turn(engine, turn, &Default::default(), &OWNERS);
        engine.begin_turn(turn_settings(turn, Origin::Person));
    }

    /// Her engine's turn as `run_at` begins it: her door's start, then what
    /// the turn core does with it (`run_session_turn`).
    fn begun(start: crate::server::chat::TurnStart) -> crate::engine::turn_place::TurnSettings {
        let mut engine = her_engine();
        let turn = turn(true);
        ready_for_turn(&mut engine, &turn, &Default::default(), &OWNERS);
        engine.begin_turn(start.settings(turn_settings(&turn, start.origin())));
        engine.turn_settings()
    }

    /// A person's words to her avatar are a person's: the turn may relay
    /// their answer to a question that waits (`answer_prompt`), which the
    /// avatar's chat frames it for. What the engine started, and a message
    /// sent again from a restart's plan, may not.
    #[test]
    fn a_persons_words_to_her_avatar_may_relay_their_answer_and_nothing_else_of_hers_may() {
        use crate::server::chat::TurnStart;
        assert!(begun(TurnStart::at_her_door(Origin::Person)).person_spoke);
        assert!(!begun(TurnStart::resent_at_her_door(Origin::Person)).person_spoke);
        for origin in [
            Origin::Asked, Origin::Herald, Origin::AgentChat, Origin::Fault, Origin::Moment,
            Origin::InUse, Origin::Glance, Origin::Note, Origin::TaskEnd,
        ] {
            assert!(!begun(TurnStart::at_her_door(origin)).person_spoke, "{origin:?}");
        }
    }

    /// The words a person spoke to her avatar reach her turn's tools — what a
    /// spoken answer is weighed by (`answer_prompt`) — from her door's start
    /// and nowhere else: a typed line, her own kinds and a resent turn hold none,
    /// and a spoken turn handed none holds an empty line, which names no option.
    #[test]
    fn the_words_a_person_spoke_reach_her_turn_and_a_typed_line_carries_none() {
        use crate::server::chat::TurnStart;
        let heard = |start: TurnStart, words: Option<&str>| {
            let mut engine = her_engine();
            let turn = Turn { heard: words.map(str::to_string), ..turn(true) };
            ready_for_turn(&mut engine, &turn, &Default::default(), &OWNERS);
            engine.begin_turn(start.settings(turn_settings(&turn, start.origin())));
            engine.turn_settings().heard
        };
        assert_eq!(heard(TurnStart::at_her_avatar(true), Some("Allow")).as_deref(), Some("Allow"));
        assert_eq!(heard(TurnStart::at_her_avatar(true), None).as_deref(), Some(""));
        assert_eq!(heard(TurnStart::at_her_avatar(false), Some("Allow")), None, "a typed line is not weighed as spoken");
        assert_eq!(heard(TurnStart::resent_at_her_door(Origin::Person), Some("Allow")), None);
        assert_eq!(heard(TurnStart::at_her_door(Origin::Glance), Some("Allow")), None);
    }

    #[test]
    fn only_a_persons_turn_is_run_again_from_a_restarts_plan() {
        for origin in [Origin::Person, Origin::Asked] {
            assert!(replays(origin), "{origin:?}");
        }
        for origin in [
            Origin::Herald, Origin::AgentChat, Origin::Fault, Origin::Moment,
            Origin::InUse, Origin::Glance, Origin::Note, Origin::TaskEnd,
        ] {
            assert!(!replays(origin), "{origin:?} would run a model turn only to drop its line");
        }
    }

    /// A moment turn cannot reach another agent; her own turns can.
    #[test]
    fn a_sealed_turn_withholds_agent_chat_and_an_open_one_nothing() {
        assert!(withheld_for(TurnBounds::Sealed).contains("agent_chat"));
        assert!(withheld_for(TurnBounds::Open).is_empty());
    }

    #[test]
    fn quiet_turn_classifies_declared_tools_and_open_turn_restores_them() {
        let mut engine = her_engine();
        let quiet = Turn { reach: TurnBounds::SpeakOnly, ..turn(true) };
        ready(&mut engine, &quiet);
        // Her own turn's set (`turn_place::toolset` `HER_OWN_TURN`).
        let own_turn = ["mcp__memory", "WebSearch", "WebFetch", "Express", "Voice", "sense", "recent_activity", "note_write", "note_done", "answer_prompt", "agent_chat", "AppTool"];
        for tool in own_turn {
            assert_eq!(!engine.is_withheld(tool), QUIET_TOOLS.contains(&tool), "{tool}");
        }
        for tool in ["agent_chat", "AppTool", "Write", "mcp__memory__memory_add"] { assert!(engine.is_withheld(tool)); }
        ready(&mut engine, &Turn { reach: TurnBounds::Open, ..turn(true) });
        for tool in ["agent_chat", "AppTool"] { assert!(!engine.is_withheld(tool)); }
    }

    /// A woken note's turn is a quiet one: what it is offered is the quiet
    /// set and nothing else, and none of it acts — every one only reads, or
    /// keeps her own notes (no file, app, agent, avatar or memory write).
    #[test]
    fn a_woken_note_turn_offers_only_tools_that_do_not_act() {
        let mut engine = her_engine();
        engine.agent_id = Some(YINYUE_AGENT.to_string());
        let woken = Turn { reach: TurnBounds::SpeakOnly, ..turn(true) };
        ready(&mut engine, &woken);
        let (_, allowed, _) = engine.prepare_loop_messages(
            "[HIDDEN] You set a time to look again at your note n1.",
            true,
            crate::engine::prompt::PromptPurpose::Preview,
        );
        let offered: Vec<String> = engine
            .offered_tool_definitions(allowed.as_ref())
            .iter()
            .filter_map(|d| d.pointer("/function/name")?.as_str().map(String::from))
            .collect();
        let mut sorted = offered.clone();
        sorted.sort();
        let mut quiet: Vec<String> = QUIET_TOOLS.iter().map(|t| t.to_string()).collect();
        quiet.sort();
        assert_eq!(sorted, quiet, "a woken note's turn is offered exactly the quiet set");
        for tool in &offered {
            assert_eq!(
                crate::engine::tools::builtin_tier(tool),
                Some(crate::engine::permission::PermissionMode::Read),
                "{tool} must only read"
            );
        }
        let acting = ["agent_chat", "AppTool", "Express", "Voice", "answer_prompt", "Write", "Edit", "Bash", "Task", "RunApp", "AskUser", "WebFetch", "mcp__memory__memory_add"];
        for tool in acting {
            assert!(engine.is_withheld(tool), "{tool} is withheld from a woken note");
        }
    }

    /// Her engine outlives her turns: a model she cannot run, or none asked,
    /// puts her on her own default — not on whatever the last turn left,
    /// as a chat turn and a mission do.
    #[tokio::test]
    async fn an_unavailable_model_puts_her_on_her_default_not_the_last_one() {
        use crate::engine::model_choice::{Outcome, Why};
        let mut engine = her_engine();
        let earlier = her_choice(&engine, Some("gpt-6-luna"), true);
        engine.run_on(&earlier, "test").await;
        assert_eq!(engine.model_id, "gpt-6-luna");

        let dead = her_choice(&engine, Some("ghost"), true);
        assert_eq!(dead.model(), engine.default_model_id);
        assert_eq!(dead.outcome(), Outcome::Replaced(Why::NotHere));
        assert!(dead.clears_pin());
        let none = her_choice(&engine, None, true);
        assert_eq!(none.model(), engine.default_model_id);
        // Switching off, she keeps the one asked for and fails on it.
        assert_eq!(her_choice(&engine, Some("ghost"), false).model(), "ghost");
    }

    fn her_engine() -> crate::engine::AgentEngine {
        let cfg = crate::engine::EngineConfig::from_app_config(
            &crate::config::Config::default(),
            std::env::temp_dir(),
            crate::engine::InterfaceMode::Web,
        );
        let models =
            std::sync::Arc::new(crate::provider::models::ModelManager::new_with_credentials(
                Vec::new(),
                &crate::credentials::Credentials::default(),
            ));
        let mut engine = crate::engine::AgentEngine::new(
            cfg,
            models,
            "m".to_string(),
            crate::engine::AgentRole::Lead,
        )
        .unwrap();
        let (spec, body) = crate::extensions::agents::parse_agent_markdown(include_str!(
            "../../../agents/yinyue.md"
        ))
        .unwrap();
        engine.set_spec(YINYUE_AGENT.to_string(), spec, body);
        engine
    }

    fn turn(home: bool) -> Turn {
        Turn {
            session_id: "sess-1758700000-cfo".to_string(),
            root: std::env::temp_dir(),
            reach: TurnBounds::Sealed,
            home,
            language: None,
            heard: None,
            place: crate::engine::turn_place::TurnPlace::home(),
        }
    }

    /// Her turn told in another person's session is theirs: their policy,
    /// under their level, with none of the owner's memory and none of this
    /// Mac's host's tools; in the owner's own, the owner's.
    #[test]
    fn her_turn_in_another_persons_session_is_theirs() {
        use crate::engine::permission::PermissionMode::Edit;
        use crate::engine::session_spec::Memory;
        use crate::server::chat::policy::{PersonTurn, SessionTurn};
        let account = crate::account::data::DataAccount::Account("u-friend".into());
        let policy = crate::engine::session_policy::SessionPolicy::person(vec![], vec!["m".into()], Some(account));
        let person = crate::server::person::asking(Some("u-friend"));
        let theirs = SessionTurn::Persons(PersonTurn::for_test(person, policy.clone(), Edit));
        let mut engine = her_engine();
        let ran = ready_for_turn(&mut engine, &turn(false), &Default::default(), &theirs);
        assert_eq!(ran, policy);
        assert_eq!(engine.session_spec().memory, Memory::None);
        assert_eq!(engine.session_spec().ceiling, Some(Edit));
        assert!(engine.is_withheld("Bash") && engine.is_withheld("mcp__memory__memory_search"));
        let mut engine = her_engine();
        ready_for_turn(&mut engine, &turn(false), &Default::default(), &OWNERS);
        assert_eq!(engine.session_spec().memory, Memory::Full);
        assert!(!engine.is_withheld("Bash"));
    }

    /// Her turn is a person's: the request ends on the message itself, never
    /// wrapped a second time as an autonomous task (2026-09-25: every turn
    /// of hers carried "Autonomous agent loop started… Task:" — her engine
    /// kept the default profile because the owner policy was never applied).
    #[test]
    fn her_turn_ends_on_the_message_with_no_task_wrapper() {
        let mut engine = her_engine();
        assert!(
            engine.prompt_profile.task_bootstrap,
            "a fresh engine frames a task"
        );
        ready(&mut engine, &turn(false));
        engine
            .chat_history
            .push(crate::message::ChatMessage::new("user", "[User]: 你好"));
        let (messages, _, _) = engine.prepare_loop_messages(
            "[User]: 你好",
            true,
            crate::engine::prompt::PromptPurpose::Preview,
        );
        let last = messages.last().unwrap();
        assert_eq!(
            (last.role.as_str(), last.content.as_str()),
            ("user", "[User]: 你好")
        );
        assert!(!messages
            .iter()
            .any(|m| m.content.contains("Autonomous agent loop")));
    }

    /// A moment that names its app's language has her answer in it — the
    /// engine-authored kickoff's language line says so — and the next turn,
    /// naming none, is back in the Linggen language (2026-11-04: an app played
    /// in English, Linggen set to Chinese, and every line of hers came in Chinese).
    #[test]
    fn a_moment_in_its_apps_language_has_her_answer_in_it_for_that_turn_only() {
        let mut engine = her_engine();
        let english = Turn {
            language: Some("en".to_string()),
            ..turn(false)
        };
        ready(&mut engine, &english);
        let task = "[HIDDEN] While the user was in the app, this happened: lost.";
        let (messages, _, _) =
            engine.prepare_loop_messages(task, true, crate::engine::prompt::PromptPurpose::Preview);
        let system: String = messages
            .iter()
            .filter(|m| m.role == "system")
            .map(|m| m.content.as_str())
            .collect();
        assert!(system.contains("Reply in English."), "{system}");
        ready(&mut engine, &turn(false));
        assert_eq!(engine.turn_settings().language, None);
    }

    /// At a table her memory tools act for that session — its skill's
    /// memory context holds them and her writes are stamped with it — and
    /// a moment there reaches no other agent.
    #[test]
    fn at_a_table_her_tools_act_for_that_session() {
        let mut engine = her_engine();
        ready(&mut engine, &turn(false));
        assert_eq!(
            engine.tools.builtins.session_id.as_deref(),
            Some("sess-1758700000-cfo")
        );
        assert!(engine.turn_settings().withheld.contains("agent_chat"));
    }

    /// Her recall is persisted as a row wherever she speaks: every member
    /// reads it as a note (no guest exemption any more).
    #[test]
    fn her_recall_is_a_row_of_the_session_wherever_she_speaks() {
        let runtime = include_str!("../chat/runtime.rs");
        assert!(!runtime.contains(concat!("ctx", ".guest")));
        assert!(runtime.contains(concat!("\"memory", "-recall\",")));
    }
}
