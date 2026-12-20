//! The text side's watch beside a live talk (design-one-agent-many-models
//! § 7.1): when the session's text side looks at what is said, and what it is
//! told when it does. The one starter of a turn beside the talk (`START`,
//! a "look"; lock: `turn_start`'s driver lock).
//!
//! - **What starts a look:** a person's spoken row ([`Talk::spoke`]), and a
//!   `text_side` ask or remember ([`Talk::asked`]). The voice's own rows
//!   start nothing: they ride along as context.
//! - **One run in flight.** A look stands in the session's turn line beside
//!   the talk (`turn_line`: the turn lock alone), so a typed turn running is
//!   the run in flight too. A look waiting in line reads what comes
//!   meanwhile; rows that come while one runs reach it at its next step (its
//!   mailbox, `AgentManager::queue_run_notice`), and one more look follows it.
//! - **Asks** join the text run in flight at its next step, by the same
//!   mailbox: a running look's own run, kept as it begins
//!   ([`a_held_run_began`], handed over by `chat::runtime`), never a run
//!   guessed from the session's; before it begins an ask is batched and sent
//!   the moment it does ([`where_an_ask_goes`]). With no look, a typed turn
//!   in flight takes it, else a look starts at once.
//! - **The floor:** [`WATCH_FLOOR`] holds person rows back only while the
//!   rate limit pushes back (a look that failed on it); an ask never waits,
//!   nor the last look after the hang-up (`floor_holds`).
//! - **A background task's end** while a talk of its agent is open
//!   ([`task_end_beside_the_talk`]): its turn stands beside the talk (the
//!   turn lock alone, as typed words do), its notice kept as a row as ever.
//!   As the turn starts, while a talk with a voice is still open, a note
//!   beside it says the voice is talking ([`note_beside_the_talk`]), so it
//!   can tell her the result (design § 7.1, U4).
//! - **Hang-up** ([`Talk::hung_up`]): one last look over the rest, its note
//!   saying the talk is over; asks still open go on to their end.
//! - **Which run serves an ask**, and how that run ended, is kept here in
//!   process ([`Talk::served`]): the view reads it to close an ask by a Did of
//!   that run, or by the run's end (`talk_view`).
//!
//! A look's note rides as the run's last message, never a row
//! (`TurnStart::keeps_its_kickoff`); its reply is held
//! (`TurnStart::holds_its_reply`): a SILENT or empty one leaves nothing, any
//! other is kept as her reply in the chat ([`reply_kept`]). A model that
//! answers nothing ends the run clean (`engine/held_loop_tests.rs`): an empty
//! look is SILENT, never a failure ([`ended_of`]).
//!
//! The phone's text side keeps a copy of this watch
//! (`linggen-mobile` `talk_watch.dart`). Its decisions are exported as cases
//! (`watch_cases.json`, built by `watch/cases.rs`) that both suites run.

use super::Talk;
use crate::engine::agent::AgentRunStatus;
use crate::engine::look::TalkAsks;
use crate::engine::permission::PermissionMode;
use crate::engine::side::Side;
use crate::engine::turn_place::entrance::LiveState;
use crate::engine::turn_place::{TurnPlace, TurnSettings};
use crate::server::chat::policy::{turn_policy, TurnBy};
use crate::server::chat::{self, ChatRunCtx, ModelBy, TurnStart};
use crate::server::ServerState;
use crate::util::LockExt;
use linggen_engine::prompts::keys;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Who starts a look. Started in this file alone.
const START: TurnStart = TurnStart::BesideTheTalk;
/// How long a person's row waits for a look after the rate limit pushed one
/// back. An ask never waits for it.
pub(crate) const WATCH_FLOOR: Duration = Duration::from_secs(30);
/// How much of one spoken line a look's mid-run notice quotes.
const SAID_CHARS: usize = 600;

/// Where the talk's text side works: what its looks are run as, the talk's
/// own seat (`turn::stand_to_talk`).
#[derive(Clone, Default)]
pub(crate) struct Seat {
    pub(crate) root: PathBuf,
    pub(crate) place: TurnPlace,
    pub(crate) creator: &'static str,
    pub(crate) level: PermissionMode,
}

/// The watch of one talk.
#[derive(Default)]
pub(crate) struct Watch(Mutex<State>);

#[derive(Default)]
struct State {
    look: Look,
    /// How many looks were started: each one's number.
    looks: u64,
    /// A person spoke, or an ask came, that the running look has not read:
    /// another follows it.
    more: bool,
    /// An ask waits for the next look: it starts past the floor.
    asked: bool,
    /// The rate limit pushed back: person rows wait until then.
    floor_until: Option<Instant>,
    /// A look is set to start once the floor is over.
    timer: bool,
    /// The session's rows the last look read (`thread::sync` read them all).
    read_to: Option<usize>,
    /// The rows a running look has been sent, at its start or since.
    sent_to: usize,
    /// The running look's own run, once it began (`a_held_run_began`).
    run: Option<String>,
    /// Asks that came while the running look's run had not begun: each id
    /// and its notice, sent the moment it does.
    batched: Vec<(String, String)>,
    /// Which run serves each ask, by its id.
    asks: HashMap<String, Serving>,
    /// The talk is over.
    hung_up: bool,
}

/// Where the watch's look is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Look {
    #[default]
    Idle,
    /// Look `n` stands in the turn line.
    Waiting(u64),
    /// Look `n` holds the turn.
    Running(u64),
}

/// Who serves an ask, and how it ended once it has.
#[derive(Debug, Clone)]
struct Serving {
    by: By,
    /// Over, and whether it failed.
    over: Option<bool>,
    /// A `remember` ask, not dropped: while it is not over, it warrants a
    /// look's memory writes at a practice place ([`Talk::remembers`]).
    remember: bool,
}

impl Serving {
    /// Dropped by the voice, it warrants no write.
    fn dropped(&mut self) {
        self.remember = false;
    }
}

/// Whether a `remember` ask is open among `asks`: not dropped, and the run
/// serving it not over ([`Talk::remembers`], exported for the phone by
/// `cases.rs`).
fn remember_open(asks: &HashMap<String, Serving>) -> bool {
    asks.values().any(|ask| ask.remember && ask.over.is_none())
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum By {
    /// The look of this number: it reads the ask in the thread.
    Look(u64),
    /// A run it joined at its next step.
    Run(String),
}

/// What the view reads of the watch (`talk_view`).
#[derive(Debug, Default)]
pub(crate) struct Served {
    /// For each ask: the run serving it, once known, and whether that run
    /// is over and failed.
    pub(crate) asks: HashMap<String, (Option<String>, Option<bool>)>,
    /// A look runs now, serving these asks.
    pub(crate) looking: Option<Vec<String>>,
}

impl Talk {
    /// A person's line was kept: the text side looks, now or after what is
    /// in flight.
    pub(super) fn spoke(self: &Arc<Self>, state: &Arc<ServerState>) {
        let mut st = self.watch.0.lock_ok();
        match st.look {
            // It reads everything when it holds the turn.
            Look::Waiting(_) => {}
            Look::Running(_) => {
                let from = st.sent_to;
                drop(st);
                // Told at its next step; one more look only when it ended first.
                if !self.send_said(state, from) {
                    let mut st = self.watch.0.lock_ok();
                    if st.look == Look::Idle {
                        self.look_soon(state, &mut st);
                    } else {
                        st.more = true;
                    }
                }
            }
            Look::Idle => self.look_soon(state, &mut st),
        }
    }

    /// The voice asked (`ask`) or asked to keep (`remember`) `what`, under
    /// the ask's id: it joins the text run in flight, or a look starts now.
    pub(super) fn asked(
        self: &Arc<Self>,
        state: &Arc<ServerState>,
        (id, what, remember): (&str, &str, bool),
    ) {
        let key = if remember {
            keys::TALK_REMEMBER
        } else {
            keys::TALK_ASKED
        };
        let notice = prompt(key, &[("id", id), ("what", what)]);
        let mut st = self.watch.0.lock_ok();
        let joined = match where_an_ask_goes(&st) {
            AskGoes::ReadBy(n) => Some(By::Look(n)),
            AskGoes::Batched(n) => {
                st.batched.push((id.to_string(), notice));
                Some(By::Look(n))
            }
            AskGoes::ToItsRun(run) => state
                .manager
                .queue_run_notice(&run, notice)
                .then_some(By::Run(run)),
            AskGoes::JoinOrLook => self.join(state, &notice).map(By::Run),
        };
        // Nothing took it (the run it went to has ended): the next look reads it.
        let by = joined.unwrap_or_else(|| {
            (st.more, st.asked) = (true, true);
            By::Look(st.looks + 1)
        });
        let look = matches!(by, By::Look(_)) && st.look == Look::Idle;
        st.asks.insert(
            id.to_string(),
            Serving {
                by,
                over: None,
                remember,
            },
        );
        if look {
            self.start_look(state, &mut st);
        }
    }

    /// The voice dropped the ask `id`: a run serving it hears so at its next
    /// step. A look still waiting reads it in the thread.
    pub(super) fn dropped(&self, state: &ServerState, id: &str) {
        let (serving, look) = {
            let mut st = self.watch.0.lock_ok();
            if let Some(ask) = st.asks.get_mut(id) {
                ask.dropped();
            }
            (st.asks.get(id).cloned(), st.look)
        };
        let run = match serving {
            Some(Serving {
                by: By::Run(run),
                over: None,
                ..
            }) => run,
            // The look for it holds the turn: its own run, or not yet begun.
            Some(Serving {
                by: By::Look(n),
                over: None,
                ..
            }) if look == Look::Running(n) => {
                let mut st = self.watch.0.lock_ok();
                st.batched.retain(|(ask, _)| ask != id);
                let Some(run) = st.run.clone() else {
                    return;
                };
                run
            }
            _ => return,
        };
        let notice = prompt(keys::TALK_DROPPED, &[("id", id)]);
        state.manager.queue_run_notice(&run, notice);
    }

    /// The talk is over: one last look over the rest, when there is any.
    pub(super) fn hung_up(self: &Arc<Self>, state: &Arc<ServerState>) {
        let mut st = self.watch.0.lock_ok();
        st.hung_up = true;
        let rest =
            st.asks.values().any(|ask| ask.over.is_none()) || self.said_since(state, st.read_to);
        match st.look {
            Look::Waiting(_) => {}
            Look::Running(_) => st.more = true,
            Look::Idle if rest => self.look_soon(state, &mut st),
            Look::Idle => {}
        }
    }

    /// Whether a `remember` ask of the voice's is open: not dropped, and the
    /// run serving it not over. Read when a look writes memory at a practice
    /// place (`engine::look`); the whole run that serves it may write.
    fn remembers(&self, state: &ServerState) -> bool {
        let mut st = self.watch.0.lock_ok();
        settle_joined(state, &self.session, &mut st.asks);
        remember_open(&st.asks)
    }

    /// Which run serves each ask, as the view reads it.
    pub(crate) fn served(&self, state: &ServerState) -> Served {
        let mut st = self.watch.0.lock_ok();
        let running = match st.look {
            Look::Running(n) => Some((n, st.run.clone())),
            Look::Idle | Look::Waiting(_) => None,
        };
        settle_joined(state, &self.session, &mut st.asks);
        let run_of = |by: &By| match (by, &running) {
            (By::Run(run), _) => Some(run.clone()),
            (By::Look(n), Some((now, run))) if n == now => run.clone(),
            (By::Look(_), _) => None,
        };
        let asks = st
            .asks
            .iter()
            .map(|(id, s)| (id.clone(), (run_of(&s.by), s.over)))
            .collect();
        let looking = running.map(|(n, _)| {
            let by = By::Look(n);
            st.asks
                .iter()
                .filter(|(_, s)| s.by == by)
                .map(|(id, _)| id.clone())
                .collect()
        });
        Served { asks, looking }
    }

    /// A person's row: a look now, or once the floor is over. After the
    /// hang-up the last look never waits for the floor: it takes its place in
    /// the turn line now, before the talk lets the session go, so a turn that
    /// waited for the talk comes after it (a timer would let that turn in
    /// first). Its cost: one more request the rate limit may refuse.
    fn look_soon(self: &Arc<Self>, state: &Arc<ServerState>, st: &mut State) {
        let Some(until) = floor_holds(st, Instant::now()) else {
            self.start_look(state, st);
            return;
        };
        st.more = true;
        if std::mem::replace(&mut st.timer, true) {
            return;
        }
        let (state, talk) = (state.clone(), self.clone());
        tokio::spawn(async move {
            tokio::time::sleep_until(until.into()).await;
            let mut st = talk.watch.0.lock_ok();
            st.timer = false;
            if st.look == Look::Idle && std::mem::take(&mut st.more) {
                talk.start_look(&state, &mut st);
            }
        });
    }

    /// Start a look: its place in the session's turn line is taken now, so
    /// what comes after it waits behind it.
    fn start_look(self: &Arc<Self>, state: &Arc<ServerState>, st: &mut State) {
        st.looks += 1;
        let n = st.looks;
        st.look = Look::Waiting(n);
        (st.more, st.asked) = (false, false);
        let line = state.manager.session_turn(&self.session);
        let (_, place) = chat::helpers::take_turn_place_beside_the_talk(line);
        let (state, talk) = (state.clone(), self.clone());
        tokio::spawn(async move {
            let ended = look(&state, &talk, n, place).await;
            talk.looked(&state, n, ended);
        });
    }

    /// Look `n` is over: `ended`, its run and whether it failed, and whether
    /// the rate limit refused it. Another follows when more came.
    fn looked(self: &Arc<Self>, state: &Arc<ServerState>, n: u64, ended: Option<Ended>) {
        let mut guard = self.watch.0.lock_ok();
        let st = &mut *guard;
        st.look = Look::Idle;
        st.run = None;
        // Batched for a run that never began: the next look reads them.
        let next = By::Look(st.looks + 1);
        for (id, _) in std::mem::take(&mut st.batched) {
            if let Some(ask) = st.asks.get_mut(&id) {
                ask.by = next.clone();
                (st.more, st.asked) = (true, true);
            }
        }
        let by = By::Look(n);
        let (run, failed) = match &ended {
            Some(ended) => (ended.run.clone(), Some(ended.failed)),
            None => (None, Some(true)),
        };
        for ask in st.asks.values_mut().filter(|ask| ask.by == by) {
            if let Some(run) = &run {
                ask.by = By::Run(run.clone());
            }
            ask.over = failed;
        }
        if ended.as_ref().is_some_and(|ended| ended.rate_limited) {
            st.floor_until = Some(Instant::now() + WATCH_FLOOR);
        }
        if !st.more {
            return;
        }
        match std::mem::take(&mut st.asked) {
            true => self.start_look(state, st),
            false => {
                st.more = false;
                self.look_soon(state, st);
            }
        }
    }

    /// The running look `n`'s own run began: kept, and what was batched for
    /// it sent now; its loop reads its mailbox at the top of every step.
    fn its_run_began(&self, manager: &crate::engine::agent::AgentManager, n: u64, run: &str) {
        let mut st = self.watch.0.lock_ok();
        if st.look != Look::Running(n) {
            return;
        }
        st.run = Some(run.to_string());
        for (id, notice) in std::mem::take(&mut st.batched) {
            if manager.queue_run_notice(run, notice) {
                if let Some(ask) = st.asks.get_mut(&id) {
                    ask.by = By::Run(run.to_string());
                }
            }
        }
    }

    /// Send `notice` to a typed turn in flight, with no look: the run it reached.
    fn join(&self, state: &ServerState, notice: &str) -> Option<String> {
        let run = text_run_in_flight(state, self)?;
        state
            .manager
            .queue_run_notice(&run, notice.to_string())
            .then_some(run)
    }

    /// What was said aloud since row `from`, sent to the running look:
    /// whether it reached it.
    fn send_said(&self, state: &ServerState, from: usize) -> bool {
        let Ok((total, rows)) = state
            .manager
            .global_sessions
            .rows_since(&self.session, from)
        else {
            return false;
        };
        let lines: Vec<String> = rows.iter().filter_map(said).collect();
        if lines.is_empty() {
            return true;
        }
        let notice = prompt(keys::TALK_SAID, &[("lines", &lines.join("\n"))]);
        let run = self.watch.0.lock_ok().run.clone();
        let sent = run.is_some_and(|run| state.manager.queue_run_notice(&run, notice));
        if sent {
            self.watch.0.lock_ok().sent_to = total;
        }
        sent
    }

    /// Whether a person has spoken since row `from` (never read: since the
    /// talk began).
    fn said_since(&self, state: &ServerState, from: Option<usize>) -> bool {
        let from = from.unwrap_or(self.from_row);
        let (_, rows) = state
            .manager
            .global_sessions
            .rows_since(&self.session, from)
            .unwrap_or_default();
        a_person_spoke(&rows)
    }
}

/// Until when person rows wait for a look: the floor, while it holds and
/// the talk is not over (`Talk::look_soon`).
fn floor_holds(st: &State, now: Instant) -> Option<Instant> {
    st.floor_until.filter(|until| *until > now && !st.hung_up)
}

/// Whether a person said any of `rows` aloud in a talk: the one test of it
/// (a look's need, a spoken answer to a card: `text_side`).
pub(super) fn a_person_spoke(rows: &[crate::state_fs::sessions::ChatMsg]) -> bool {
    rows.iter()
        .any(|row| row.side() == Side::Voice && !row.is_observation && row.author().is_person())
}

/// A background task of `agent` ended in `session`: when a talk of that
/// agent is open there, its turn's place in line beside the talk (it waits
/// for no talk to end). `None` with no such talk: it waits for the floor as
/// every engine-started turn does (`turn_line`). The one place a task's end
/// stands beside a talk. What its turn is told of the talk is decided when
/// it starts ([`note_beside_the_talk`]): the talk may have ended, or
/// switched modes, while it waited.
pub(crate) fn task_end_beside_the_talk(
    state: &ServerState,
    session: &str,
    agent: &str,
) -> Option<chat::helpers::TurnSlot> {
    crate::server::resident::running_talk(session).filter(|talk| talk.agent == agent)?;
    let line = state.manager.session_turn(session);
    let (_, place) = chat::helpers::take_turn_place_beside_the_talk(line);
    Some(place)
}

/// The note beside a task end's turn of `agent` in `session` as it starts,
/// its turn lock held: while a talk of that agent with a voice is open,
/// that her voice is talking and how to tell her (`talk.toml`
/// `[task_ended]`). None with no talk, or a talk with no voice (cascade:
/// the turn answers for the ear, `mode::answers_aloud`). A note beside the
/// turn, never the notice's row: the chat shows the notice as it came.
pub(crate) fn note_beside_the_talk(session: &str, agent: &str) -> Option<String> {
    crate::server::resident::running_talk(session)
        .filter(|talk| talk.agent == agent && talk.has_a_voice())
        .map(|_| prompt(keys::TALK_TASK_ENDED, &[]))
}

/// How a look's run ended.
struct Ended {
    run: Option<String>,
    failed: bool,
    rate_limited: bool,
}

/// One look: its place in line, then a typed turn of the text side at the
/// talk's place, on a note that is no row. `None` when it never ran.
async fn look(
    state: &Arc<ServerState>,
    talk: &Arc<Talk>,
    n: u64,
    place: chat::helpers::TurnSlot,
) -> Option<Ended> {
    let _held = place.await;
    // A restart under way starts none.
    let gate = crate::server::admission::enter(&state.admission).await?;
    let session = talk.session.as_str();
    let seat = &talk.seat;
    let engine = state
        .manager
        .get_or_create_session_agent(session, &seat.root, &talk.agent)
        .await
        .ok()?;
    let mut engine = engine.lock().await;
    let (total, since) = {
        let mut st = talk.watch.0.lock_ok();
        (st.look, st.run) = (Look::Running(n), None);
        let from = st.read_to.unwrap_or(talk.from_row);
        let (total, rows) = state
            .manager
            .global_sessions
            .rows_since(session, from)
            .unwrap_or_default();
        (st.read_to, st.sent_to) = (Some(total), total);
        (total, rows.iter().filter(|row| said(row).is_some()).count())
    };
    tracing::info!(
        "[live] {} looks ({n}) at {since} new lines, row {total}",
        talk.id
    );
    let view = crate::server::talk_view::talk_view(state, session, talk.from_row)
        .await
        .render();
    let key = match talk.ended() {
        None => keys::TALK_LOOK,
        Some(_) => keys::TALK_AFTER,
    };
    let note = prompt(key, &[("lines", &since.to_string()), ("view", &view)]);
    // Only the owner opens a talk (`routes::who_may`).
    let policy = turn_policy(TurnBy::Owner);
    chat::typed_spec(
        state,
        session,
        &engine,
        &policy,
        (seat.creator, Some(seat.level)),
    )
    .apply(&mut engine);
    let ctx = ChatRunCtx {
        state: state.clone(),
        manager: state.manager.clone(),
        events_tx: state.events_tx.clone(),
        root: seat.root.clone(),
        agent_id: talk.agent.clone(),
        session_id: Some(session.to_string()),
        clean_msg: note,
        images: Vec::new(),
        policy,
        sender: None,
        via: None,
        start: START,
        place: seat.place.clone(),
        // The last look after a switch to cascade speaks to the ear.
        turn: TurnSettings {
            aloud: super::mode::answers_aloud(START, false, Some(talk.floor_mode())),
            look: Some(crate::engine::look::Look(Arc::new(TalkOfALook {
                state: state.clone(),
                talk: talk.clone(),
            }))),
            ..Default::default()
        },
    };
    drop(gate);
    let _awaiting = AwaitingRun::of(talk, n);
    chat::run_session_turn(
        &ctx,
        &mut engine,
        &state.manager,
        None,
        (LiveState::Read, ModelBy::TheMembersKeptModel),
    )
    .await;
    let run = engine.last_run_id.clone();
    keep_the_reply(&ctx, &mut engine, run.as_deref()).await;
    let ended = how_it_ended(state, session, run);
    // A talk with a voice still open shows the voice's turn at work: nothing
    // closes it. A cascade talk has no turn of its own to show.
    if !crate::server::resident::running_talk(session).is_some_and(|open| open.has_a_voice()) {
        chat::close_turn(
            state,
            talk.agent.clone(),
            Some(session.to_string()),
            ended.run.clone(),
        )
        .await;
    }
    Some(ended)
}

/// The talk beside a look, as its memory writes read it (`engine::look`):
/// whether a `remember` ask of the voice's is open, from this talk's own
/// watch, at the moment of the write — after the hang-up too, when the talk
/// is no longer running. Made for a look alone, here.
struct TalkOfALook {
    state: Arc<ServerState>,
    talk: Arc<Talk>,
}

impl TalkAsks for TalkOfALook {
    fn remember_is_open(&self) -> bool {
        self.talk.remembers(&self.state)
    }
}

/// A look's reply, held (`TurnStart::holds_its_reply`): a SILENT one leaves
/// nothing, in the file or in the engine's thread; any other is kept as her
/// reply in the chat. A SILENT after words, at a next step it was told
/// more, keeps the words (`keep_last_reply`).
async fn keep_the_reply(
    ctx: &ChatRunCtx,
    engine: &mut crate::engine::AgentEngine,
    run: Option<&str>,
) {
    chat::thread::forget_silences(engine, &ctx.agent_id);
    let Some(reply) = engine.last_assistant_text.clone() else {
        return;
    };
    if reply_kept(&ctx.agent_id, &reply).is_none() {
        return;
    }
    let session = ctx.session_id.as_deref();
    let (manager, events) = (&ctx.manager, &ctx.events_tx);
    chat::helpers::persist_and_emit_message(
        manager,
        events,
        &ctx.root,
        &ctx.agent_id,
        &ctx.agent_id,
        "user",
        &reply,
        session,
        false,
        run,
    )
    .await;
}

/// What of a look's held reply is kept in the chat: nothing when it is
/// empty or SILENT, else all of it.
pub(super) fn reply_kept<'a>(agent: &str, reply: &'a str) -> Option<&'a str> {
    if reply.trim().is_empty() || crate::server::resident::is_silent_reply(agent, reply) {
        return None;
    }
    Some(reply)
}

/// How the look's run ended, by the session's outcome: still this run's,
/// since the look holds the session's turn (any top-level run's start
/// clears it; a finished run's record is gone).
fn how_it_ended(state: &ServerState, session: &str, run: Option<String>) -> Ended {
    let outcome = state
        .manager
        .run_store
        .outcome(session)
        .filter(|o| Some(&o.run_id) == run.as_ref())
        .map(|o| (o.status, o.cannot_run));
    ended_of(run, outcome)
}

/// How a look ended, from its run (none: it never began) and that run's
/// status and why it could not run. A run that completed did not fail,
/// whatever it said (an empty answer completes: `held_loop_tests`).
fn ended_of(
    run: Option<String>,
    outcome: Option<(AgentRunStatus, Option<crate::cannot_run::CannotRun>)>,
) -> Ended {
    use crate::cannot_run::CannotRun;
    use crate::provider::error::ProviderErrorKind;
    let failed = run.is_none()
        || outcome
            .as_ref()
            .is_some_and(|(status, _)| *status != AgentRunStatus::Completed);
    let rate_limited = outcome
        .and_then(|(_, why)| why)
        .is_some_and(|why| match why {
            CannotRun::UsageLimit { .. } => true,
            CannotRun::Provider { kind, .. } => kind == ProviderErrorKind::RateLimit,
            _ => false,
        });
    Ended {
        run,
        failed,
        rate_limited,
    }
}

/// The asks that joined a run now over: how it ended.
/// A finished run's record is removed, so its end is read from the
/// session's outcome; once a later run has cleared that, the ask is read as
/// done (the view is rebuilt on the run's own end, so that is rare).
fn settle_joined(state: &ServerState, session: &str, asks: &mut HashMap<String, Serving>) {
    let store = &state.manager.run_store;
    for ask in asks.values_mut().filter(|ask| ask.over.is_none()) {
        let By::Run(run) = &ask.by else { continue };
        if store
            .get_run(run)
            .is_some_and(|r| r.status == AgentRunStatus::Running)
        {
            continue;
        }
        let outcome = store.outcome(session).filter(|o| &o.run_id == run);
        ask.over = Some(outcome.is_some_and(|o| o.status != AgentRunStatus::Completed));
    }
}

/// Where an ask goes, by where the watch's look is: the one decision of it.
#[derive(Debug, PartialEq, Eq)]
enum AskGoes {
    /// Look `n` stands in line: it reads the ask's row at its start.
    ReadBy(u64),
    /// Look `n` holds the turn and its run has not begun: batched, sent the
    /// moment it does, never to another run.
    Batched(u64),
    /// The running look's own run, at its next step.
    ToItsRun(String),
    /// No look: a typed turn in flight, else a new look.
    JoinOrLook,
}

fn where_an_ask_goes(st: &State) -> AskGoes {
    match (st.look, &st.run) {
        (Look::Waiting(n), _) => AskGoes::ReadBy(n),
        (Look::Running(n), None) => AskGoes::Batched(n),
        (Look::Running(_), Some(run)) => AskGoes::ToItsRun(run.clone()),
        (Look::Idle, _) => AskGoes::JoinOrLook,
    }
}

/// The looks whose run has not begun yet, by session: the talk and the
/// look's number. A look holds its session's turn, so the next held run of
/// its agent to begin there is its own.
static AWAITING: Mutex<Vec<(String, std::sync::Weak<Talk>, u64)>> = Mutex::new(Vec::new());

/// Held while a look's turn runs: its run, as it begins, is handed to it.
struct AwaitingRun(String, u64);

impl AwaitingRun {
    fn of(talk: &Arc<Talk>, n: u64) -> Self {
        let mut awaiting = AWAITING.lock_ok();
        awaiting.retain(|(session, _, _)| session != &talk.session);
        awaiting.push((talk.session.clone(), Arc::downgrade(talk), n));
        Self(talk.session.clone(), n)
    }
}

impl Drop for AwaitingRun {
    fn drop(&mut self) {
        AWAITING
            .lock_ok()
            .retain(|(session, _, n)| !(session == &self.0 && *n == self.1));
    }
}

/// A held turn's run began (`chat::runtime`, the one place a turn's run is
/// begun): when it is a look's, the look keeps it.
pub(crate) fn a_held_run_began(
    manager: &crate::engine::agent::AgentManager,
    session: Option<&str>,
    agent: &str,
    run: &str,
) {
    let Some(session) = session else { return };
    let found = {
        let mut awaiting = AWAITING.lock_ok();
        let at = awaiting.iter().position(|(s, talk, _)| {
            s == session && talk.upgrade().is_some_and(|t| t.agent == agent)
        });
        at.map(|at| awaiting.remove(at))
    };
    if let Some((_, talk, n)) = found {
        if let Some(talk) = talk.upgrade() {
            talk.its_run_began(manager, n, run);
        }
    }
}

/// A typed turn in flight in the talk's session, when no look runs: a
/// top-level run of its agent that is not the voice's.
fn text_run_in_flight(state: &ServerState, talk: &Talk) -> Option<String> {
    let voice = talk.run();
    let runs = state.manager.run_store.list_runs(Some(&talk.session));
    runs.into_iter()
        .find(|run| {
            run.parent_run_id.is_none()
                && run.agent_id == talk.agent
                && run.status == AgentRunStatus::Running
                && Some(&run.run_id) != voice.as_ref()
        })
        .map(|run| run.run_id)
}

/// A spoken line of the talk, as a notice quotes it.
fn said(row: &crate::state_fs::sessions::ChatMsg) -> Option<String> {
    if row.is_observation || row.side() != Side::Voice {
        return None;
    }
    Some(quoted(row.author().is_person(), &row.content))
}

/// One spoken line as a notice quotes it: who said it, and its first
/// [`SAID_CHARS`] characters.
fn quoted(person: bool, words: &str) -> String {
    let who = if person { "them" } else { "you, aloud" };
    let words: String = words.trim().chars().take(SAID_CHARS).collect();
    format!("{who}: {words}")
}

/// One of the watch's texts (`prompts/talk.toml`, a user's override over it).
fn prompt(key: &str, vars: &[(&str, &str)]) -> String {
    use linggen_engine::prompts::PromptStore;
    static PROMPTS: std::sync::LazyLock<PromptStore> =
        std::sync::LazyLock::new(|| PromptStore::load(Some(&PromptStore::default_override_dir())));
    PROMPTS.render_or_fallback(key, vars)
}

#[cfg(test)]
mod cases;

#[cfg(test)]
mod tests {
    use super::*;

    /// The floor holds person rows back while the rate limit pushes back,
    /// and never the hang-up's last look: it takes its place in line at
    /// once, so a turn that waited for the talk comes after it.
    #[test]
    fn the_floor_never_holds_the_last_look() {
        let now = Instant::now();
        let mut st = State {
            floor_until: Some(now + WATCH_FLOOR),
            ..Default::default()
        };
        assert_eq!(floor_holds(&st, now), st.floor_until);
        st.hung_up = true;
        assert_eq!(floor_holds(&st, now), None);
        st = State {
            floor_until: Some(now),
            ..Default::default()
        };
        assert_eq!(floor_holds(&st, now), None, "a floor that is over");
    }

    /// An ask goes to the running look's own run, and to no other: before
    /// that run began it is batched for it; a look in line reads it at its
    /// start; only with no look does a typed turn in flight take it.
    #[test]
    fn an_ask_joins_only_the_looks_own_run() {
        let mut st = State {
            look: Look::Waiting(3),
            ..Default::default()
        };
        assert_eq!(where_an_ask_goes(&st), AskGoes::ReadBy(3));
        st.look = Look::Running(3);
        assert_eq!(where_an_ask_goes(&st), AskGoes::Batched(3));
        st.run = Some("run-look".into());
        assert_eq!(where_an_ask_goes(&st), AskGoes::ToItsRun("run-look".into()));
        st = State::default();
        assert_eq!(where_an_ask_goes(&st), AskGoes::JoinOrLook);
    }
}
