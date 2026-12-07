//! The voice's one tool, `text_side`: answered at the talk's `call` door,
//! with no model and no network, and kept as her rows (`side: voice`), which
//! the view reads (design-one-agent-many-models § 5.1).
//!
//! - `read`: the view, rendered (`talk_view`).
//! - `ask {what}` / `remember {what}`: an open Asked, under an id the voice is
//!   told (`a57`: the call row's place in the session file), which a
//!   `tell_voice{for}` answers and a `drop` closes.
//! - `drop {id}`: the Asked is closed.
//!
//! Starting a text run for an ask is the watch's (`watch.rs`, not built yet);
//! a spoken answer to a card (`answer`) is not built yet either: refused.

use super::{told_of, CallState, Refusal, Talk};
use crate::engine::live_loop::{CallEnd, LiveAnswer};
use crate::server::chat::helpers::persist_voice_call;
use crate::server::talk_view::{talk_view, TEXT_SIDE};
use crate::server::ServerState;
use serde::Deserialize;
use serde_json::{json, Value};

/// What the voice asks of her text side: a closed set.
#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "lowercase")]
enum Op {
    Read,
    Ask { what: String },
    Remember { what: String },
    Drop { id: String },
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
        &self,
        state: &ServerState,
        id: &str,
        args: &Value,
    ) -> Result<Value, Refusal> {
        let said = self.said.lock().await;
        if let Some(over) = self.look(|t| over(t, id)) {
            return Ok(over);
        }
        if said.is_closed() {
            return Err(Refusal::Ended(self.ended()));
        }
        let mut kept = args.clone();
        let answer = match serde_json::from_value::<Op>(args.clone()) {
            Err(_) => answered(
                CallEnd::Refused,
                "op must be read, ask, remember or drop, with what or id",
            ),
            Ok(Op::Read) => answered(
                CallEnd::Done,
                talk_view(state, &self.session, self.from_row)
                    .await
                    .render(),
            ),
            Ok(Op::Ask { what } | Op::Remember { what }) if what.trim().is_empty() => {
                answered(CallEnd::Refused, "say what")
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
                // The watch (`watch.rs`, step 3) starts the text side's run for it here.
                answered(CallEnd::Done, format!("taken {asked}"))
            }
            Ok(Op::Drop { id: asked }) => match talk_view(state, &self.session, self.from_row)
                .await
                .asked_is_open(&asked)
            {
                true => answered(CallEnd::Done, "dropped"),
                false => answered(CallEnd::Refused, format!("no open ask {asked}")),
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
        self.change(|t| t.answered_at_the_door(id, answer));
        drop(said);
        Ok(told)
    }
}

/// What a call already over is answered with.
fn over(t: &super::Inner, id: &str) -> Option<Value> {
    match &t.calls.get(id)?.state {
        CallState::Over(answer) => Some(told_of(answer)),
        CallState::Waiting => None,
    }
}
