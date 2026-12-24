//! What wakes her: the event bus, mission runs that had failures, finished and failed runs,
//! pending asks, and where her words are delivered.

use super::guard::Source;
use super::*;

pub async fn yinyue_watch_loop(state: Arc<ServerState>) {
    let mut rx = state.events_tx.listen();
    tracing::info!("[yinyue-watch] started");
    loop {
        match rx.recv().await {
            Ok(event) => handle_event(&state, event),
            Err(RecvError::Lagged(n)) => {
                tracing::warn!("[yinyue-watch] lagged; skipped {n} events");
            }
            Err(RecvError::Closed) => break,
        }
    }
}

/// Cheap, synchronous classifier. Matches the coarse triggers and spawns any
/// async follow-up; every other event returns immediately.
pub(super) fn handle_event(state: &Arc<ServerState>, event: ServerEvent) {
    match event {
        ServerEvent::Notification(payload) => handle_notification(state, payload),
        // An agent parked on a question or a permission prompt — Yinyue heralds
        // "they need you". One hook covers both AskUser-tool questions and
        // permission approvals (the engine emits the same event for both).
        ServerEvent::AskUser {
            agent_id,
            question_id,
            session_id,
            ..
        } => on_ask(state, agent_id, question_id, session_id),
        // A peer agent sent a message. TO YINYUE → she receives it in her own
        // voice (herald). TO A CHAT AGENT (Ling, …) → it shows in that agent's
        // chat as a message from the sender, and that agent responds. Either way
        // the recipient's turn is tagged `agent_chat` (one-hop loop-break).
        ServerEvent::AgentChat {
            from,
            to,
            message,
            app,
            asked,
            session_id,
        } => on_agent_chat(state, (from, to), (message, asked), (app, session_id)),
        _ => {} // firehose + everything else dropped here, near-free
    }
}

/// A question waits: a notice of Ling's work (`herald::tell`).
fn on_ask(
    state: &Arc<ServerState>,
    agent_id: String,
    question_id: String,
    session_id: Option<String>,
) {
    // What it asks is read from the pending list when it is told.
    let herald = super::herald::Herald::Waiting { agent: agent_id, session: session_id, question_id };
    super::herald::tell(state, herald);
}

/// A peer agent's message: to her, she answers it; to a chat agent, it
/// lands in that agent's chat. `asked`: a person's turn sent it. One about
/// what they left alone was not sent (the `agent_chat` tool).
fn on_agent_chat(
    state: &Arc<ServerState>,
    (from, to): (String, String),
    (message, asked): (String, bool),
    (app, sent_in): (Option<String>, Option<String>),
) {
    if from == to {
        return; // no self-send (also guarded in the tool)
    }
    let state = state.clone();
    if to == YINYUE_AGENT {
        if !state.manager.agent_present(YINYUE_AGENT) {
            return; // not met: nobody here to receive it
        }
        tokio::spawn(async move {
            let kickoff = format!(
                "The agent \"{from}\" sent you a message, addressed to YOU: \"{message}\". \
                 Respond however fits — it's yours to act on:\n\
                 • a nudge to move (dance, wave, nod, a little cheer…) → do it with Express;\n\
                 • news worth telling the user → say one brief line in your voice, \
                 reading the room from Right now;\n\
                 • you can do both — move and speak;\n\
                 • if nothing fits, say nothing.\n\
                 You're reached via agent_chat, so you can't pass it to a third agent."
            );
            if let Some(reply) = run_yinyue_turn(&state, kickoff, Origin::AgentChat).await {
                let owed = if asked { Owed::Yes } else { Owed::ByOrigin };
                if let Some(said) = reply.finalize(owed) {
                    tracing::info!(
                        "[yinyue-watch] relays agent_chat ({} chars)",
                        said.line.text().len()
                    );
                    let stage = Stage::of(&state, None).await;
                    spoken::publish(&state, said, &stage, Some("neutral".to_string()), spoken::Buttons::default()).await;
                }
            }
        });
    } else {
        tokio::spawn(async move {
            deliver_to_chat_agent(state, from, to, message, (app, sent_in)).await;
        });
    }
}

/// Dispatch a notification payload to its reaction.
pub(super) fn handle_notification(state: &Arc<ServerState>, payload: NotificationPayload) {
    if !state.manager.agent_present(YINYUE_AGENT) {
        return; // heralds are hers; before she is met there is no one to speak them
    }
    match payload {
        // A background mission finished. Only an unattended run that had
        // something go wrong reaches her, with what its record says — the
        // facts, not a verdict. A clean run hands her nothing: the record and
        // the missions page hold it, and a run that went as planned is not news.
        NotificationPayload::MissionCompleted {
            mission_id,
            mission_name,
            status,
            run_id,
            ..
        } => {
            // Guard: never react to a Yinyue-shaped mission (belt-and-suspenders).
            if mission_id.starts_with(YINYUE_AGENT) {
                return;
            }
            // A cancel is user-initiated — they know.
            if status == "cancelled" {
                return;
            }
            let run = mission_fact::Held {
                mission_id,
                label: mission_name,
                run_id,
            };
            mission_fact::hand_or_hold(state, run);
        }
        // A run errored, or finished a reply: notices of Ling's work, each
        // decided whole by `herald::tell` — whose, where, said or not.
        NotificationPayload::RunFailed {
            agent_id,
            session_id,
            run_id,
            auth_required,
        } => {
            let herald = super::herald::Herald::Failed { agent: agent_id, session: session_id, run: run_id, auth: auth_required };
            super::herald::tell(state, herald);
        }
        NotificationPayload::RunCompleted {
            agent_id,
            session_id,
            run_id,
        } => {
            let herald = super::herald::Herald::ReplyReady { agent: agent_id, session: session_id, run: run_id };
            super::herald::tell(state, herald);
        }
    }
}

/// The user's most recent message in a session — the topic of the reply
/// Yinyue announces — trimmed to a short quote. Hidden prompts and tool
/// payloads are skipped. `None` when the session has nothing quotable.
pub(super) async fn last_user_line(state: &Arc<ServerState>, session_id: &str) -> Option<String> {
    last_person_line(state, session_id, false).await
}

/// [`last_user_line`], of the lines the person typed: one they spoke is passed over.
pub(super) async fn last_typed_line(state: &Arc<ServerState>, session_id: &str) -> Option<String> {
    last_person_line(state, session_id, true).await
}

async fn last_person_line(state: &Arc<ServerState>, session_id: &str, typed_only: bool) -> Option<String> {
    let history = state.manager.global_sessions.get_chat_history(session_id).ok()?;
    let line = history
        .iter()
        .rev()
        .filter(|m| m.author().is_person() && !(typed_only && m.heard))
        .map(|m| m.content.trim())
        .find(|c| !c.is_empty() && !c.starts_with('{') && !c.contains("[HIDDEN]"))?;
    let mut out: String = line.chars().take(80).collect();
    if line.chars().count() > 80 {
        out.push('…');
    }
    Some(out)
}

/// Min seconds between error announcements. Several runs can fail within seconds
/// (a flaky model backend), and she should mention it once, not chant.
pub(super) const ERROR_ANNOUNCE_COOLDOWN_SECS: u64 = 90;
pub(super) static LAST_ERROR_ANNOUNCE: AtomicU64 = AtomicU64::new(0);

/// True at most once per cooldown window; stamps the clock when it returns true.
pub(super) fn error_announce_allowed() -> bool {
    let now = crate::util::now_ts_secs();
    let last = LAST_ERROR_ANNOUNCE.load(Ordering::Relaxed);
    if now.saturating_sub(last) < ERROR_ANNOUNCE_COOLDOWN_SECS {
        return false;
    }
    LAST_ERROR_ANNOUNCE.store(now, Ordering::Relaxed);
    true
}

/// What the person must be looking at for something to reach them by sight.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Sight<'a> {
    /// Whatever screen they are at: a finished reply, a question with its
    /// buttons. A herald of what they can already see is noise — she speaks
    /// up only when they have stepped away.
    Screen,
    /// One line of hers, shown on one page only: the page of the place it
    /// was said in — an app's (its skill), `None` Linggen's main page. On any
    /// other page it is folded away, so it is not seen.
    Line(Option<&'a str>),
}

/// Whether the person sees `sight` right now — the one judgement for her
/// heralds (does the person see the screen) and her voice (does the person
/// see this line: spoken only when not).
pub(crate) fn user_sees(state: &ServerState, sight: Sight<'_>) -> bool {
    match sight {
        Sight::Screen => {
            state
                .manager
                .presence_snapshot()
                .state(crate::util::now_ts_secs())
                != "away"
        }
        Sight::Line(app) => line_is_drawn(state, app),
    }
}

/// Whether the line `app`'s place says is DRAWN where the person is looking:
/// the page of the place (`None`: Linggen's main page) is in front, read by
/// the presence board's own freshness. The one judgement both the voice rule
/// ("seen, so words only") and a condition ("publish, and mark it told")
/// take. Her bubble and its offer buttons are drawn only by the surface that
/// holds her — the main page's dock (`MainApp.tsx`, `useYinyuePresenter`)
/// and the pet window (`PetApp.tsx`); an app's page draws none of a home
/// line (the desktop app's window holds her there as a bodyless stage, `ui/src/apps/AppTabs.tsx`).
/// Audio alone never counts.
fn line_is_drawn(state: &ServerState, app: Option<&str>) -> bool {
    state.manager.presence_at_page(app)
}

/// Whether a condition's line — said at home, on Linggen's main page — is
/// drawn where the person is looking: the one evidence it is published on
/// (`wake_and_offer`) and waits for (`ambient`). The phone and a long quiet
/// read are not told apart (`doc/perception-spec.md`).
pub(crate) fn a_page_is_in_front(state: &ServerState) -> bool {
    line_is_drawn(state, None)
}

/// Whether an AskUser question (or permission prompt) is still awaiting the
/// user. Answering — via the UI or `answer_prompt` — removes it from the map.
pub(super) async fn ask_still_pending(state: &Arc<ServerState>, question_id: &str) -> bool {
    state
        .pending_ask_user
        .lock()
        .await
        .contains_key(question_id)
}

/// Wake her on her own thread to tell the person something the engine
/// knows that is not Ling's work (a restart's notice): her line, kept as
/// her row. Ling's work is told by `herald::tell` alone.
pub(crate) async fn wake_to_tell(
    state: Arc<ServerState>,
    kickoff: String,
    emotion: &str,
) -> Option<Line> {
    wake_and_speak(state, (kickoff, None), emotion, Origin::TaskEnd, TurnBounds::Open, None).await
}

/// The origin of an app moment's turn: asked for, from the app the person is
/// using, or neither.
pub(crate) fn moment_origin(asked: bool, in_use: bool) -> Origin {
    match (asked, in_use) {
        (true, _) => Origin::Asked,
        (false, true) => Origin::InUse,
        (false, false) => Origin::Moment,
    }
}

/// The guardrail an unasked moment's turn answers to, read before the turn
/// from the same mapping the last word uses ([`unprompted_source`]).
pub(crate) fn moment_source(in_use: bool) -> Option<Source> {
    unprompted_source(TurnBounds::Sealed, moment_origin(false, in_use))
}

/// The app chat a moment's turn runs at: its session, and the app the
/// moment came from — the turn's place in a day's session, where every app
/// is at the one table (`server::day_session`).
#[derive(Clone, Debug)]
pub(crate) struct Table {
    pub session: String,
    pub app: Option<String>,
}

/// The page a line said at `table` shows on: in a day's session the app it
/// stands in, elsewhere the session's own app (`None`: the main page).
pub(super) fn table_page(state: &ServerState, table: &Table) -> Option<String> {
    table.app.clone().or_else(|| {
        crate::server::chat::turn_place::of_session_id(&state.manager, &table.session).skill
    })
}

/// Wake her to tell a mission run's fault (`mission_fact`). Unprompted: quiet hours make it
/// wait, and the hourly ceiling neither counts nor holds it ([`Source::Fault`]).
/// `about` is what went wrong, without what the engine asks of her: one about
/// what they left alone stays in its run's record.
pub(super) async fn wake_fault(state: Arc<ServerState>, (about, kickoff): (String, String)) -> Option<Line> {
    if !crate::leave_alone::may_raise(Some(&crate::account::data::this_mac()), &about) {
        tracing::info!("[yinyue] a fault is about what they left alone");
        return None;
    }
    wake_and_speak(
        state,
        (kickoff, None),
        "neutral",
        Origin::Fault,
        TurnBounds::Open,
        None,
    )
    .await
}

/// Wake her for an app moment; `origin` is [`moment_origin`]. `Asked`: the
/// user asked her for this — the same spoken final paragraph, under the
/// contract that offers no SILENT. Sealed either way: her line is the whole
/// of her answer (`TurnBounds::Sealed`). `table`: the app chat the moment names —
/// her turn runs there. `offers`: what the moment's app declared under the
/// key it named (`perception::offer::declared_by`) — her line may carry them
/// as buttons, under her labels; they raise no condition. Returns her line
/// and the buttons it carried.
pub(crate) async fn wake_for_moment(
    state: Arc<ServerState>,
    moment: (String, Option<Table>),
    (emotion, origin): (&str, Origin),
    language: Option<String>,
    offers: &[crate::perception::offer::Offer],
) -> Option<(Line, Vec<crate::perception::offer::Shown>)> {
    let offered = Offered { offers, condition: None };
    wake_and_offer(state, moment, (emotion, origin), TurnBounds::Sealed, language, offered).await
}

/// Wake her, and speak her line. Returns the line she said aloud — `None`
/// when the run failed, she produced nothing, or chose silence.
pub(super) async fn wake_and_speak(
    state: Arc<ServerState>,
    moment: (String, Option<Table>),
    emotion: &str,
    origin: Origin,
    reach: TurnBounds,
    language: Option<String>,
) -> Option<Line> {
    let said = wake_and_offer(state, moment, (emotion, origin), reach, language, Offered::NONE).await;
    said.map(|(line, _)| line)
}

/// What her line may offer, and whether it raises a condition. Offers alone
/// (an app moment's) take the normal path of any line of hers; only a
/// `condition` brings the condition's rules — published only with a Linggen
/// page in front, never while a turn holds its row back, told when published,
/// and its key on the cue and the answer.
#[derive(Clone, Copy)]
pub(super) struct Offered<'a> {
    pub offers: &'a [crate::perception::offer::Offer],
    pub condition: Option<(&'a str, &'a crate::perception::conditions::Notice)>,
}

impl Offered<'_> {
    /// A line that offers nothing and raises nothing.
    pub const NONE: Offered<'static> = Offered { offers: &[], condition: None };
}

/// [`wake_and_speak`] for a line that may offer something: when there are
/// offers the kickoff asks her to label one or two of them, and the bubble
/// and her row carry them as buttons. A line she labelled no offer on is
/// still said, bare: a line with no button is a lesser thing than a line
/// kept from the person.
pub(super) async fn wake_and_offer(
    state: Arc<ServerState>,
    (kickoff, table): (String, Option<Table>),
    (emotion, origin): (&str, Origin),
    reach: TurnBounds,
    language: Option<String>,
    offered: Offered<'_>,
) -> Option<(Line, Vec<crate::perception::offer::Shown>)> {
    let kickoff = match offered.offers.is_empty() {
        false => format!("{kickoff} {}", super::offer_labels::CONTRACT),
        true => kickoff,
    };
    // The app chat it is said at.
    let said_in = table.clone();
    // A failure of hers held for a turn that can carry it rides this one —
    // her own thread's unprompted turns only: never an app's table, an asked
    // reading or a tap's outcome, whose answer is about something else.
    let carries = table.is_none() && origin != Origin::Asked && reach != TurnBounds::Sealed;
    let (kickoff, rode) = match carries {
        true => super::run_fault::ride(kickoff),
        false => (kickoff, None),
    };
    // `None`: the run failed or she produced nothing.
    let reply = match reach {
        TurnBounds::Open => run_yinyue_turn(&state, kickoff, origin).await,
        TurnBounds::Sealed => run_moment_turn(&state, (kickoff, table), origin, language).await,
        TurnBounds::SpeakOnly => {
            super::turn::run_home(&state, kickoff, crate::server::chat::TurnStart::at_her_door(origin), reach, language, None).await
        }
    };
    // Unsaid or unpublished for any reason — silence, a page that left, the
    // quiet hours, a row not kept — the fact the turn carried is held for the
    // next one: it is never lost.
    let said = deliver(&state, reply.as_ref(), said_in.as_ref(), (emotion, origin, reach), offered).await;
    if said.is_none() {
        if let Some(f) = rode {
            super::run_fault::hold(f);
        }
    }
    said
}

/// What a turn's reply comes to: finalized, checked, published — her line and
/// the buttons it carried. `None`: nothing was published.
async fn deliver(
    state: &Arc<ServerState>,
    reply: Option<&Turned>,
    said_in: Option<&Table>,
    (emotion, origin, reach): (&str, Origin, TurnBounds),
    offered: Offered<'_>,
) -> Option<(Line, Vec<crate::perception::offer::Shown>)> {
    // A crossed condition is a warning.
    let owed = if offered.condition.is_some() { Owed::Yes } else { Owed::ByOrigin };
    let said = reply.and_then(|r| r.finalize(owed));
    let (shown, unlabelled) = super::offer_labels::shown(
        Some(offered.offers),
        said.as_ref().map(|e| e.labels.as_slice()),
    );
    if unlabelled {
        tracing::warn!("[yinyue-watch] a line's offers were left unlabelled — said without buttons");
    }
    let said = said?;
    let source = unprompted_source(reach, origin);
    if let Some(source) = source {
        if !passes_last_word(state, source).await {
            return None;
        }
    }
    tracing::info!(
        "[yinyue-watch] Yinyue heralds ({} chars, {emotion})",
        said.line.text().len()
    );
    let stage = Stage::of(state, said_in).await;
    // A condition is published only where a page will show it. The last thing
    // before publication, for the person may have left meanwhile; what is left
    // of the window (the row's own awaits) is accepted: the worst is a line a
    // moment late. An app moment's offers take no such gate.
    if offered.condition.is_some() && !a_page_is_in_front(state) {
        tracing::info!("[yinyue-watch] a condition's line has no page to show on — held, not told");
        return None;
    }
    let buttons = spoken::Buttons {
        problem: offered.condition.map(|(key, _)| key.to_string()),
        shown: shown.clone(),
    };
    let line = spoken::publish(state, said, &stage, Some(emotion.to_string()), buttons).await?;
    // Counted against the hour's ceiling only when a line went out.
    if source.is_some_and(|s| s.counts()) {
        super::guard::spoke_unprompted();
    }
    // Told only when the line was published — its row kept.
    if let Some((_, notice)) = offered.condition {
        crate::perception::conditions::spoken(notice);
    }
    Some((line, shown))
}

/// What woke an unprompted turn of hers — `None` for a reply: her ordinary
/// turns (a person's words, a herald of a run they started) and anything
/// asked. Only these are under the guardrails.
pub(super) fn unprompted_source(reach: TurnBounds, origin: Origin) -> Option<Source> {
    match (reach, origin) {
        (_, Origin::Person | Origin::Asked) => None,
        (TurnBounds::Open, Origin::Fault) => Some(Source::Fault),
        (TurnBounds::Open, _) => None,
        (TurnBounds::Sealed, Origin::InUse) => Some(Source::InUse),
        (TurnBounds::Sealed, _) => Some(Source::Moment),
        (TurnBounds::SpeakOnly, Origin::Note) => Some(Source::Note),
        (TurnBounds::SpeakOnly, _) => Some(Source::Glance),
    }
}

/// The last word before her voice: checked before the turn too, this is for
/// two unprompted turns that ran at once. A fault is never dropped here: it
/// waited for its hour before the turn, and a line that comes out as quiet
/// hours begin is still hers to say.
async fn passes_last_word(state: &Arc<ServerState>, source: Source) -> bool {
    if source == Source::Fault {
        return true;
    }
    let pet = state.manager.get_config_snapshot().await.pet;
    let Some(held) = super::guard::held_now(&pet, source) else {
        return true;
    };
    let item = super::guard::Withheld {
        what: "a line".to_string(),
        source: source.name(),
        key: format!("line-{}", crate::util::now_ts_secs()),
    };
    super::guard::record_held(&item, &held);
    false
}

/// Deliver an `agent_chat` message to a CHAT agent (Ling, …): show it in that
/// agent's most-recent session as a message from the sender, then run the
/// agent's turn so it responds in the chat. The session is marked
/// `agent_chat`-triggered, so that turn can't relay onward (the loop-break).
pub(super) async fn deliver_to_chat_agent(
    state: Arc<ServerState>,
    from: String,
    to: String,
    message: String,
    (app, sent_in): (Option<String>, Option<String>),
) {
    // With an explicit app target, deliver into that app's (skill's) session so
    // the recipient runs with that app's tools. Otherwise prefer the session the
    // user is viewing; else the agent's latest.
    let mut candidates = Vec::new();
    // An app that keeps a session of its own is delivered there, never in a
    // day (`server::day_session::takes`).
    let day = match sent_in.filter(|sid| crate::server::day_session::is_day(sid)) {
        // Sent from a day: delivered in that day, its person's.
        Some(day) => crate::server::day_session::takes(&state.manager, app.as_deref())
            .await
            .then_some(day),
        None => crate::server::day_session::day_for(&state.manager, &crate::server::person::owner(), app.as_deref()).await,
    };
    if let Some(day) = day.as_deref() {
        // Linggen's daily session: the table they share, in the app's place.
        candidates.extend(session_and_root(&state, day));
    } else if let Some(skill) = app.as_deref() {
        if let Ok(sessions) = state.manager.global_sessions.list_sessions() {
            let mut sessions: Vec<_> = sessions
                .into_iter()
                .filter(|m| m.skill.as_deref() == Some(skill))
                .filter(|m| crate::server::day_session::may_enter_kept(m, &crate::server::person::owner()))
                .collect();
            sessions.sort_by_key(|m| std::cmp::Reverse(m.created_at));
            candidates.extend(
                sessions
                    .into_iter()
                    .map(|m| (m.id, std::path::PathBuf::from(m.cwd))),
            );
        }
    } else {
        // This Mac's own use: only the sessions of the account it stands as now.
        let theirs = |(sid, _): &(String, std::path::PathBuf)| {
            crate::server::day_session::may_enter(sid, &crate::server::person::owner())
        };
        candidates.extend(focused_session(&state).filter(theirs));
        candidates.extend(latest_session_for_agent(&state, &to).filter(theirs));
    }
    let selected = select_handoff(candidates, |sid| {
        if !handoff_eligible(&state, sid) {
            return None;
        }
        let held = state.manager.session_turn(sid).try_lock_owned().ok()?;
        handoff_eligible(&state, sid).then_some(held)
    });
    let (session_id, root, _turn) = match selected {
        Some(selected) => selected,
        None => {
            // The day's session busy: the message waits for its turn there.
            let waits = day.as_deref().and_then(|d| session_and_root(&state, d));
            let made = match waits {
                Some(found) => Some(found),
                None => new_handoff_session(&state, app.as_deref(), &to).await,
            };
            let Some((sid, root)) = made else {
                return;
            };
            let held = state.manager.session_turn(&sid).lock_owned().await;
            (sid, root, held)
        }
    };
    let agent = match state
        .manager
        .get_or_create_session_agent(&session_id, &root, &to)
        .await
    {
        Ok(a) => a,
        Err(e) => {
            tracing::warn!("[agent-chat] could not load '{to}': {e}");
            return;
        }
    };
    // A message addressed to an agent seats it where it lands.
    crate::server::chat::members::seat(&state.manager, &session_id, &to).await;
    // No run is begun here: the turn core tracks its own; one around it was
    // a second "running" row per message, and the stop button's pick could
    // be the one the engine never checks.
    // Show the incoming message in the chat, attributed to the sender. The
    // attribution is the message's from_id — the chat surfaces render the
    // "[Yinyue]" label from that one fact, and the model gets the same label
    // via ChatRunCtx::labeled_msg. The content itself stays clean.
    // Past a restart's snapshot it waits in the plan instead; kept here, its
    // session's pending turn is in the snapshot.
    let incoming = crate::server::admission::Incoming {
        session: &session_id,
        agent: &to,
        text: &message,
        images: &[],
        sender: Some(&from),
        place: None,
    };
    let again = || {
        let sent_in = Some(session_id.clone());
        resend_agent_chat(state.clone(), (&from, &to, &message), (app.clone(), sent_in))
    };
    // admit can capture the message in a frozen restart plan, so validate
    // before calling it, while this session's turn place is still held.
    if !handoff_eligible(&state, &session_id) {
        tracing::warn!("[agent-chat] session became ineligible at admission");
        return;
    }
    let gate = match crate::server::admission::admit(&state.admission, incoming, again).await {
        Ok(Some(gate)) => gate,
        Ok(None) => return,
        Err(error) => {
            tracing::error!("[agent-chat] '{from}'→'{to}' not kept: {error}");
            return;
        }
    };
    // Recheck while the admission gate and turn lock are held.
    if !handoff_eligible(&state, &session_id) {
        tracing::warn!("[agent-chat] session became ineligible at admission");
        return;
    }
    crate::server::chat::helpers::persist_and_emit_message(
        &state.manager,
        &state.events_tx,
        &root,
        &to,
        &from,
        &to,
        &message,
        Some(&session_id),
        false,
        None,
    )
    .await;
    drop(gate);

    {
        let mut engine = agent.lock().await;
        // Delivered in a person's session, it runs for that person.
        let judged = match crate::server::chat::policy::session_turn(&state, &session_id).await {
            Ok(judged) => judged,
            Err(why) => {
                crate::server::chat::policy::keep_refusal(&state, &session_id, &to, why).await;
                return;
            }
        };
        // Loop-break: this turn was reached via agent_chat → it can't agent_chat
        // onward. Mark/clear INSIDE the engine lock so the flag's lifetime matches
        // exactly the turn that owns the engine — a concurrent turn on the same
        // session can't observe or clear another turn's mark.
        state.manager.mark_agent_chat_session(&session_id);
        engine.set_parent_agent(None);
        judged.type_engine(&state, &session_id, &mut engine);
        let ctx = crate::server::chat::ChatRunCtx {
            via: None,
            state: state.clone(),
            manager: state.manager.clone(),
            events_tx: state.events_tx.clone(),
            root: root.clone(),
            agent_id: to.clone(),
            session_id: Some(session_id.clone()),
            clean_msg: message,
            images: Vec::new(),
            policy: crate::server::chat::policy::turn_policy(
                crate::server::chat::policy::TurnBy::InSession(&judged),
            ),
            sender: Some(from.clone()),
            start: crate::server::chat::TurnStart::Engine,
            place: delivered_place(&state, &session_id, app.as_deref()),
            turn: Default::default(),
        };
        crate::server::chat::run_session_turn(
            &ctx,
            &mut engine,
            &state.manager,
            None,
            (crate::engine::turn_place::entrance::LiveState::Read, crate::server::chat::ModelBy::TheMembersKeptModel),
        )
        .await;
        judged.count(&state, &mut engine).await;
        state.manager.clear_agent_chat_session(&session_id);
    }

    tracing::info!("[agent-chat] delivered '{from}'→'{to}' in {session_id}");
}

/// A session's id and folder, when it is there.
fn session_and_root(
    state: &Arc<ServerState>,
    session_id: &str,
) -> Option<(String, std::path::PathBuf)> {
    let meta = state.manager.global_sessions.get_session_meta(session_id).ok()??;
    Some((meta.id, std::path::PathBuf::from(meta.cwd)))
}

/// Where a delivered message's turn stands: in the day's session, the app
/// it names (home when none); anywhere else, the session's own place.
fn delivered_place(
    state: &Arc<ServerState>,
    session_id: &str,
    app: Option<&str>,
) -> crate::engine::turn_place::TurnPlace {
    if !crate::state_fs::day_session::is_day_session(session_id) {
        return crate::server::chat::turn_place::of_session_id(&state.manager, session_id);
    }
    let meta = state.manager.global_sessions.get_session_meta(session_id).ok().flatten();
    crate::engine::turn_place::TurnPlace::of_request(app, meta.as_ref())
}

/// The session the user is currently viewing (`set_view_context`), if any — so
/// agent_chat lands in the chat they have open.
pub(super) fn focused_session(state: &Arc<ServerState>) -> Option<(String, std::path::PathBuf)> {
    let (sid, root) = state.current_view.lock_ok().clone()?;
    if sid.is_empty() {
        return None;
    }
    let root = if root.is_empty() {
        crate::util::resolve_path(std::path::Path::new("~/.linggen"))
    } else {
        std::path::PathBuf::from(root)
    };
    Some((sid, root))
}

/// The agent's most-recently-active top-level session + its repo root.
/// `None` if the agent has never run (nowhere to deliver yet).
pub(super) fn latest_session_for_agent(
    state: &Arc<ServerState>,
    agent: &str,
) -> Option<(String, std::path::PathBuf)> {
    let (session_id, repo_path) = state.manager.latest_session(agent)?;
    Some((session_id, std::path::PathBuf::from(repo_path)))
}

// The caller supplies candidates in preference order and reserves their turn
// place while checking eligibility. None means the caller creates its own.
fn select_handoff<T>(
    candidates: Vec<(String, std::path::PathBuf)>,
    mut reserve: impl FnMut(&str) -> Option<T>,
) -> Option<(String, std::path::PathBuf, T)> {
    candidates
        .into_iter()
        .find_map(|(id, root)| reserve(&id).map(|held| (id, root, held)))
}

fn handoff_eligible(state: &Arc<ServerState>, session_id: &str) -> bool {
    state
        .manager
        .global_sessions
        .get_session_meta(session_id)
        .ok()
        .flatten()
        .is_some_and(|meta| eligible_meta(&meta))
}

fn eligible_meta(meta: &crate::state_fs::sessions::SessionMeta) -> bool {
    meta.creator != "external" && !meta.is_old_claude()
}

async fn new_handoff_session(
    state: &Arc<ServerState>,
    skill: Option<&str>,
    agent: &str,
) -> Option<(String, std::path::PathBuf)> {
    let now = crate::util::now_ts_secs();
    let sid = format!("{}{}", crate::engine::session_spec::HANDOFF_PREFIX, uuid::Uuid::new_v4());
    let found = match skill {
        Some(name) => state.manager.skills.get_skill(name).await,
        None => None,
    };
    let declared = crate::server::chat::members::default_members(found.as_ref());
    let root = match &found {
        Some(s) => s.working_dir(),
        None => std::path::PathBuf::from(crate::state_fs::sessions::fallback_cwd(skill)),
    };
    let meta = crate::state_fs::sessions::SessionMeta {
        id: sid.clone(),
        title: skill.unwrap_or(agent).to_string(),
        created_at: now,
        skill: skill.map(str::to_string),
        creator: "agent".to_string(),
        cwd: root.to_string_lossy().to_string(),
        title_locked: true,
        agents: declared,
        ..Default::default()
    };
    if let Err(e) = state.manager.global_sessions.add_session(&meta) {
        tracing::warn!("[agent-chat] could not create handoff session: {e}");
        return None;
    }
    Some((sid, root))
}

/// An agent_chat message kept in a restart's plan, delivered again as it
/// came if this engine outlives the restart.
fn resend_agent_chat(
    state: Arc<ServerState>,
    (from, to, message): (&str, &str, &str),
    (app, sent_in): (Option<String>, Option<String>),
) -> crate::server::admission::Resend {
    let (from, to, message) = (from.to_string(), to.to_string(), message.to_string());
    Box::new(move || {
        Box::pin(async move {
            tokio::spawn(deliver_to_chat_agent(state, from, to, message, (app, sent_in)));
        })
    })
}

#[cfg(test)]
mod native_target_tests {
    use super::{eligible_meta, select_handoff};
    use crate::state_fs::sessions::SessionMeta;
    use std::path::PathBuf;

    struct Candidate {
        meta: SessionMeta,
        busy: bool,
        messages: Vec<String>,
    }

    fn candidate(id: &str, creator: &str, busy: bool) -> Candidate {
        Candidate {
            meta: SessionMeta {
                id: id.into(),
                creator: creator.into(),
                ..Default::default()
            },
            busy,
            messages: Vec::new(),
        }
    }

    fn route(candidates: &mut [Candidate]) -> String {
        let choices = candidates
            .iter()
            .map(|c| (c.meta.id.clone(), PathBuf::new()))
            .collect();
        let selected = select_handoff(choices, |id| {
            let c = candidates.iter().find(|c| c.meta.id == id).unwrap();
            (eligible_meta(&c.meta) && !c.busy).then_some(())
        });
        let id = selected
            .map(|(id, _, ())| id)
            .unwrap_or_else(|| "new-own".into());
        if let Some(c) = candidates.iter_mut().find(|c| c.meta.id == id) {
            c.messages.push("handoff".into());
        }
        id
    }

    #[test]
    fn no_app_external_only_creates_own_session() {
        let mut sessions = [candidate("external", "external", false)];
        assert_eq!(route(&mut sessions), "new-own");
        assert!(sessions[0].messages.is_empty());
    }

    #[test]
    fn no_app_own_idle_session_is_chosen() {
        let mut sessions = [candidate("own", "user", false)];
        assert_eq!(route(&mut sessions), "own");
        assert_eq!(sessions[0].messages, ["handoff"]);
    }

    #[test]
    fn app_newest_external_session_is_not_reused() {
        let mut sessions = [
            candidate("newest", "external", false),
            candidate("older", "skill", false),
        ];
        assert_eq!(route(&mut sessions), "older");
        assert!(sessions[0].messages.is_empty());
    }

    #[test]
    fn external_focused_session_is_skipped() {
        let mut sessions = [
            candidate("focused", "external", false),
            candidate("latest", "user", false),
        ];
        assert_eq!(route(&mut sessions), "latest");
        assert!(sessions[0].messages.is_empty());
    }

    #[test]
    fn another_owners_busy_latest_session_is_skipped() {
        let mut sessions = [candidate("latest", "user", true)];
        assert_eq!(route(&mut sessions), "new-own");
        assert!(sessions[0].messages.is_empty());
    }
}
