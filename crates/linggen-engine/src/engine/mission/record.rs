//! Engine's runtime records for missions.
//!
//! Parsed by `extensions::missions` from `~/.linggen/missions/<id>/
//! mission.md`; consumed by the engine for system-prompt injection
//! (`ActiveMission`), the scheduler's dispatch path, and the run-
//! history widgets.
//!
//! These structs live in `engine/` because every field is something
//! the engine reads or routes against. Disk-level concerns (the
//! `---` frontmatter splitter, legacy-format fallback, JSONL append
//! semantics) stay in `extensions::missions`.

use crate::engine::permission::Grants;
use crate::engine::run_faults::{RunFaults, ToolFailure};
use serde::{Deserialize, Serialize};

/// The agent that always runs missions. Single canonical id so the
/// run-record `agent_id`, the session identity, and the lookup into
/// `agents/` all agree.
pub const MISSION_AGENT_ID: &str = "ling";

/// Permission block carried by a mission. The grammar is shared with
/// skills via `engine::permission::Grants`; this alias exists so
/// readers see "MissionPermission" in field types where the same
/// grammar is rendered with a different name in `mission.md`.
pub type MissionPermission = Grants;

/// A cron-scheduled mission stored as
/// `~/.linggen/missions/<id>/mission.md`.
#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct Mission {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,

    pub schedule: String,
    pub enabled: bool,
    /// Hours since the last run before the scheduler fires a catch-up.
    /// `None` = opt out (only the cron `schedule` triggers it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub catchup_hours: Option<u64>,

    /// Precondition for a scheduled run (frontmatter `run-if`): a shell
    /// command run in `cwd` right before a cron or catch-up dispatch. Exit
    /// 0 runs the mission; anything else records a skip, no session, no
    /// model call. Manual triggers ignore it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_if: Option<String>,

    /// A step the engine runs itself when any run of this mission starts
    /// (frontmatter `prepare`): arguments to the engine's own binary, never
    /// a shell line. `$DAY` is the run's day. A failure ends the run as
    /// failed before any model call. Empty = none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub prepare: Vec<String>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,

    /// User-turn messages persisted into the session before the agent
    /// runs. Item 0 fires immediately; items 1.. drain one-per-assistant-
    /// final-reply via the engine's `kickoff_queue`. Empty list falls
    /// back to a generic "Run the X mission" kickoff.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub kickoff: Vec<String>,

    /// Day-scoped kickoff variant (frontmatter `kickoff-day`), used when
    /// a trigger passes a target day (e.g. the memory app's calendar day
    /// buttons). `$DAY` in each item is replaced with the `YYYY-MM-DD`
    /// date. Empty list falls back to a generic day-scoped line.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub kickoff_day: Vec<String>,

    /// Attended day-scoped kickoff variant (frontmatter
    /// `kickoff-attended`), used when a trigger passes a target day AND
    /// `attended: true` — a user clicked and is watching, so `AskUser`
    /// joins the run's tool scope and the kickoff may include review
    /// steps an unattended run must never take. Same `$DAY`
    /// substitution as `kickoff-day`; empty falls back to `kickoff_day`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub kickoff_attended: Vec<String>,

    /// Completion sentinels (frontmatter `kickoff-stop`). When the
    /// agent's final reply is exactly one of these (trimmed, optionally
    /// trailing `.`/`!`), the engine discards the remaining kickoff
    /// queue instead of feeding the leftover items — an early-finished
    /// run (e.g. the dream mission's `DONE` on an empty worklist) skips
    /// the no-op nudge turns. Empty = never early-drain.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub kickoff_stop: Vec<String>,

    /// Each kickoff turn starts clean (frontmatter `kickoff-fresh`). Once a
    /// turn's final reply lands, its tool calls, tool results and nudges
    /// leave the model's context; the item that opened it and the reply that
    /// closed it stay. For missions whose turns each fetch their own data —
    /// the dream re-read every earlier day's worklist on every later call.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub kickoff_fresh: bool,

    /// Branches (frontmatter `kickoff-then`): a final reply ending on one of
    /// these sentinels replaces the rest of the kickoff queue with that
    /// sentinel's items — once per run. The dream's `CLEAR` (an empty
    /// worklist) swaps the leftover day nudges for its finish-up turns.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub kickoff_then: std::collections::BTreeMap<String, Vec<String>>,

    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allowed_tools: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission: Option<MissionPermission>,

    /// Mission agent prompt — the body of the `.md` file.
    pub prompt: String,

    /// Engine agent that runs this mission. Comes from frontmatter
    /// `agent:`, defaults to "ling" via the parser. Used as session
    /// identity, event `agent_id`, and the lookup key into the
    /// `agents/` registry.
    #[serde(default = "default_mission_agent")]
    pub agent_id: String,

    /// Legacy project scoping. Prefer `cwd` for new missions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,

    /// The skill that ships this mission (`<skill>/missions/<name>/`).
    /// Stamped by the loader, never read from frontmatter. `None` for the
    /// user's own missions and built-ins.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skill: Option<String>,

    pub created_at: u64,
}

fn default_mission_agent() -> String {
    MISSION_AGENT_ID.to_string()
}

/// Why a trigger was skipped.
#[derive(Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum SkipKind {
    /// A run of the mission was already in flight.
    Busy,
    /// The mission's `run-if` check said no (or couldn't answer).
    RunIf,
    /// The mission's `prepare` step found no work (`missions::NOTHING_TO_DO`).
    Prepare,
    /// The account this Mac was signed in to does not reach the mission's
    /// app (`account::data::reach_app`): held for that slot.
    OtherAccount,
    /// No model had a sign-in or a key (a fresh install before its first
    /// sign-in): a scheduled run is held for that slot, not started to fail.
    NoModel,
}

/// A single entry in a mission's run history (`<id>/runs.jsonl`).
#[derive(Debug, Serialize, Deserialize, Clone, Default)]
pub struct MissionRunEntry {
    pub run_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    pub triggered_at: u64,
    pub status: String,
    pub skipped: bool,
    /// The run's model calls and tokens, written when it finishes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<crate::provider::models::RunUsage>,
    /// What skipped it. Rows written before this field have none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skip: Option<SkipKind>,
    /// A skip's reason: a `run-if` check's first stdout line, or what the
    /// `prepare` step found nothing to do about.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The tool calls that ended in failure — the first few by name
    /// (`run_faults::MAX_KEPT`), each with a capped tail of its error output.
    /// Rows written before this field have none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failures: Vec<ToolFailure>,
    /// How many tool calls ended in failure, the unnamed ones included.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub failure_count: u32,
    /// The run stopped at its step limit rather than on a final reply.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hit_limit: bool,
    /// A `failed` run's error, capped (`run_faults::TAIL_MAX_CHARS`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Why a `failed` run could not go on, when that is a reason a caller
    /// acts on (no model, a sign-in, a usage limit and its reset, …).
    /// Rows written before this field have none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cannot_run: Option<crate::cannot_run::CannotRun>,
    /// A person was watching: a manual run started as attended.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub attended: bool,
    /// Started by the catch-up sweep for a missed slot — what its daily
    /// retry cap counts. Rows written before this field have none.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub catchup: bool,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

impl MissionRunEntry {
    /// Something went wrong in a run that ran: it failed, a tool call failed,
    /// or it stopped at its step limit. A cancel is the person's own act and
    /// an interrupted run died with the daemon — neither is this.
    pub fn faulted(&self) -> bool {
        self.status == "failed" || self.failure_count > 0 || self.hit_limit
    }

    /// Keep what the engine saw go wrong in the run.
    pub fn set_faults(&mut self, faults: RunFaults) {
        self.failures = faults.failures;
        self.failure_count = faults.count;
        self.hit_limit = faults.hit_limit;
    }

    /// True when this entry handled its schedule slot, so catch-up leaves
    /// the slot alone: a run that started (and wasn't cut off by a dead
    /// daemon), or a `run-if`, `prepare` or account skip — the check, the
    /// step or the account signed in answered for that slot, so catch-up
    /// does not ask again every minute. A busy skip handled nothing.
    pub fn fills_slot(&self) -> bool {
        if self.status == "interrupted" {
            return false;
        }
        !self.skipped || matches!(self.skip, Some(SkipKind::RunIf | SkipKind::Prepare | SkipKind::OtherAccount | SkipKind::NoModel))
    }
}
