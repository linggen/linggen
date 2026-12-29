//! A turn's settings: what one turn sets on the engine for itself — the
//! tools it withholds, the language it answers in, whether it may offer a
//! next-prompt hint, a mission's kickoff queue — set by
//! [`AgentEngine::begin_turn`] when the turn starts and put back by
//! [`AgentEngine::end_turn`] when it ends. Beginning a turn puts back
//! whatever an earlier turn left first, so a turn that ended by error, by
//! cancel or not at all leaves nothing to the next one either.
//!
//! Inside a turn, each run of the loop (a reply, a plan, a plan's execution)
//! is set up by [`AgentEngine::begin_run`]: its task, its images, how it
//! streams. The loop puts the run's wiring back when it returns, on every
//! path (`AgentEngine::run_agent_loop`); plan mode stays for the run's
//! caller until the next run is set up or the turn ends.
//!
//! What a turn leaves for its caller to read — its run id, its last words,
//! what it spent — is cleared when the next turn begins, never when this
//! one ends.

use crate::engine::AgentEngine;
use std::collections::{BTreeMap, HashSet};

/// The most of an unheard reply an aloud turn is told (`TurnSettings::unheard`).
pub const UNHEARD_CHARS: usize = 200;

/// `words` trimmed and cut to [`UNHEARD_CHARS`].
fn cut_unheard(words: &str) -> String {
    words.trim().chars().take(UNHEARD_CHARS).collect()
}

/// What a turn is started with. The default is an ordinary turn: nothing
/// withheld, the Linggen language, no hint, no kickoff.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TurnSettings {
    /// This turn answers a person's message in this session, not a relay.
    pub person_spoke: bool,
    /// The words that started this turn came from this Mac itself
    /// (`is_at_this_mac`), not from a phone or a page opened elsewhere: what
    /// starts something in the room, as a press on the page does, asks it.
    pub at_this_mac: bool,
    /// The words the person spoke aloud, as heard, when they started this turn
    /// by voice: the only thing a relayed answer may be weighed against
    /// (`answer_prompt`). `None` on every typed or engine-started turn.
    pub heard: Option<String>,
    /// The person is listening to this turn: they said it aloud while a
    /// cascade talk holds the floor, or it tells them a task's end there
    /// (`server::live_talk::mode::answers_aloud`, the one decider). Its
    /// reply opens and ends with a sentence they can hear: the turn's note
    /// says so (`voice.aloud`), and its run is marked for the page that
    /// reads it aloud.
    pub aloud: bool,
    /// The end of her last reply that their voice cut off before they
    /// heard it (at most `UNHEARD_CHARS`), told in the aloud note; only on
    /// an aloud turn.
    pub unheard: Option<String>,
    /// Tools this turn's caller withholds, on top of the session's own.
    pub withheld: HashSet<String>,
    /// The only tools this turn may use, when its caller restricts it.
    pub allowlist: Option<HashSet<String>>,
    /// The language a turn the person did not type answers in, when its
    /// caller knows it; `None` is the Linggen language.
    pub language: Option<String>,
    /// A note its caller sets beside this turn, for this turn alone: it
    /// rides beside the turn's opening message, as the aloud note does,
    /// never in the system prompt and never a row. A task's end told while
    /// her voice is talking says so here
    /// (`server::live_talk::watch::note_beside_the_talk`).
    pub note: Option<String>,
    /// What the page a live voice is opened at says goes on there (a
    /// lesson's part of the instruction); a typed turn has none.
    pub place_text: Option<String>,
    /// The kickoff hands the agent a mission fault in the engine's words.
    pub fault: bool,
    /// The turn's surface shows the next-prompt hint.
    pub followups: bool,
    /// A mission run's kickoff items after the first.
    pub kickoff: Kickoff,
    /// The turn is a look beside a live talk, and this is its talk
    /// (`engine::look`). Set by the talk's watch alone.
    pub look: Option<crate::engine::look::Look>,
}

/// A mission's kickoff (`Mission.kickoff[1..]` and its rules), drained one
/// item per final reply by the loop.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Kickoff {
    pub queue: Vec<String>,
    pub stop: Vec<String>,
    pub fresh: bool,
    pub then: BTreeMap<String, Vec<String>>,
}

/// What the turn's caller asks once more when it cannot use the run's reply as
/// it stands: the words to ask it with, or `None` when the reply is an answer.
pub type SecondAsk = fn(&str) -> Option<&'static str>;

/// What one run of the loop inside a turn starts with.
#[derive(Debug, Default)]
pub struct RunSetup {
    task: String,
    images: Option<Vec<String>>,
    reply_held: bool,
    /// The task is a note to this run alone: no row records it.
    task_unkept: bool,
    words_over_silence: bool,
    second_ask: Option<SecondAsk>,
    plan_mode: bool,
    streamed: bool,
}

impl RunSetup {
    /// A run that works on `task`.
    pub fn task(task: impl Into<String>) -> Self {
        Self {
            task: task.into(),
            ..Self::default()
        }
    }

    /// The images the run's first message carries (replacing any pending).
    pub fn images(mut self, images: Vec<String>) -> Self {
        self.images = Some(images);
        self
    }

    /// The reply is held: neither streamed, shown nor kept; the caller decides.
    pub fn reply_held(mut self, ok: bool) -> Self {
        self.reply_held = ok;
        self
    }

    /// Whether a row of the session records the task the run starts on: not
    /// for a note no row keeps (a look beside a live talk,
    /// `TurnStart::keeps_its_kickoff`).
    pub fn task_kept(mut self, ok: bool) -> Self {
        self.task_unkept = !ok;
        self
    }

    /// Whether a SILENT after words leaves the words as the run's reply: a
    /// run told more at a next step that has nothing to add to what it said
    /// (a look beside a live talk, `TurnStart::keeps_words_over_a_silence`).
    pub fn keeps_words_over_a_silence(mut self, ok: bool) -> Self {
        self.words_over_silence = ok;
        self
    }

    /// The one question the caller may put after the run's reply
    /// ([`SecondAsk`]). It is asked at most once and answered in words: a tool
    /// the model calls then is not run.
    pub fn second_ask(mut self, ask: Option<SecondAsk>) -> Self {
        self.second_ask = ask;
        self
    }

    /// The run researches and plans, read-only.
    pub fn planning(mut self) -> Self {
        self.plan_mode = true;
        self
    }

    /// Whether the run's reply is shown as it is written.
    pub fn streamed(mut self, ok: bool) -> Self {
        self.streamed = ok;
        self
    }
}

impl AgentEngine {
    /// Start a turn with `turn`. Whatever an earlier turn set is put back
    /// first, and what it left for its caller (its run, its last words, what
    /// it spent) is cleared.
    pub fn begin_turn(&mut self, turn: TurnSettings) {
        self.put_back_turn_settings();
        self.last_run_id = None;
        self.last_assistant_text = None;
        self.near_day = None;
        self.run_usage = Default::default();
        self.run_faults = Default::default();
        self.refills = Default::default();
        self.made_sound = false;
        self.cards_shown.clear();
        let TurnSettings {
            person_spoke,
            at_this_mac,
            heard,
            aloud,
            unheard,
            withheld,
            allowlist,
            language,
            note,
            place_text,
            fault,
            followups,
            kickoff,
            look,
        } = turn;
        self.tools.builtins.person_spoke = person_spoke;
        self.tools.builtins.at_this_mac = at_this_mac;
        self.tools.builtins.heard_aloud = heard;
        self.tools.builtins.look = look;
        self.turn_aloud = aloud;
        self.turn_unheard = unheard
            .filter(|_| aloud)
            .map(|words| cut_unheard(&words))
            .filter(|w| !w.is_empty());
        self.withheld_tools = withheld;
        self.turn_tool_allowlist = allowlist;
        self.turn_language = language;
        self.turn_note = note;
        self.turn_place_text = place_text;
        self.turn_fault = fault;
        self.suggest_followups = followups;
        self.kickoff_queue = kickoff.queue.into();
        self.kickoff_stop = kickoff.stop;
        self.kickoff_fresh = kickoff.fresh;
        self.kickoff_then = kickoff.then;
    }

    pub(crate) fn watch_dream(&mut self, progress: crate::engine::dream_progress::DreamProgress) {
        self.dream_progress = Some(progress);
    }

    /// The turn is over: its settings and its place are put back. What it
    /// left for its caller stays until the next turn begins.
    pub fn end_turn(&mut self) {
        self.put_back_turn_settings();
        self.leave_place();
    }

    /// Whether the person listens to the running turn (`TurnSettings::aloud`,
    /// or a line said aloud taken in since).
    pub fn is_listened_to(&self) -> bool {
        self.turn_aloud
    }

    /// The settings of the running turn, as it was started.
    #[cfg(any(test, feature = "test-support"))]
    pub fn turn_settings(&self) -> TurnSettings {
        TurnSettings {
            person_spoke: self.tools.builtins.person_spoke,
            at_this_mac: self.tools.builtins.at_this_mac,
            heard: self.tools.builtins.heard_aloud.clone(),
            aloud: self.turn_aloud,
            unheard: self.turn_unheard.clone(),
            withheld: self.withheld_tools.clone(),
            allowlist: self.turn_tool_allowlist.clone(),
            language: self.turn_language.clone(),
            note: self.turn_note.clone(),
            place_text: self.turn_place_text.clone(),
            fault: self.turn_fault,
            followups: self.suggest_followups,
            kickoff: Kickoff {
                queue: self.kickoff_queue.iter().cloned().collect(),
                stop: self.kickoff_stop.clone(),
                fresh: self.kickoff_fresh,
                then: self.kickoff_then.clone(),
            },
            look: self.tools.builtins.look.clone(),
        }
    }

    fn put_back_turn_settings(&mut self) {
        self.tools.builtins.person_spoke = false;
        self.tools.builtins.at_this_mac = false;
        self.tools.builtins.heard_aloud = None;
        self.tools.builtins.look = None;
        self.turn_aloud = false;
        self.turn_unheard = None;
        self.withheld_tools.clear();
        self.turn_tool_allowlist = None;
        self.turn_language = None;
        self.turn_note = None;
        self.turn_place_text = None;
        self.turn_fault = false;
        self.suggest_followups = false;
        self.kickoff_queue.clear();
        self.kickoff_stop.clear();
        self.kickoff_fresh = false;
        self.kickoff_then.clear();
        self.dream_progress = None;
        // A planning run's caller still reads it once the loop returns (the
        // next-prompt hint is not offered for a plan); the turn's end ends it.
        self.plan_mode = false;
    }

    /// A line they said aloud was taken in at a step of this run: from now
    /// on the turn is listened to (`TurnSettings::aloud`), with what of her
    /// last reply they did not hear. True when it was not before, so the
    /// caller marks the run and the note is told once.
    pub(crate) fn listened_to_from_here(&mut self, unheard: Option<String>) -> bool {
        let unheard = unheard
            .map(|words| cut_unheard(&words))
            .filter(|w| !w.is_empty());
        let was = std::mem::replace(&mut self.turn_aloud, true);
        let fresh = unheard.is_some();
        if fresh {
            self.turn_unheard = unheard;
        }
        !was || fresh
    }

    /// Set up the next run of the loop inside this turn: its task (what it
    /// observed before is dropped), its images, whether it may answer with
    /// silence, whether it plans, whether it streams.
    pub fn begin_run(&mut self, run: RunSetup) {
        self.task = Some(run.task);
        self.observations.clear();
        if let Some(images) = run.images {
            self.pending_images = images;
        }
        self.reply_held = run.reply_held;
        self.task_unkept = run.task_unkept;
        self.words_over_silence = run.words_over_silence;
        self.second_ask = run.second_ask;
        self.plan_mode = run.plan_mode;
        self.streamed = run.streamed;
    }

    /// The run is over, however it ended: nothing streams any more,
    /// and its offer of silence and its inbox go. Plan mode stays until the
    /// next run is set up or the turn ends.
    pub(crate) fn end_run(&mut self) {
        self.streamed = false;
        self.reply_held = false;
        self.task_unkept = false;
        self.words_over_silence = false;
        self.second_ask = None;
        self.inbox = None;
        self.live_authority = None;
    }

    /// Start the run `run_id` names, kept as the turn's last run after it
    /// ends, so what closes the turn names it.
    pub fn run_as(&mut self, run_id: Option<String>) {
        self.set_run_id(run_id.clone());
        self.last_run_id = run_id;
    }

    /// What this turn spent and what failed in it, taken by its caller.
    pub fn take_spend(
        &mut self,
    ) -> (
        crate::provider::models::RunUsage,
        crate::engine::run_faults::RunFaults,
    ) {
        (
            std::mem::take(&mut self.run_usage),
            std::mem::take(&mut self.run_faults),
        )
    }

    /// What failed since it was last taken: a live voice tells each call's
    /// end apart by it (`live_loop`).
    pub(crate) fn take_faults(&mut self) -> crate::engine::run_faults::RunFaults {
        std::mem::take(&mut self.run_faults)
    }

    /// Whether a call has made this Mac play sound since this was last asked.
    pub(crate) fn take_sound(&mut self) -> bool {
        std::mem::take(&mut self.made_sound)
    }

    /// Where this member sits this turn: at `lead`'s table, with the lead's
    /// declared tools as the session's set — or, with `None`, the lead
    /// itself.
    pub fn seat_at(&mut self, lead: Option<(String, Option<Vec<String>>)>) {
        let (lead, tools) = match lead {
            Some((lead, tools)) => (Some(lead), tools),
            None => (None, None),
        };
        self.session_lead = lead;
        self.session_tools = tools;
    }

    /// The thread was cleared or compacted away: what its runs observed
    /// goes with it.
    pub fn forget_observations(&mut self) {
        self.observations.clear();
    }

    /// Whether images wait for the next run's first message.
    pub fn has_pending_images(&self) -> bool {
        !self.pending_images.is_empty()
    }

    /// Where a person's messages sent during this run wait.
    pub fn take_messages_from(&mut self, inbox: Option<crate::engine::types::Inbox>) {
        self.inbox = inbox;
    }

    /// Re-check callback invoked before each tool dispatch on remote/paired
    /// turns so mid-turn revocations or downgrades fail closed without
    /// introducing any `engine -> server` dependency.
    pub fn set_live_authority(
        &mut self,
        check: Option<crate::engine::session_policy::AuthorityCheck>,
    ) {
        self.live_authority = check;
    }
}

#[cfg(test)]
mod tests;
