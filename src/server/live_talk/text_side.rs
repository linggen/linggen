//! The voice's one tool, `text_side`: answered at the talk's `call` door,
//! with no model and no network, and kept as her rows (`side: voice`), which
//! the view reads (design-one-agent-many-models § 5.1).
//!
//! - `read`: the view, rendered (`talk_view`).
//! - `ask {what}` / `remember {what}`: an open Asked, under an id the voice is
//!   told (`a57`: the call row's place in the session file), which a
//!   `tell_voice{for}` answers and a `drop` closes.
//! - `drop {id}`: the Asked is closed.
//! - `posted {on}`: "keep me posted" on or off: while on, progress on her
//!   open asks is told every 30 s (`talk_view::progress_due`).
//!
//! - `answer {card, choice}`: a card the voice was shown answered with what
//!   the person said aloud (design § 11.1), through the one place a card is
//!   answered (`tool_exec::answer_card`), as a tap is: the first answer wins.
//!   Her call comes inside her reply, before the page keeps the person's
//!   line: it waits a moment for it (`ANSWER_WAIT`). Refused, with why,
//!   when she never asked it aloud (her line asking it, heard, is marked by
//!   the page: `rows::Line::asks`), when nobody spoke since she did, when the
//!   choice is not one it offers, or when it is a tap only
//!   (`permission::answer_is_a_tap`). The choice `yes` is a plain yes: the
//!   narrowest one it offers (`permission::plain_yes`).
//!
//! Once its row is kept, an ask, a remember or a drop is the watch's
//! (`watch.rs`): it joins the text run in flight or starts a look.

use super::{told_of, CallState, Refusal, Talk};
use crate::engine::live_loop::{CallEnd, LiveAnswer};
use crate::engine::permission::{answer_is_a_tap, plain_yes};
use crate::engine::tool_exec::{answer_card, NotAnswered};
use crate::engine::tools::{AskUserAnswer, AskUserOption, PendingAskUser};
use crate::server::chat::helpers::persist_voice_call;
use crate::server::talk_view::{talk_view, TEXT_SIDE};
use crate::server::ServerState;
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::Arc;

/// What the voice asks of her text side: a closed set.
#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "lowercase")]
enum Op {
    Read,
    Ask { what: String },
    Remember { what: String },
    Drop { id: String },
    Answer { card: String, choice: String },
    Posted { on: bool },
}

/// Every op, with the fields it takes: what a page's (and the phone's) text
/// side offers the voice. Held to [`Op`] by a test, and exported to the
/// phone (`talk_view_cases.json`).
#[cfg(test)]
pub(crate) const OPS: [(&str, &[&str]); 6] = [
    ("read", &[]),
    ("ask", &["what"]),
    ("remember", &["what"]),
    ("drop", &["id"]),
    ("answer", &["card", "choice"]),
    ("posted", &["on"]),
];

/// Why a call of the voice's is refused: a closed set, its words here alone
/// (the phone's text side says the same: `talk_view_cases.json`).
pub(crate) enum Refused {
    BadOp,
    SayWhat,
    NoOpenAsk(String),
    CardNotShown(String),
    CardAnswered(String),
    NotAskedAloud,
    NotAnsweredAloud,
    OnTheScreen,
    NoSuchChoice(Vec<String>),
    ATap,
}

impl Refused {
    /// The name a case file gives it.
    #[cfg(test)]
    pub(crate) fn word(&self) -> &'static str {
        match self {
            Refused::BadOp => "bad_op",
            Refused::SayWhat => "say_what",
            Refused::NoOpenAsk(_) => "no_open_ask",
            Refused::CardNotShown(_) => "card_not_shown",
            Refused::CardAnswered(_) => "card_answered",
            Refused::NotAskedAloud => "not_asked_aloud",
            Refused::NotAnsweredAloud => "not_answered_aloud",
            Refused::OnTheScreen => "on_the_screen",
            Refused::NoSuchChoice(_) => "no_such_choice",
            Refused::ATap => "a_tap",
        }
    }

    /// What the voice is told.
    pub(crate) fn text(&self) -> String {
        match self {
            Refused::BadOp => {
                "op must be read, ask, remember, drop, answer or posted, with what, id, card and choice, or on"
                    .into()
            }
            Refused::SayWhat => "say what".into(),
            Refused::NoOpenAsk(id) => format!("no open ask {id}"),
            Refused::CardNotShown(card) => format!("no open card {card} was shown to you"),
            Refused::CardAnswered(card) => format!("{card} is already answered"),
            Refused::NotAskedAloud => {
                "you have not asked them aloud yet: ask them, and wait for their words".into()
            }
            Refused::NotAnsweredAloud => {
                "they have not answered it aloud since you asked: wait for their words".into()
            }
            Refused::OnTheScreen => "that one is answered on the screen".into(),
            Refused::NoSuchChoice(offered) => {
                format!("no such choice; it offers: {}", offered.join(", "))
            }
            Refused::ATap => "that one is a tap on the screen: they tap it there".into(),
        }
    }
}

/// Whether `args` are an op the voice's tool takes ([`OPS`]).
#[cfg(test)]
pub(crate) fn takes(args: &Value) -> bool {
    serde_json::from_value::<Op>(args.clone()).is_ok()
}

fn refused(why: Refused) -> LiveAnswer {
    answered(CallEnd::Refused, why.text())
}

fn answered(end: CallEnd, text: impl Into<String>) -> LiveAnswer {
    LiveAnswer {
        end,
        text: text.into(),
        sound: false,
    }
}

impl Talk {
    /// The voice called `text_side` under the service's call id `id`. A call
    /// sent again is the same call, answered as it was; one at a time, and
    /// none once the talk's lines are closed.
    pub(super) async fn text_side(
        self: &Arc<Self>,
        state: &Arc<ServerState>,
        id: &str,
        args: &Value,
    ) -> Result<Value, Refusal> {
        if let Ok(Op::Answer { card, .. }) = serde_json::from_value::<Op>(args.clone()) {
            if self.look(|t| over(t, id)).is_none() {
                self.until_they_answered(state, &card).await;
            }
        }
        let said = self.said.lock().await;
        if let Some(over) = self.look(|t| over(t, id)) {
            return Ok(over);
        }
        if said.is_closed() {
            return Err(Refusal::Ended(self.ended()));
        }
        let mut kept = args.clone();
        let op = serde_json::from_value::<Op>(args.clone()).ok();
        let answer = match op.as_ref().ok_or(()) {
            Err(_) => refused(Refused::BadOp),
            Ok(Op::Read) => {
                let view = talk_view(state, &self.session, self.from_row).await;
                self.read(&view);
                answered(CallEnd::Done, view.render())
            }
            Ok(Op::Answer { card, choice }) => self.answer_card(state, card, choice).await,
            Ok(Op::Ask { what } | Op::Remember { what }) if what.trim().is_empty() => {
                refused(Refused::SayWhat)
            }
            Ok(Op::Ask { .. } | Op::Remember { .. }) => {
                // The call row's place in the file: written next, one call at a time.
                let (rows, _) = state
                    .manager
                    .global_sessions
                    .rows_since(&self.session, usize::MAX)
                    .unwrap_or_default();
                let asked = format!("a{rows}");
                kept["asked"] = json!(asked);
                answered(CallEnd::Done, format!("taken {asked}"))
            }
            Ok(Op::Posted { on }) => {
                self.keep_posted(*on);
                let said = match on {
                    true => {
                        "posted: on. Progress on your asks comes every 30 seconds while they run"
                    }
                    false => "posted: off",
                };
                answered(CallEnd::Done, said)
            }
            Ok(Op::Drop { id: asked }) => match talk_view(state, &self.session, self.from_row)
                .await
                .asked_is_open(asked)
            {
                true => answered(CallEnd::Done, "dropped"),
                false => refused(Refused::NoOpenAsk(asked.clone())),
            },
        };
        let run = self.run();
        let failed = answer.end != CallEnd::Done;
        let ids = (self.agent.as_str(), self.session.as_str(), run.as_deref());
        if !persist_voice_call(
            &state.manager.global_sessions,
            ids,
            (TEXT_SIDE, &kept),
            (&answer.text, failed),
        ) {
            return Err(Refusal::NotSaved);
        }
        let told = told_of(&answer);
        let taken = answer.end == CallEnd::Done;
        self.change(|t| t.answered_at_the_door(id, answer));
        drop(said);
        // Kept first, then the text side told: a look reads the row.
        match op.filter(|_| taken) {
            Some(Op::Ask { what }) => self.asked(
                state,
                (kept["asked"].as_str().unwrap_or_default(), &what, false),
            ),
            Some(Op::Remember { what }) => self.asked(
                state,
                (kept["asked"].as_str().unwrap_or_default(), &what, true),
            ),
            Some(Op::Drop { id: asked }) => self.dropped(state, &asked),
            Some(Op::Read | Op::Answer { .. } | Op::Posted { .. }) | None => {}
        }
        Ok(told)
    }
}

/// How long a spoken answer waits for the person's words to be kept: a page
/// keeps their line when her reply to it is over, and her call that answers
/// the card is made inside that reply.
const ANSWER_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

impl Talk {
    /// Until her line asking `card` and a person's line after it are kept,
    /// or [`ANSWER_WAIT`] is over: both come on the page's one queue of
    /// lines. Holds no lock: the lines are kept meanwhile.
    async fn until_they_answered(&self, state: &ServerState, card: &str) {
        let card = format!("card-{}", card.trim().trim_start_matches("card-"));
        let deadline = std::time::Instant::now() + ANSWER_WAIT;
        while std::time::Instant::now() < deadline {
            // Never shown, or closed since: nothing to wait for.
            let Some(shown) = self.shown_card(&card).filter(|shown| !shown.closed) else {
                return;
            };
            if shown
                .asked_at
                .is_some_and(|at| they_spoke_since(state, &self.session, at))
            {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
    }

    /// Answer the card `card` with `choice`, said aloud by the person: see
    /// the module's `answer`. Called under the talk's `said` lock, so no
    /// line is kept meanwhile.
    async fn answer_card(&self, state: &ServerState, card: &str, choice: &str) -> LiveAnswer {
        let card = format!("card-{}", card.trim().trim_start_matches("card-"));
        let Some(shown) = self.shown_card(&card) else {
            return refused(Refused::CardNotShown(card));
        };
        if shown.closed {
            return refused(Refused::CardAnswered(card));
        }
        let Some(asked_at) = shown.asked_at else {
            // Her own words never marked it: the page asks it once more, as
            // the card's question, so her next spoken line is the marked ask.
            self.card_unasked(&card);
            return refused(Refused::NotAskedAloud);
        };
        if !they_spoke_since(state, &self.session, asked_at) {
            return refused(Refused::NotAnsweredAloud);
        }
        let choose = |entry: &PendingAskUser| -> Result<Vec<AskUserAnswer>, String> {
            let question = match entry.questions.as_slice() {
                [question]
                    if entry.session_id.as_deref() == Some(self.session.as_str())
                        && entry.caller_request.is_none() =>
                {
                    question
                }
                _ => return Err(Refused::OnTheScreen.text()),
            };
            let said = |o: &&AskUserOption| o.label.eq_ignore_ascii_case(choice.trim());
            let plain = choice.trim().eq_ignore_ascii_case(PLAIN_YES) && question.permission.is_some();
            let option = match plain {
                true => Some(plain_yes(question).ok_or_else(|| Refused::ATap.text())?),
                false => question.options.iter().find(said),
            };
            let Some(option) = option else {
                let offered = question.options.iter().map(|o| o.label.clone()).collect();
                return Err(Refused::NoSuchChoice(offered).text());
            };
            if answer_is_a_tap(question, &option.label) {
                return Err(Refused::ATap.text());
            }
            Ok(vec![AskUserAnswer {
                question_index: 0,
                selected: vec![option.label.clone()],
                custom_text: None,
            }])
        };
        let widget = card.trim_start_matches("card-");
        match answer_card((&state.pending_ask_user, &state.events_tx), widget, choose).await {
            Ok(()) => {
                self.change(|t| t.yes_is_spent(&card));
                answered(
                    CallEnd::Done,
                    format!("answered {card}: \"{}\"", choice.trim()),
                )
            }
            Err(NotAnswered::Refused(why)) => answered(CallEnd::Refused, why),
            Err(NotAnswered::Unknown | NotAnswered::Expired) => {
                refused(Refused::CardAnswered(card))
            }
        }
    }
}

/// The choice that is a plain yes, as a permission card tells it to her.
const PLAIN_YES: &str = "yes";

/// Whether a person spoke in `session` from row `at` on.
fn they_spoke_since(state: &ServerState, session: &str, at: usize) -> bool {
    let (_, since) = state
        .manager
        .global_sessions
        .rows_since(session, at)
        .unwrap_or_default();
    super::watch::a_person_spoke(&since)
}

/// What a call already over is answered with.
fn over(t: &super::Inner, id: &str) -> Option<Value> {
    match &t.calls.get(id)?.state {
        CallState::Over(answer) => Some(told_of(answer)),
        CallState::Waiting => None,
    }
}
