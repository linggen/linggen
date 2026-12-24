//! A live talk's turn: opened as any person's is, at the same door, on the
//! voice's own engine and under the session's floor (not its turn lock, which
//! the text side keeps), served until the talk ends, and unwound. The text
//! side goes on beside it (`engine::side`).
//!
//! A cascade talk (`mode`) takes the floor only: no voice engine, no turn,
//! no watch. It is on record as the session's talk until it ends, so the mic
//! is granted while it is open, one person holds one talk, and its lines
//! said aloud are ordinary turns of the text side, answered for the ear
//! (`mode::answers_aloud`). A switch is an open in the other mode: the
//! floor passes from the old talk to the new in one step ([`take_the_floor`]).

use super::mode::{self, Mode, Modes};
use super::rows::{checked, Line};
use super::watch::Seat;
use super::{Ended, Opened, Opening, Refusal, Served, Talk};
use crate::engine::agent::AgentRunStatus;
use crate::engine::live_loop::talk_was_stopped;
use crate::engine::permission::PermissionMode;
use crate::engine::turn_place::entrance::LiveState;
use crate::engine::turn_place::{RunSetup, TurnSettings};
use crate::engine::AgentEngine;
use crate::server::chat::policy::{turn_policy, TurnBy};
use crate::server::chat::types::ChatRequest;
use crate::server::chat::{self, ChatRunCtx, ModelBy, Stood, TurnOrigin, TurnStart};
use crate::server::person::Person;
use crate::server::resident::{is_engine_prompt, running_talk, running_talks, RunningOrigin};
use crate::server::talk_view::{open_cards, talk_view, touches_the_view};
use crate::server::ServerState;
use crate::state_fs::running_places::HangUpMark;
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::OwnedMutexGuard;
use tokio::time::{timeout, Instant};

/// Who starts a live talk's turn. Opened in this file alone.
const START: TurnStart = TurnStart::LiveVoice;
/// How long an OPEN waits for the floor.
const LOCK_WAIT: Duration = Duration::from_secs(4);
/// How long its turn may take to have the instruction and tools ready.
const OPENING_WAIT: Duration = Duration::from_secs(20);
/// The longest text a page may say of its place: a lesson's script, not a
/// book. A longer one is refused, never cut in the middle of a rule.
pub(super) const MAX_PLACE_CHARS: usize = 12_000;
/// What of the thread a voice is given: its last rows, each this long, and
/// so much of them. Enough for a talk that broke off to go on by them; a page
/// that opens a new one may give its voice fewer.
const ROWS_TOLD: usize = 40;
const ROW_CHARS: usize = 600;
const ROWS_CHARS: usize = 6_000;
/// How often a running talk is looked at: for a question on the screen, a
/// Stop, a page gone quiet, a call to unwind.
pub(super) const TICK: Duration = Duration::from_millis(200);
/// How often the view is looked at with no event while "keep me posted"
/// is on: a few times within `talk_view::PROGRESS_EVERY`.
const PROGRESS_TICK: Duration = Duration::from_secs(5);
/// The view of the session is built again at most this often.
const REBUILD_EVERY: Duration = Duration::from_millis(500);

/// What a page asks a talk for.
pub(super) struct Asked {
    pub(super) person: Person,
    pub(super) level: PermissionMode,
    pub(super) session: String,
    /// The app the page is of; none at home.
    pub(super) app: Option<String>,
    pub(super) place_text: Option<String>,
    /// Lines of a talk that broke off, not yet kept.
    pub(super) lines: Vec<Line>,
    /// The mode asked for (`realtime`, `cascade`); none is realtime.
    pub(super) mode: Option<String>,
    /// Its page ends the talk when Ling calls `hang_up`.
    pub(super) hangs_up: bool,
    /// Its page is on this Mac itself (`TurnSettings::at_this_mac`).
    pub(super) at_this_mac: bool,
}

/// Open a talk in its session, in the mode asked: for a realtime one, what
/// the page gives the voice's service; for a cascade one, its id. The newest
/// talk of a session, and of a person, has it: one running there ends.
pub(super) async fn open(state: &Arc<ServerState>, asked: Asked) -> Result<Value, Refusal> {
    checked(&asked.lines)?;
    let mode = Mode::asked(asked.mode.as_deref()).ok_or(Refusal::BadRequest)?;
    let place_text = asked
        .place_text
        .clone()
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty());
    if place_text
        .as_ref()
        .is_some_and(|t| t.chars().count() > MAX_PLACE_CHARS)
    {
        return Err(Refusal::PlaceTooLong);
    }
    let (stood, modes) =
        stand_to_talk(state, &asked.person, &asked.session, asked.app.clone()).await?;
    if !modes.allows(mode) {
        return Err(Refusal::ModeNotHere);
    }
    let opened = Opened {
        mode,
        account: asked.person.data_account(),
    };
    let meta = stood.meta.clone();
    let answer = match mode.has_a_voice() {
        true => open_with_a_voice(state, asked, stood, opened, place_text).await,
        false => open_without_a_voice(state, asked, stood, opened).await,
    }?;
    // Opened: the next talk in this session starts in this mode.
    if let Some(meta) = &meta {
        mode::keep_the_pick(&state.manager.global_sessions, meta, mode);
    }
    Ok(answer)
}

/// A cascade talk: on record as the session's talk, holding its floor until
/// it ends. Its page stands at `next` (or it ends as one gone quiet) and
/// ends it at `end`. A line of a talk that broke off is the voice's: it is
/// sent to that talk before the switch, never to this one.
async fn open_without_a_voice(
    state: &Arc<ServerState>,
    asked: Asked,
    stood: Stood,
    opened: Opened,
) -> Result<Value, Refusal> {
    // The page's text for the place is the voice's: not read here.
    if !asked.lines.is_empty() {
        return Err(Refusal::BadRequest);
    }
    let floor = take_the_floor(state, &stood.sid, &opened).await?;
    let (talk, _opening, running) = record(state, &stood, asked.level, opened).await?;
    let hang_up = takes_hang_up(state, &stood.sid, asked.hangs_up);
    chat::person_is_here(state);
    tracing::info!(
        "[live] {} opened in {} ({})",
        talk.id,
        talk.session,
        talk.mode.word()
    );
    let held = talk.clone();
    tokio::spawn(async move {
        let _floor = floor;
        let _running = running;
        let _hang_up = hang_up;
        held.until_it_ends().await;
        held.keep_ended();
    });
    Ok(json!({"talk": talk.id, "mode": talk.mode.word()}))
}

/// A realtime talk: the voice's own engine, its turn, and the watch beside it.
async fn open_with_a_voice(
    state: &Arc<ServerState>,
    asked: Asked,
    stood: Stood,
    opened: Opened,
    place_text: Option<String>,
) -> Result<Value, Refusal> {
    let agent = state
        .manager
        .voice_engine(&stood.sid, &stood.root, &stood.agent_id)
        .await
        .map_err(|_| Refusal::NotHere)?;
    let floor = take_the_floor(state, &stood.sid, &opened).await?;
    let (talk, opening, running) = record(state, &stood, asked.level, opened).await?;
    let (hangs_up, at_this_mac) = (asked.hangs_up, asked.at_this_mac);
    let hang_up = takes_hang_up(state, &stood.sid, hangs_up);
    // Before its loop pushes anything: what is under way is told once, here.
    let under_way = talk.told_at_open(&talk_view(state, &stood.sid, talk.from_row).await);
    talk.asked_in_the_talk_before();
    chat::person_is_here(state);
    let mark = chat::turn_place::mark_turn(&state.manager, &stood.sid, START.side(), &stood.place);
    talk.read_lines_kept(state).await;
    if let Err(why) = talk.say(state, &asked.lines).await {
        talk.end(Ended::Failed);
        return Err(why);
    }
    tracing::info!("[live] {} opened in {}", talk.id, talk.session);
    let (task_state, task_talk) = (state.clone(), talk.clone());
    tokio::spawn(async move {
        // Let go in this order: the place, the record, then the floor.
        let _floor = floor;
        let _running = running;
        let _mark = mark;
        let _hang_up = hang_up;
        let mut engine = agent.lock().await;
        hold(
            &task_state,
            &mut engine,
            stood,
            (asked.level, at_this_mac, place_text),
        )
        .await;
        // However the turn ended, the talk is over and can be asked about.
        task_talk.end(Ended::Failed);
        task_talk.close_lines().await;
        // Its last look takes its place before the floor is let go, so a
        // turn that waited for the talk comes after it.
        task_talk.hung_up(&task_state);
        task_talk.keep_ended();
    });
    let Ok(Ok(Opening { told, rows })) = timeout(OPENING_WAIT, opening).await else {
        talk.end(Ended::Failed);
        return Err(Refusal::NotHere);
    };
    let instruction = format!("{}{under_way}", told.instruction);
    let mode = talk.mode.word();
    let mut tools = told.tools;
    if !hangs_up {
        tools.retain(|tool| tool["name"] != crate::engine::tools::HANG_UP);
    }
    Ok(
        json!({"talk": talk.id, "mode": mode, "instruction": instruction, "tools": tools,
            "promise_check": told.promise_check, "rows": rows}),
    )
}

/// The talk on record as one Ling can end (`hang_up`), when its page does it.
fn takes_hang_up(state: &ServerState, session: &str, page_does: bool) -> Option<HangUpMark> {
    page_does.then(|| {
        state
            .manager
            .global_sessions
            .running_places
            .takes_hang_up(session)
    })
}

/// Where the talk stands, by the door of a person's typed turn, and the
/// modes it may be opened in there; it must be a kept session they talk with
/// Ling in (`mode::takes_talk`, the page's judgment too), the one a message
/// typed at that page would land in.
async fn stand_to_talk(
    state: &Arc<ServerState>,
    person: &Person,
    session: &str,
    app: Option<String>,
) -> Result<(Stood, Modes), Refusal> {
    let req = ChatRequest {
        session_id: Some(session.to_string()),
        skill_name: app,
        user_id: Some(person.wire()),
        ..ChatRequest::saying("")
    };
    let stood = chat::stand(state, req, TurnOrigin::Person)
        .await
        .map_err(Refusal::TurnedAway)?;
    if stood.sid != session {
        return Err(Refusal::WrongSession(stood.sid));
    }
    let Some(meta) = &stood.meta else {
        return Err(Refusal::NoSession);
    };
    let place = mode::place_of(state, &stood.place).await;
    match mode::takes_talk(meta, &stood.agent_id, place.as_ref()) {
        Some(modes) => Ok((stood, modes)),
        None => Err(Refusal::NotHere),
    }
}

/// The session's floor, once the talk running there has ended and a turn
/// that waits for talks (an engine-started one, `turn_line`) is done. Not
/// waited for long. The text side's turn is not waited for: a person's typed
/// words never hold the floor, so the talk opens, and opens again, beside
/// them (design § 8).
///
/// The one place that says which talks a new one ends: the session's own
/// (in either mode: a switch is an open, and the old talk is told the mode
/// it hands the floor to), and the same person's in any other session — a
/// person holds one talk on this Mac. Another account's talk is never
/// touched. Two opens at once in two sessions are settled as they are put
/// on record ([`record`]): the newest wins.
async fn take_the_floor(
    state: &ServerState,
    session: &str,
    opened: &Opened,
) -> Result<OwnedMutexGuard<()>, Refusal> {
    let mut floor = Box::pin(state.manager.session_floor(session).lock_owned());
    let deadline = Instant::now() + LOCK_WAIT;
    while Instant::now() < deadline {
        for older in running_talks()
            .into_iter()
            .filter(|t| t.ends_for(session, opened))
        {
            older.opened_again(Some(opened.mode).filter(|_| older.session == session));
        }
        if let Ok(held) = timeout(TICK, &mut floor).await {
            return Ok(held);
        }
    }
    Err(Refusal::Busy)
}

/// The talk, on record as what runs in its session. Under the admission gate:
/// a message that is not typed either holds the floor already, so the talk
/// waited for it, or comes after and waits for the talk's end
/// (`turn_line`). A restart under way starts none.
async fn record(
    state: &ServerState,
    stood: &Stood,
    level: PermissionMode,
    opened: Opened,
) -> Result<
    (
        Arc<Talk>,
        tokio::sync::oneshot::Receiver<Opening>,
        RunningOrigin,
    ),
    Refusal,
> {
    let gate = crate::server::admission::enter(&state.admission)
        .await
        .ok_or(Refusal::Restarting)?;
    let from_row = crate::server::talk_view::start_row(state, &stood.sid);
    let seat = Seat {
        root: stood.root.clone(),
        place: stood.place.clone(),
        creator: stood.creator,
        level,
    };
    let (talk, opening) = Talk::new(&stood.sid, &stood.agent_id, from_row, seat, opened);
    let running = RunningOrigin::of_talk(talk.clone(), START.origin());
    // Opened at once in another session of the same person: the older ends.
    let same_person = |t: &Arc<Talk>| t.same_person(&talk.account);
    for older in running_talks()
        .into_iter()
        .filter(|t| same_person(t) && t.number < talk.number)
    {
        older.opened_again(None);
    }
    if running_talks()
        .iter()
        .any(|t| same_person(t) && t.number > talk.number)
    {
        talk.opened_again(None);
    }
    drop(gate);
    Ok((talk, opening, running))
}

/// The talk's turn, through the one core of every session turn.
async fn hold(
    state: &Arc<ServerState>,
    engine: &mut AgentEngine,
    stood: Stood,
    (level, at_this_mac, place_text): (PermissionMode, bool, Option<String>),
) {
    // Only the owner opens a talk (`routes::who_may`).
    let policy = turn_policy(TurnBy::Owner);
    chat::typed_spec(
        state,
        &stood.sid,
        engine,
        &policy,
        (stood.creator, Some(level)),
    )
    .apply(engine);
    let ctx = ChatRunCtx {
        state: state.clone(),
        manager: state.manager.clone(),
        events_tx: state.events_tx.clone(),
        root: stood.root,
        agent_id: stood.agent_id.clone(),
        session_id: Some(stood.sid.clone()),
        clean_msg: String::new(),
        images: Vec::new(),
        policy,
        sender: None,
        via: None,
        start: START,
        place: stood.place,
        turn: TurnSettings {
            place_text,
            at_this_mac,
            ..Default::default()
        },
    };
    let by = (LiveState::Read, ModelBy::TheMembersKeptModel);
    chat::run_session_turn(&ctx, engine, &state.manager, None, by).await;
    let run = engine.last_run_id.clone();
    chat::close_voice_turn(state, stood.agent_id, stood.sid, run).await;
}

/// The loop of a live turn, inside the turn `run_session_turn` opened: its
/// run, its calls until the talk ends, and what ends it meanwhile.
pub(in crate::server) async fn serve(ctx: &ChatRunCtx, engine: &mut AgentEngine) {
    let Some(talk) = ctx.session_id.as_deref().and_then(running_talk) else {
        return;
    };
    let begun = ctx
        .manager
        .begin_agent_run(
            &ctx.root,
            Some(&talk.session),
            &ctx.agent_id,
            None,
            Some("live-talk".to_string()),
        )
        .await;
    let Ok(run) = begun else {
        return;
    };
    let _life = ctx.manager.run_life(&run);
    talk.change(|t| t.run = Some(run.clone()));
    engine.begin_run(RunSetup::task(""));
    engine.run_as(Some(run.clone()));
    chat::wire_engine_bridges(&ctx.state, engine, ctx.session_id.clone());
    let mut served = Served {
        talk: talk.clone(),
        rows: last_rows(ctx).await,
    };
    let ended = tokio::select! {
        ended = engine.run_live_loop(Some(&talk.session), &mut served) => ended,
        never = watch(&ctx.state, &talk, &run) => match never {},
        never = follow(&ctx.state, &talk) => match never {},
    };
    engine.set_run_id(None);
    let status = match &ended {
        Ok(()) => AgentRunStatus::Completed,
        Err(_) if talk_was_stopped(&ended) => AgentRunStatus::Cancelled,
        Err(error) => {
            tracing::error!("[live] {} failed: {error:#}", talk.id);
            AgentRunStatus::Failed
        }
    };
    if status == AgentRunStatus::Cancelled {
        talk.end(Ended::Stopped);
    }
    let _ = ctx
        .manager
        .finish_agent_run(&run, status, ended.err().map(|e| e.to_string()))
        .await;
    // Before the session is let go: the next turn reads every line kept.
    talk.close_lines().await;
}

/// The last rows of the thread as the voice is given them: what was said,
/// without the prompts the engine wrote.
async fn last_rows(ctx: &ChatRunCtx) -> Vec<Value> {
    let tail = chat::thread::spoken_tail(ctx, ROWS_TOLD).await;
    let said = tail
        .iter()
        .filter(|m| m.role != "system" && !is_engine_prompt("user", &m.content));
    let rows = said.map(|m| {
        let who = if m.role == "assistant" {
            "ling"
        } else {
            "person"
        };
        (who, m.content.chars().take(ROW_CHARS).collect::<String>())
    });
    newest(rows.collect(), ROWS_CHARS)
        .into_iter()
        .map(|(who, text)| json!({"who": who, "text": text}))
        .collect()
}

/// The newest of `rows` that come to `most` characters together, in order.
pub(super) fn newest(
    mut rows: Vec<(&'static str, String)>,
    most: usize,
) -> Vec<(&'static str, String)> {
    let mut size = 0;
    let kept = rows.iter().rev().take_while(|(_, text)| {
        size += text.chars().count();
        size <= most
    });
    let from = rows.len() - kept.count();
    rows.split_off(from)
}

/// Beside the loop, for as long as it runs: what it cannot see of itself.
async fn watch(state: &ServerState, talk: &Talk, run: &str) -> std::convert::Infallible {
    loop {
        if talk.to_unwind() {
            // Again and again: a call may begin a run of its own meanwhile.
            unwind(state, run).await;
            tokio::time::sleep(TICK / 2).await;
            continue;
        }
        talk.until(TICK, |t| t.must_unwind().then_some(())).await;
        if state.manager.is_run_cancelled(run).await {
            talk.end(Ended::Stopped);
        } else if talk.silent_for(super::SILENCE) {
            talk.end(Ended::PageGone);
        }
        talk.card_is(card_open(state, talk, run).await);
    }
}

/// Beside the loop, for as long as it runs: the session's view, built again
/// when something in the session changes (at most once every
/// [`REBUILD_EVERY`]), and what of it is new told to the page.
async fn follow(state: &ServerState, talk: &Talk) -> std::convert::Infallible {
    use tokio::sync::broadcast::error::{RecvError, TryRecvError};
    let mut events = state.events_tx.listen();
    loop {
        let view = talk_view(state, &talk.session, talk.from_row).await;
        talk.tell_view(&view);
        talk.tell_progress(&view);
        loop {
            // While "keep me posted" is on, the view is built again now and
            // then with no event, so progress is told on time.
            let event = match talk.posted() {
                true => match tokio::time::timeout(PROGRESS_TICK, events.recv()).await {
                    Ok(event) => event,
                    Err(_) => break,
                },
                false => events.recv().await,
            };
            match event {
                // A card closed is told at once, not at the next build.
                Ok(crate::server::ServerEvent::WidgetResolved {
                    widget_id,
                    session_id,
                }) if session_id.as_deref() == Some(talk.session.as_str()) => {
                    talk.card_answered(&widget_id);
                    break;
                }
                Ok(event) if touches_the_view(&event, &talk.session) => break,
                Ok(_) => continue,
                // Missed some: any of them may have changed it.
                Err(RecvError::Lagged(_)) => break,
                Err(RecvError::Closed) => std::future::pending::<()>().await,
            }
        }
        tokio::time::sleep(REBUILD_EVERY).await;
        // What came meanwhile is in the next build.
        while !matches!(
            events.try_recv(),
            Err(TryRecvError::Empty | TryRecvError::Closed)
        ) {}
    }
}

/// Stop the call that runs, as Stop does: its work, and the question it has
/// on the screen. Nothing it asked is answered by the talk's end.
async fn unwind(state: &ServerState, run: &str) {
    if let Ok(runs) = state.manager.cancel_run_tree(run).await {
        crate::server::api::agents::drop_pending_asks(state, &runs).await;
    }
}

/// The question this talk's own call has on the screen, when it has one,
/// from the session's open cards. A card of the text side's runs is not the
/// voice's call's: it reaches the voice as the view's Question (`talk_view`).
async fn card_open(state: &ServerState, talk: &Talk, run: &str) -> Option<String> {
    let cards = open_cards(state, &talk.session, Some(run)).await;
    cards
        .into_iter()
        .find(|card| card.voice)
        .map(|card| card.id)
}

/// The engine restarts: every talk ends, its page told so, and none is a turn
/// to go on with afterwards. The talks ended. A call still running is left to
/// itself: it may be the one that asked for the restart.
pub(in crate::server) async fn end_all_for_a_restart() -> Vec<Arc<Talk>> {
    let talks = running_talks();
    for talk in &talks {
        talk.end(Ended::EngineRestart);
    }
    let deadline = Instant::now() + Duration::from_secs(1);
    while Instant::now() < deadline && !running_talks().is_empty() {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    talks
}
