//! The loop of a turn a live voice drives (doc/session.md § Typed or
//! spoken): where the typed loop asks its model for the next step, this one
//! waits for the voice's service to ask for a call. The turn around it is the
//! same one (`turn_place::entrance`), and so is every call: translated as a
//! typed one is, run by `execute_action_loop`, through the same gate, with
//! the same rows, cards and activity. No model call, no compaction, no step
//! limit.

use super::actions::ModelAction;
use super::run_faults::{FailureKind, RunFaults};
use super::session_spec::Driver;
use super::types::{LoopState, ToolUse};
use super::{is_stopped, AgentEngine};
use anyhow::Result;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::future::Future;

/// What a voice is told of a call whose permission question went unanswered.
const NO_ONE_ANSWERED: &str = "It did not run: nobody answered the question on the screen.";

/// What a voice is given when its talk is opened: the whole instruction (a
/// live service takes one text), and its tools as `{name, description,
/// parameters}`, for the page to put in the service's own wrapping.
#[derive(Debug, Clone, PartialEq)]
pub struct LiveOpening {
    pub instruction: String,
    pub tools: Vec<Value>,
    /// What the page asks the voice, silently, after a line of hers that
    /// handed nothing over (doc/session.md: A promise with no call).
    pub promise_check: String,
}

/// One call the voice made.
#[derive(Debug, Clone)]
pub struct LiveCall {
    /// The service's id of the call, which its answer names.
    pub id: String,
    /// The tool by the name the voice was given it under.
    pub tool: String,
    /// Its arguments: an object, or the JSON text of one, as services send it.
    pub args: Value,
    /// The person has spoken since the call before. What they declined then
    /// may be asked again, as a typed turn's next message allows.
    pub asked_anew: bool,
}

/// How a call ended, for the voice to tell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallEnd {
    Done,
    /// The engine or the person did not let it run.
    Refused,
    Failed,
}

/// What a call gave, for the voice and its page.
#[derive(Debug, Clone, PartialEq)]
pub struct LiveAnswer {
    pub end: CallEnd,
    /// What the model of a typed turn would read.
    pub text: String,
    /// It made this Mac play sound: the page stops listening, so that the
    /// voice does not hear it.
    pub sound: bool,
}

impl LiveAnswer {
    fn of(end: CallEnd, text: impl Into<String>) -> Self {
        Self { end, text: text.into(), sound: false }
    }
}

/// The talk this loop serves: where its calls come from, and where what they
/// gave goes.
pub trait LiveTalk: Send {
    /// The voice may begin, with this.
    fn opened(&mut self, opening: LiveOpening);
    /// The next call; `None` once the talk has ended.
    fn next_call(&mut self) -> impl Future<Output = Option<LiveCall>> + Send;
    /// The call `id` is over, and gave this.
    fn answered(&mut self, id: &str, answer: LiveAnswer);
}

impl AgentEngine {
    /// Serve `talk` until it ends, in the turn the entrance opened for it.
    /// Errs with "run cancelled" when a call was stopped in the middle. A
    /// panic comes back as an error, as from the typed loop.
    pub async fn run_live_loop(&mut self, session_id: Option<&str>, talk: &mut impl LiveTalk) -> Result<()> {
        let served = crate::util::panic_as_error(self.serve_talk(session_id, talk)).await;
        self.settle_run().await;
        served
    }

    async fn serve_talk(&mut self, session_id: Option<&str>, talk: &mut impl LiveTalk) -> Result<()> {
        self.begin_suggestion_turn();
        let progress_rx = self.prepare_run(session_id).await?;
        self.kickoff_turn = None;
        self.closing_ask = None;
        self.last_ask_answered = false;
        self.take_no_run_messages();
        let mut state = self.open_loop_state("", true, progress_rx);
        // The instruction alone: a live service keeps the talk itself.
        state.messages.truncate(1);
        talk.opened(LiveOpening {
            instruction: state.messages.first().map(|m| m.content.clone()).unwrap_or_default(),
            tools: self.tools_for_a_voice(state.allowed_tools.as_ref()),
            promise_check: self.promise_check(),
        });
        while let Some(call) = talk.next_call().await {
            let id = call.id.clone();
            let answer = self.run_live_call(call, &mut state, session_id).await?;
            talk.answered(&id, answer);
            self.emit_working().await;
        }
        Ok(())
    }

    /// One call, as a typed turn's first step would run it.
    async fn run_live_call(
        &mut self,
        call: LiveCall,
        state: &mut LoopState,
        session_id: Option<&str>,
    ) -> Result<LiveAnswer> {
        forget_the_call_before(state);
        self.take_faults();
        self.take_sound();
        if call.asked_anew {
            self.declined_scopes.clear();
        }
        let action = ModelAction { tool: call.tool, args: as_object(call.args) };
        let actions = self.translate_listed_calls(vec![ToolUse { action, id: Some(call.id) }]);
        let stopped_short = self.execute_action_loop(actions, state, session_id).await?.is_some();
        if self.is_cancelled().await {
            anyhow::bail!("run cancelled");
        }
        let text: Vec<String> = state.messages.drain(1..).map(|m| m.content).collect();
        // A question nobody answered ends a typed turn; here it ends the call.
        if stopped_short && text.is_empty() {
            return Ok(LiveAnswer::of(CallEnd::Refused, NO_ONE_ANSWERED));
        }
        let sound = self.take_sound();
        Ok(LiveAnswer { sound, ..LiveAnswer::of(end_of(&self.take_faults()), text.join("\n\n")) })
    }

    /// The tools in hand, in the plain form a page hands to a live service.
    pub fn tools_for_a_voice(&self, allowed: Option<&HashSet<String>>) -> Vec<Value> {
        self.offered_tool_definitions(allowed).iter().map(|t| t["function"].clone()).collect()
    }

    /// Whether a live voice drives this turn and is not given `tool` in it.
    pub(crate) fn refused_to_the_voice(&self, tool: &str, allowed: Option<&HashSet<String>>) -> bool {
        self.session_spec.driver == Driver::LiveVoice
            && (self.is_withheld(tool) || allowed.is_some_and(|set| !self.is_tool_allowed(set, tool)))
    }

    /// No step of this loop reads a helper's messages: a sender is told at
    /// once that no one takes them, instead of being kept unread.
    fn take_no_run_messages(&self) {
        if let (Some(manager), Some(run)) = (self.tools.get_manager(), self.run_id.as_deref()) {
            manager.close_drain_or_wait(run);
        }
    }
}

/// Each call of a talk stands alone: what the one before it found is no
/// repeat of this one, and nothing is kept for a model that is not asked.
/// The files read so far stay read (`read_paths`).
fn forget_the_call_before(state: &mut LoopState) {
    state.messages.truncate(1);
    state.tool_cache.clear();
    state.last_tool_sig.clear();
    state.redundant_tool_streak = 0;
    state.empty_search_streak = 0;
}

fn as_object(args: Value) -> Value {
    let read = match &args {
        Value::String(text) => serde_json::from_str(text).unwrap_or_else(|_| json!({})),
        _ => args,
    };
    match read.is_object() {
        true => read,
        false => json!({}),
    }
}

/// The call's end by what the engine kept of it: a refusal, a failure, or
/// nothing wrong.
fn end_of(faults: &RunFaults) -> CallEnd {
    match faults.failures.last().map(|f| f.kind) {
        None => CallEnd::Done,
        Some(FailureKind::Refused) => CallEnd::Refused,
        Some(FailureKind::Error | FailureKind::Exit) => CallEnd::Failed,
    }
}

/// Whether the loop ended because a call was stopped, not because it broke.
pub fn talk_was_stopped(served: &Result<()>) -> bool {
    served.as_ref().err().is_some_and(is_stopped)
}

#[cfg(test)]
mod tests;
