use crate::engine::agent::record::AgentSpec;
use crate::engine::agent::AgentManager;
use crate::engine::permission;
use crate::engine::skill::registry::SkillRegistry;
use crate::engine::skill::Skill;
use crate::engine::tool_registry::ToolRegistry;
use crate::engine::tools;
use crate::message::ChatMessage;
use crate::provider::models::ModelManager;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::mpsc;

// ---------------------------------------------------------------------------
// Mission frame — analogous to active_skill, used for system-prompt injection
// ---------------------------------------------------------------------------

/// Mission context injected into the agent's system prompt when the scheduler
/// dispatches a mission. Mirrors the `--- ACTIVE SKILL ---` frame shape so
/// authors can write mission bodies in the same SKILL.md style.
#[derive(Debug, Clone)]
pub struct ActiveMission {
    pub body: String,
    /// Absolute path to the mission directory on disk. Used to replace the
    /// `$MISSION_DIR` literal inside the body, matching `$SKILL_DIR` behavior.
    pub mission_dir: Option<PathBuf>,
}

// ---------------------------------------------------------------------------
// Plan mode data structures
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "test-support"), derive(ts_rs::TS), ts(export))]
pub struct PlanItem {
    pub id: String,
    /// Imperative title: "Run tests".
    pub title: String,
    pub status: String,
    /// Present-progressive phrasing shown while the item is in progress:
    /// "Running tests". Plans saved before it existed load without it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "test-support"), ts(optional))]
    pub active_form: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "test-support"), derive(ts_rs::TS), ts(export))]
pub struct Plan {
    pub summary: String,
    pub status: PlanStatus,
    /// Free-form markdown plan text.
    #[serde(default)]
    pub plan_text: String,
    /// Structured todo items from UpdatePlan.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(
        any(test, feature = "test-support"),
        ts(as = "Option<Vec<PlanItem>>", optional)
    )]
    pub items: Vec<PlanItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(any(test, feature = "test-support"), derive(ts_rs::TS), ts(export))]
pub enum PlanStatus {
    Planned,
    Approved,
    Executing,
    Completed,
    Rejected,
    /// Its run failed: the plan did not complete.
    Failed,
}

#[derive(Debug, Clone)]
pub enum ThinkingEvent {
    /// Internal reasoning token (hidden from user, shows "Thinking..." indicator).
    Token(String),
    /// Visible content token (streamed to user in real-time).
    ContentToken(String),
    /// Thinking stream finished (legacy path — triggers "thinking done" in UI).
    Done,
    /// Content stream finished (native tool calling — does NOT re-enable thinking flag).
    ContentDone,
}

impl ThinkingEvent {
    /// The `Token` event a surface reads.
    pub(crate) fn into_event(self, agent_id: String) -> crate::engine::agent::AgentEvent {
        let (token, done, thinking) = match self {
            Self::Token(t) => (t, false, true),
            Self::ContentToken(t) => (t, false, false),
            Self::Done => (String::new(), true, true),
            Self::ContentDone => (String::new(), true, false),
        };
        crate::engine::agent::AgentEvent::Token {
            agent_id,
            token,
            done,
            thinking,
            run_id: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AgentRole {
    #[serde(rename = "lead")]
    Lead,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InterfaceMode {
    Web,
}

impl std::fmt::Display for InterfaceMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            InterfaceMode::Web => write!(f, "Web UI"),
        }
    }
}

pub struct EngineConfig {
    pub ws_root: PathBuf,
    pub max_iters: usize,
    pub write_safety_mode: crate::config::WriteSafetyMode,
    /// Default permission mode (chat/read/edit/admin). See permission-spec.md.
    pub permission_mode: crate::engine::permission::PermissionMode,
    pub prompt_loop_breaker: Option<String>,
    pub interface_mode: InterfaceMode,
    /// The session's own toolset (`SessionSpec::tools`), written only by
    /// `SessionSpec::apply`. Kept as the declaration, not as its expansion:
    /// `effective_tool_restrictions` reads it each time the turn's tool list
    /// is built, so an MCP server that connects after the engine was born
    /// (a delegate's `mcp__memory`) is seen.
    pub session_toolset: crate::engine::session_spec::Tools,
    /// When set, restricts available tools for proxy room consumers.
    /// Owner configures which tools consumers can use via room_config.toml.
    pub consumer_allowed_tools: Option<std::collections::HashSet<String>>,
    /// When set, restricts available tools to the active skill's declared
    /// `allowed-tools`. ling supplies the personality/soul; the active
    /// skill supplies the tool surface. None = the skill declared no list
    /// (inherit ling's full set). Applied on session-entering skill
    /// activation; see `skill_activation::apply_skill_tool_scope`.
    pub skill_allowed_tools: Option<std::collections::HashSet<String>>,
    /// Immutable tool ceiling captured from the delegating loop.
    pub delegated_allowed_tools: Option<std::collections::HashSet<String>>,
    /// When set, restricts available skills for proxy room consumers.
    pub consumer_allowed_skills: Option<std::collections::HashSet<String>>,
    /// Global default auto-compaction trigger as a fraction of context_window_tokens.
    /// 0.10–0.99. None = the window less a headroom
    /// (`compaction::trigger_tokens`). Per-session `compact_threshold` on the
    /// `AgentEngine` still takes precedence over this.
    pub compact_threshold_default: Option<f32>,
    /// `agent.compact_instructions`, trimmed; `None` when unset or blank.
    /// Added to every summary this engine's runs write
    /// (`compaction::summary_prompt`); the day's compaction reads the same
    /// setting from the config (`chat::compact_rows::compact_session`).
    pub compact_instructions: Option<String>,
    /// Per-row relevance floor for per-turn auto-recall — ling-mem gates
    /// its hybrid score (cosine + keyword boost) against this. Rows
    /// below the floor are dropped by ling-mem before reaching the
    /// engine; nothing weaker is injected or shown. `None` = nobody chose one:
    /// memory's own bars. See `config::AgentConfig::chosen_recall_bar`.
    pub memory_inject_min_score: Option<f32>,
    /// Recalled rows injected per turn — the top-K cap applied after the
    /// project-scope filter. See `config::AgentConfig::memory_recall_count`.
    pub memory_recall_count: usize,
    /// A member tuned its own recall (`AgentEngine::tune_recall`): the
    /// configured recall no longer applies to this engine.
    pub recall_tuned: bool,
    pub(crate) model_effort: std::collections::BTreeMap<String, String>,
}

impl EngineConfig {
    /// Build an `EngineConfig` from the global app `Config` plus the per-engine
    /// workspace root and interface mode. Centralizes the field mapping so the
    /// three engine-construction sites in `engine::agent` stay in sync.
    pub fn from_app_config(
        config: &crate::config::Config,
        ws_root: PathBuf,
        interface_mode: InterfaceMode,
    ) -> Self {
        let mut cfg = Self {
            ws_root,
            max_iters: config.agent.max_iters,
            write_safety_mode: config.agent.write_safety_mode,
            // Taken once, here: a changed default applies to new sessions.
            permission_mode: config.agent.default_permission_mode.unwrap_or_default(),
            prompt_loop_breaker: config.agent.prompt_loop_breaker.clone(),
            interface_mode,
            session_toolset: crate::engine::session_spec::Tools::Lead,
            consumer_allowed_tools: None,
            skill_allowed_tools: None,
            delegated_allowed_tools: None,
            consumer_allowed_skills: None,
            compact_threshold_default: config.agent.compact_threshold,
            compact_instructions: None,
            memory_inject_min_score: config.agent.chosen_recall_bar(),
            memory_recall_count: config.agent.memory_recall_count,
            recall_tuned: false,
            model_effort: Default::default(),
        };
        cfg.apply_settings(config);
        cfg
    }

    /// The limits and safety settings an engine takes from the app config:
    /// the one place that maps them, at build and again when the config
    /// changes (`AgentEngine::read_changes_if_any`). The default permission
    /// mode is not among them — it is a new session's, not a live one's.
    pub fn apply_settings(&mut self, config: &crate::config::Config) {
        self.model_effort.clone_from(&config.uses.model_effort);
        self.max_iters = config.agent.max_iters;
        self.write_safety_mode = config.agent.write_safety_mode;
        self.prompt_loop_breaker = config.agent.prompt_loop_breaker.clone();
        self.compact_threshold_default = config.agent.compact_threshold;
        self.compact_instructions = config.agent.standing_compact_instructions();
        if !self.recall_tuned {
            self.memory_inject_min_score = config.agent.chosen_recall_bar();
            self.memory_recall_count = config.agent.memory_recall_count;
        }
    }

    /// Compute the cascading intersection of mission + consumer + skill
    /// tool restrictions. Each present set narrows the allowed tools;
    /// absent sets impose no constraint. Returns None when none apply.
    pub fn effective_tool_restrictions(&self) -> Option<std::collections::HashSet<String>> {
        let session = self.session_toolset.allowlist();
        let sets = [
            session.as_ref(),
            self.consumer_allowed_tools.as_ref(),
            self.skill_allowed_tools.as_ref(),
            self.delegated_allowed_tools.as_ref(),
        ];
        let mut acc: Option<std::collections::HashSet<String>> = None;
        for set in sets.into_iter().flatten() {
            acc = Some(match acc {
                None => set.clone(),
                Some(prev) => prev.intersection(set).cloned().collect(),
            });
        }
        acc
    }

    /// Check if a specific tool is allowed by config-level restrictions.
    pub fn is_tool_allowed(&self, tool: &str) -> bool {
        match self.effective_tool_restrictions() {
            None => true,
            Some(ref allowed) => allowed.contains(tool),
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ContextType {
    System,
    UserInput,
    AssistantReply,
    ToolCall,
    ToolResult,
    Observation,
    Status,
    Error,
    Summary,
}

/// How far a member's cached thread had read the session's file: its row
/// count and rewrite count then (`SessionStore::rows_since`, `rewrite_count`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThreadMark {
    pub rows: usize,
    pub rewrites: u64,
}

#[derive(Debug, Clone)]
pub struct ObservationRecord {
    pub observation_type: String,
    pub name: String,
    pub content: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContextRecord {
    pub id: u64,
    pub ts: u64,
    pub context_type: ContextType,
    pub name: Option<String>,
    pub from: Option<String>,
    pub to: Option<String>,
    pub content: String,
    pub meta: JsonValue,
}

/// A message a person sent while the turn ran, taken into it at a step.
pub struct InboxMessage {
    pub text: String,
    pub images: Vec<String>,
    /// Said aloud to a listener (`TurnSettings::aloud`): the run is
    /// listened to from the step that takes it in.
    pub aloud: bool,
    /// What of her last reply they did not hear, when said aloud.
    pub unheard: Option<String>,
    /// Told once the turn has it. Dropped untold, the message runs as its
    /// own turn instead.
    pub taken: tokio::sync::oneshot::Sender<()>,
}

/// Hands the turn the messages waiting for it — the ones the person did not
/// remove meanwhile, shown in the chat as they are taken.
pub type Inbox = std::sync::Arc<
    dyn Fn() -> std::pin::Pin<Box<dyn std::future::Future<Output = Vec<InboxMessage>> + Send>>
        + Send
        + Sync,
>;

pub struct AgentEngine {
    pub cfg: EngineConfig,
    pub model_manager: Arc<ModelManager>,
    pub model_id: String,
    /// The originally-configured model ID (before any fallback).
    /// Used to reset model_id at the start of each turn when no session
    /// override is active, so fallback state doesn't persist.
    pub default_model_id: String,
    /// Whether the agent declares a model of its own (its `model:` or the
    /// config's override of it), written only by `read_settings`. A
    /// Task child that declares none runs on its parent's model.
    pub declares_own_model: bool,
    /// Per-agent reasoning-effort override from the agent spec ("low"|"medium"|
    /// "high"). Overrides the model config's effort at call time when set.
    pub reasoning_effort: Option<String>,
    /// An internal turn's own effort (the light turn's "low"): asked of the
    /// resolver ahead of the person's choices (`engine/effort_ask.rs`).
    pub(crate) forced_effort: Option<&'static str>,
    /// The model and value the conversation was last told it does not take
    /// (`engine/effort_ask.rs`).
    pub(crate) told_effort: std::sync::Mutex<Option<(String, String)>>,
    pub tools: ToolRegistry,
    pub role: AgentRole,
    pub(crate) task: Option<String>,
    /// Prompt template store (loaded from ~/.linggen/prompts/ with embedded fallbacks).
    pub prompt_store: std::sync::Arc<crate::prompts::PromptStore>,
    // Agent spec and runtime context
    pub spec: Option<AgentSpec>,
    pub spec_system_prompt: Option<String>,
    pub agent_id: Option<String>,
    /// Where the agent's file was found, so a saved one is read again
    /// (`read_spec`). `None`: the spec was given, not read from a file.
    pub(crate) spec_root: Option<PathBuf>,
    // Rolling observations with metadata that we feed back to the model.
    pub(crate) observations: Vec<ObservationRecord>,
    pub context_records: Vec<ContextRecord>,
    pub next_context_id: u64,
    // Conversational history for chat — a cache of the session's thread
    // (`messages.jsonl` is the truth; `server::chat::thread` builds it).
    pub chat_history: Vec<ChatMessage>,
    /// Where `chat_history` last read the session's file (`thread::sync`):
    /// rows after it of this engine's own side it holds already; the other
    /// side's are appended; another member's row, or a rewrite since, make
    /// the cache stale and the thread is rebuilt from the file.
    pub thread_mark: Option<ThreadMark>,
    /// The in-loop compactor wrote a summary into the session file: the
    /// next sync rebuilds from that summary, whatever the mark says.
    pub reload_thread: bool,
    /// Which side of Ling this engine is (`engine::side`): the text side,
    /// but the voice's own engine (`AgentManager::voice_engine`). Every row
    /// it saves carries it (`save_row`).
    pub(crate) side: crate::engine::side::Side,
    // Active skill if any
    pub active_skill: crate::engine::turn_place::Held<Skill>,
    // Active mission frame, set when the scheduler dispatches a mission.
    // The mission's body is injected into the system prompt like a skill's
    // body, so the agent treats it as instructions rather than a user turn.
    pub(crate) active_mission: Option<ActiveMission>,
    /// Metadata for skills available to the model via the Skill tool: (name, description).
    /// Written only by `read_changes_if_any`.
    pub available_skills_metadata: Vec<(String, String, bool)>,
    /// Installed skills, written only by `read_changes_if_any`.
    pub(crate) installed_skills: Vec<Skill>,
    /// The change of skills or settings this engine's copies reflect
    /// (`AgentManager::changes_generation`).
    read_at: Option<u64>,
    /// Metadata for agents available for delegation via the Task tool: (id, description).
    pub available_agents_metadata: Vec<(String, String)>,
    pub parent_agent_id: Option<String>,
    /// Unique run_id of the parent agent when this is a subagent.
    /// Populated by `run_delegation` so subagents can tag emitted events
    /// with the parent's run_id, letting the UI route their activity to
    /// the correct subagent tree entry even when multiple instances share
    /// the same `agent_id` (e.g. several "ling" subagents in parallel).
    pub parent_run_id: Option<String>,
    pub run_id: Option<String>,
    /// The run this turn ran last (`chat::runtime`): kept after the run
    /// ends, so what closes the turn — its outcome, error line, turn end and
    /// idle — carries it too. Cleared when a turn starts.
    pub last_run_id: Option<String>,
    /// Session this engine is running in — threaded into every emitted event
    /// so the server can route events without a shared mutable map.
    pub session_id: Option<String>,
    /// This run's reply is shown as it is written (`AgentEngine::stream`).
    pub(crate) streamed: bool,
    /// This turn's reply is held: the engine started the turn, so nothing the
    /// agent writes is streamed, shown or kept as a row here — the caller
    /// reads it (`last_assistant_text`) and publishes what the agent chose
    /// to say. Set per run by whoever woke the agent.
    pub(crate) reply_held: bool,
    /// This run's task is a note to it alone: no row records its start
    /// (`RunSetup::task_kept`).
    pub(crate) task_unkept: bool,
    /// A SILENT after words leaves the words as this run's reply
    /// (`RunSetup::keeps_words_over_a_silence`; `keep_last_reply`).
    pub(crate) words_over_silence: bool,
    /// What this run's caller may ask once more after its reply
    /// (`RunSetup::second_ask`).
    pub(crate) second_ask: Option<crate::engine::turn_place::SecondAsk>,
    /// Where a person's messages sent during this turn wait: each step takes
    /// them in, so they join the running turn instead of ending it.
    pub(crate) inbox: Option<Inbox>,
    /// Live authority callback re-checked before each tool dispatch (and after
    /// async prompts/reviews) so mid-turn revocations or downgrades take effect
    /// immediately without elevating. `None` for local turns.
    pub(crate) live_authority: Option<super::session_policy::AuthorityCheck>,
    // Plan mode
    pub(crate) plan_mode: bool,
    pub(crate) plan: Option<Plan>,
    /// Base64-encoded images to attach to the next user message.
    pub(crate) pending_images: Vec<String>,
    /// Mission kickoff items still waiting to fire as user turns. Drained
    /// one-per-assistant-final-reply by the agent loop. Empty for normal
    /// sessions; populated by the mission scheduler with `Mission.kickoff[1..]`
    /// after item 0 has been used as the initial task.
    pub(crate) kickoff_queue: VecDeque<String>,
    /// Completion sentinels for the kickoff queue (`Mission.kickoff_stop`).
    /// When the assistant's final reply is exactly one of these, the loop
    /// discards the remaining `kickoff_queue` — an early-finished mission
    /// run skips its leftover nudge turns. Empty = never early-drain.
    pub(crate) kickoff_stop: Vec<String>,
    /// `Mission.kickoff_fresh`: fold each finished kickoff turn down to its
    /// opening item and final reply before the next item goes in.
    pub(crate) kickoff_fresh: bool,
    pub(crate) dream_progress: Option<super::dream_progress::DreamProgress>,
    /// Where the running kickoff turn opened in the loop's messages.
    pub(crate) kickoff_turn: Option<KickoffTurn>,
    /// `Mission.kickoff_then`: sentinel → the items that replace the queue.
    /// A branch is removed when it fires, so it runs once per run.
    pub(crate) kickoff_then: std::collections::BTreeMap<String, Vec<String>>,
    /// The question the active skill's latest tool result handed this turn
    /// (`closing-ask`), as AskUser arguments — asked by the engine if the
    /// model ends the turn without asking. Cleared by any AskUser.
    pub(crate) closing_ask: Option<serde_json::Value>,
    /// Whether this run's latest AskUser came back with an answer.
    pub(crate) last_ask_answered: bool,
    /// The held tasks this engine's session was already reminded of
    /// (`held_tasks`): each id once.
    pub(crate) told_held_tasks: std::collections::HashSet<String>,
    /// The tool blocks this run opened in the chat and has not ended yet;
    /// the run's end settles any left (`run_scope::OpenCalls`).
    pub(crate) open_calls: super::run_scope::OpenCalls,
    /// Session-scoped permissions (path modes, allows, denied sigs). See permission-spec.md.
    pub(crate) session_permissions: permission::SessionPermissions,
    /// Folders the person declined in this run (cleared at its start).
    pub(crate) declined_scopes: permission::DeclinedScopes,
    /// Protected reads the person allowed in this session: not asked again.
    /// Kept apart from the grants — a grant cannot lift a protection, and a
    /// read grant on a folder would lower a wider, stronger one (tool_exec,
    /// the scoped-read answer). Cleared when the engine moves to another session.
    pub(crate) allowed_reads: Vec<std::path::PathBuf>,
    /// Rules for parts of the project this session's file tools have met
    /// (`instruction_files::PlaceRules`).
    pub(super) place_rules: super::instruction_files::PlaceRules,
    /// The deny and ask rules of the person's Claude Code settings, read
    /// at the start of each run (`permission::ClaudeRules`); honoured in a
    /// coding session.
    pub(crate) claude_rules: Arc<permission::ClaudeRules>,
    /// The session's lead member, when it isn't this engine's agent: then
    /// this agent is another member at the lead's table — the session's
    /// tools are the lead's, a bound skill's SKILL.md is the lead's place,
    /// and this agent's place is a member's. Set per turn.
    pub(crate) session_lead: Option<String>,
    /// The lead's declared tool list, used by another member in a session
    /// with no skill (the session's tool set). Set per turn with the lead.
    pub(crate) session_tools: Option<Vec<String>>,
    /// The active skill is the one the session is bound to, not one taken up
    /// mid-chat: like an app's, its SKILL.md is the agent's place.
    pub(crate) skill_bound: bool,
    /// What entering the running turn's place changed, so leaving it puts
    /// that back (`turn_place::bind`). `None` between turns.
    pub(crate) entered_place: Option<super::turn_place::bind::Entered>,
    /// Tools the caller of this turn withholds: never offered to the model,
    /// and refused if called anyway. Set per turn by whoever drives it (a
    /// companion woken by an app moment speaks its own line and reaches no
    /// other agent); empty for an ordinary turn.
    pub(crate) withheld_tools: std::collections::HashSet<String>,
    /// Tools the session withholds from every member and every turn
    /// (`SessionMeta::withheld_tools`), read again when a turn starts
    /// (`withhold_session_tools`). Not a turn's: ending a turn keeps them.
    pub(crate) session_withheld: std::collections::HashSet<String>,
    /// The session takes a live talk (`session_spec::takes_a_live_talk`),
    /// read with `session_withheld`: what `AgentEngine::tells_a_voice` reads.
    pub(crate) session_takes_a_talk: bool,
    /// Exact tools permitted on this turn, if restricted.
    pub(crate) turn_tool_allowlist: Option<std::collections::HashSet<String>>,
    /// The language a turn the person did not type answers in, when its caller
    /// knows it — an app moment that names its own (`/api/yinyue/event` `lang`).
    /// Set per turn by whoever drives it; `None` is the Linggen language.
    pub(crate) turn_language: Option<String>,
    /// What the page a live voice is opened at says goes on there
    /// (`TurnSettings::place_text`); cleared when the turn ends.
    pub(crate) turn_place_text: Option<String>,
    /// This turn's kickoff hands the agent a mission fault in the engine's
    /// own words, so the world block's doorbell does not also say the Mac
    /// recorded it. Set per turn by whoever drives it; false for any other.
    pub(crate) turn_fault: bool,
    /// The person listens to this turn (`TurnSettings::aloud`); set per
    /// turn, and from a step on when a line said aloud joins it.
    pub(crate) turn_aloud: bool,
    /// What of her last reply they did not hear (`TurnSettings::unheard`).
    pub(crate) turn_unheard: Option<String>,
    /// The note the turn's caller sets beside it (`TurnSettings::note`).
    pub(crate) turn_note: Option<String>,
    /// Who made the session this engine serves (`SessionMeta::creator`):
    /// `user`, `skill`, `agent`, `mission`, `external`. `None` for an engine
    /// no stored session owns — a delegated `Task` child, a headless run.
    /// Decides whether its turns carry the world block (`prompt::world`).
    pub session_creator: Option<String>,
    /// The spec this engine runs under; written with the fields it sets by
    /// `SessionSpec::apply` alone.
    pub(crate) session_spec: super::session_spec::SessionSpec,
    /// Prompt profile — which system prompt sections to include (owner vs consumer).
    pub prompt_profile: super::prompt::profile::PromptProfile,
    /// Directory for the current session (for persisting permission.json).
    pub(crate) session_dir: Option<PathBuf>,
    /// Ordered list of default model IDs from routing config (for fallback chain).
    pub default_models: Vec<String>,
    /// Whether to automatically try fallback models on transient errors.
    pub allow_model_fallback: bool,
    /// Cached context window size (in tokens) for the active model.
    /// Queried at loop start and used to adapt compaction thresholds.
    pub context_window_tokens: Option<usize>,
    /// The model `context_window_tokens` was read for: a member whose model
    /// changes between turns reads its window again.
    pub context_window_model: Option<String>,
    /// Per-session override of the auto-compact trigger fraction of
    /// `context_window_tokens`. None = `agent.compact_threshold`, else the
    /// window less a headroom (`compaction::trigger_tokens`). Set runtime-only
    /// via POST /api/chat/compact_config. Skills replay on iframe load.
    pub(crate) compact_threshold: Option<f32>,
    /// Per-session hint passed to the summarization model on every
    /// auto-compact pass. None = no hint (matches default behavior).
    /// Set runtime-only via the same endpoint.
    pub(crate) compact_focus: Option<String>,
    /// Token usage from the most recent API response.
    pub last_token_usage: Option<crate::provider::models::TokenUsage>,
    /// Every model call this engine made since the caller last took it —
    /// a mission run takes it to record what the run spent. A delegated
    /// agent's calls are its own engine's.
    pub(crate) run_usage: crate::provider::models::RunUsage,
    /// The tool calls that ended in failure, and whether the step limit was
    /// reached, since the caller last took it — a mission run takes it to
    /// record what failed (`run_faults`). Like `run_usage`, a delegated
    /// agent's failures are its own engine's.
    pub(crate) run_faults: crate::engine::run_faults::RunFaults,
    /// This turn's compactions and answered model calls, to stop a turn
    /// whose context refills right after each compaction
    /// (`compaction::RefillWatch`). Started again with each turn.
    pub(crate) refills: crate::engine::compaction::RefillWatch,
    /// A call has made this Mac play sound since a live voice last asked
    /// (`live_loop`): it must not hear it.
    pub(crate) made_sound: bool,
    /// The cards this turn has put beside her words (`tool_card`).
    pub(crate) cards_shown: Vec<super::tool_card::ToolCard>,
    /// This turn's surface shows the next-prompt hint: once the turn ends, its
    /// last call is forked to predict what the person types next
    /// (`suggestion.rs`). Set for one turn by the web chat handler, which
    /// resets it after — any other turn on this engine (an event turn, an
    /// `agent_chat` delivery, a mission) never asks.
    pub(crate) suggest_followups: bool,
    /// The turn's last model call that ended in words — the prefix the
    /// next-prompt suggestion forks from. Kept only when `suggest_followups`;
    /// cleared when a turn begins and taken when one ends, on every path.
    pub(crate) last_call: Option<crate::engine::suggestion::LastCall>,
    /// The running next-prompt fork, aborted when the next turn begins.
    pub(crate) suggestion_fork: Option<tokio::task::AbortHandle>,
    /// Cached stable portion of the system prompt.
    pub(crate) cached_system_prompt: Option<CachedSystemPrompt>,
    /// Session-fixed owner memory block + chip note, keyed on the standing
    /// folder (`stands`). Populated once per standing folder by
    /// `AgentEngine::owner_memory` when the store answers; timeouts and
    /// unreachable stores are not memoized so the next turn retries.
    pub(crate) owner_memory: Option<(std::path::PathBuf, super::prompt::core_block::OwnerMemory)>,
    /// The cwd the memory index was last loaded for; a change rebuilds the
    /// prompt (see `check_working_folder_change`).
    pub(crate) memory_cwd: Option<std::path::PathBuf>,
    /// Running token estimate accumulated incrementally during the loop.
    /// Reset after compaction. Avoids re-scanning all messages each iteration.
    pub(crate) accumulated_token_estimate: usize,
    /// Last assistant message text emitted during the agent loop.
    /// Set when the loop ends with a text-only response or ExitPlanMode;
    /// used by delegation callers to surface the sub-agent's response.
    pub last_assistant_text: Option<String>,
    /// The day whose near tasks this turn was told (`own_talk`).
    pub(crate) near_day: Option<chrono::NaiveDate>,
    /// When true, tool result messages use `role: "tool"` instead of `role: "user"`.
    /// Required by Ollama native tool calling — Ollama expects tool results
    /// after an assistant message with tool_calls.
    pub(crate) native_tool_mode: bool,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(tag = "type")]
#[cfg_attr(any(test, feature = "test-support"), derive(ts_rs::TS), ts(export))]
pub enum AgentOutcome {
    #[serde(rename = "plan")]
    Plan(Plan),
    /// User approved the plan inline via AskUser — ready for immediate execution.
    #[serde(rename = "plan_approved")]
    PlanApproved(Plan),
    #[serde(rename = "plan_mode_requested")]
    PlanModeRequested {
        #[serde(default)]
        reason: Option<String>,
    },
    #[serde(rename = "none")]
    None,
}

// ---------------------------------------------------------------------------
// Internal types shared across engine submodules
// ---------------------------------------------------------------------------

/// Control flow returned by extracted loop helpers.
pub(crate) enum LoopControl {
    /// Continue to the next iteration of the agent loop.
    Continue,
    /// Exit the loop and return this outcome.
    Return(AgentOutcome),
}

/// Result of pre-execution validation for a tool call.
pub(crate) enum PreExecOutcome {
    /// The tool call was blocked (permission denied, cached, redundant, etc.)
    Blocked(LoopControl),
    /// Ready to execute: returns the ToolCall and metadata for post-processing.
    Ready(tools::ToolCall, ReadyExec),
}

/// Metadata captured during pre-execution, needed for post-processing.
pub(crate) struct ReadyExec {
    pub canonical_tool: String,
    pub sig: String,
    pub original_args: JsonValue,
    pub approved_reads: Vec<std::path::PathBuf>,
    pub tool_done_status: String,
    pub tool_failed_status: String,
    /// Unique ID for the content block (used by Web UI content-block events).
    pub block_id: String,
    /// The tool_call_id from native function calling (for threading results back).
    pub tool_call_id: Option<String>,
}

/// A call the model made and the id its result answers (`None` for a call
/// written as JSON text): one value from the model's reply to the result.
#[derive(Debug)]
pub(crate) struct ToolUse {
    pub action: crate::engine::actions::ModelAction,
    pub id: Option<String>,
}

/// A fully parsed tool call from native function calling.
#[derive(Debug, Clone)]
pub(crate) struct ParsedToolCall {
    pub id: String,
    pub name: String,
    pub arguments: serde_json::Value,
    /// Gemini thought signature (must be echoed back in conversation history).
    pub thought_signature: Option<String>,
}

/// Result of streaming model output, including early-detected first action.
pub(crate) struct StreamResult {
    pub full_text: String,
    pub token_usage: Option<crate::provider::models::TokenUsage>,
    /// First action detected mid-stream (avoids re-parsing it later).
    pub first_action: Option<(super::actions::ModelAction, usize)>,
    /// Tool calls from native function calling (empty in legacy mode).
    pub tool_calls: Vec<ParsedToolCall>,
    /// Steer stopped the stream: `full_text` is what came so far, and no
    /// tool call it began is kept.
    pub steered: bool,
    /// The provider cut the reply at its output limit: `full_text` is what
    /// came, and no tool call it began is kept. Says what was being written.
    pub cut: Option<CutAt>,
}

/// What a reply cut at the model's output limit was still writing. A cut
/// text can go on; a cut tool call cannot (its arguments are incomplete and
/// it never ran), so the model must make a smaller one instead.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CutAt {
    Text,
    /// A tool call, by name when the stream had named it.
    ToolCall(Option<String>),
}

impl CutAt {
    /// What was cut, for the words of a turn that ends on it.
    pub(crate) fn words(&self) -> String {
        match self {
            Self::Text => "in the middle of text".to_string(),
            Self::ToolCall(Some(name)) => format!("in the middle of a call to {name}"),
            Self::ToolCall(None) => "in the middle of a tool call".to_string(),
        }
    }
}

/// Cached system prompt with hash for quick staleness checks.
pub struct CachedSystemPrompt {
    pub input_hash: u64,
    /// Metadata for the instruction snapshot rendered into this prompt.
    pub(crate) instruction_watch: std::sync::Arc<super::instruction_files::InstructionWatch>,
    pub content: String,
}

#[derive(Clone)]
pub(crate) struct CachedToolObs {
    pub model: String,
}

/// The user message that opened the running kickoff turn: its index in the
/// loop's messages and its text, so a fold can check it is still there — a
/// compaction summary may have replaced it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct KickoffTurn {
    pub index: usize,
    pub opening: String,
}

impl KickoffTurn {
    /// The turn opened by the last message, when it is the user's.
    pub(crate) fn opened_by_last(messages: &[ChatMessage]) -> Option<Self> {
        let index = messages.len().checked_sub(1)?;
        let last = &messages[index];
        (last.role == "user").then(|| Self {
            index,
            opening: last.content.clone(),
        })
    }
}

/// Mutable state carried through the agent loop iterations.
/// Extracted to allow helper methods to accept it as a single `&mut LoopState`.
pub(crate) struct LoopState {
    pub messages: Vec<ChatMessage>,
    pub allowed_tools: Option<HashSet<String>>,
    pub read_paths: HashSet<String>,
    pub tool_cache: HashMap<String, CachedToolObs>,
    pub empty_search_streak: usize,
    pub redundant_tool_streak: usize,
    pub last_tool_sig: String,
    pub invalid_json_streak: usize,
    pub last_assistant_response: String,
    pub identical_response_streak: usize,
    pub loop_nudge_count: usize,
    pub empty_response_streak: usize,
    pub progress_rx: mpsc::UnboundedReceiver<(String, String, String)>,
}

// ---------------------------------------------------------------------------
// AgentEngine constructor + simple setters/getters
// ---------------------------------------------------------------------------

impl AgentEngine {
    pub fn new(
        cfg: EngineConfig,
        model_manager: Arc<ModelManager>,
        model_id: String,
        role: AgentRole,
    ) -> Result<Self> {
        let mut builtins = tools::Tools::new(cfg.ws_root.clone())?;
        let prompt_store = {
            let override_dir = crate::prompts::PromptStore::default_override_dir();
            std::sync::Arc::new(crate::prompts::PromptStore::load(Some(
                override_dir.as_path(),
            )))
        };
        builtins.set_prompt_store(std::sync::Arc::clone(&prompt_store));
        let tools = ToolRegistry::new(builtins);
        Ok(Self {
            cfg,
            model_manager,
            default_model_id: model_id.clone(),
            declares_own_model: false,
            spec_root: None,
            model_id,
            reasoning_effort: None,
            forced_effort: None,
            told_effort: std::sync::Mutex::new(None),
            tools,
            role,
            task: None,
            prompt_store,
            spec: None,
            spec_system_prompt: None,
            agent_id: None,
            observations: Vec::new(),
            context_records: Vec::new(),
            next_context_id: 1,
            chat_history: Vec::new(),
            thread_mark: None,
            reload_thread: false,
            side: Default::default(),
            active_skill: Default::default(),
            active_mission: None,
            available_skills_metadata: Vec::new(),
            installed_skills: Vec::new(),
            read_at: None,
            available_agents_metadata: Vec::new(),
            parent_agent_id: None,
            parent_run_id: None,
            run_id: None,
            last_run_id: None,
            session_id: None,
            streamed: false,
            reply_held: false,
            task_unkept: false,
            words_over_silence: false,
            second_ask: None,
            inbox: None,
            live_authority: None,
            plan_mode: false,
            plan: None,
            pending_images: Vec::new(),
            kickoff_queue: VecDeque::new(),
            kickoff_stop: Vec::new(),
            kickoff_fresh: false,
            dream_progress: None,
            kickoff_turn: None,
            kickoff_then: Default::default(),
            closing_ask: None,
            last_ask_answered: false,
            told_held_tasks: Default::default(),
            open_calls: Default::default(),
            session_permissions: permission::SessionPermissions::default(),
            declined_scopes: permission::DeclinedScopes::default(),
            allowed_reads: Vec::new(),
            place_rules: Default::default(),
            claude_rules: Arc::default(),
            session_lead: None,
            session_tools: None,
            skill_bound: false,
            entered_place: None,
            withheld_tools: Default::default(),
            session_withheld: Default::default(),
            session_takes_a_talk: false,
            turn_tool_allowlist: None,
            turn_language: None,
            turn_place_text: None,
            turn_fault: false,
            turn_aloud: false,
            turn_unheard: None,
            turn_note: None,
            session_creator: None,
            session_spec: super::session_spec::SessionSpec::unclaimed(None),
            prompt_profile: super::prompt::profile::PromptProfile::default(),
            session_dir: None,
            default_models: Vec::new(),
            // Decided once, by the routing default (config.rs).
            allow_model_fallback: crate::config::RoutingConfig::default().model_fallback,
            context_window_tokens: None,
            context_window_model: None,
            compact_threshold: None,
            compact_focus: None,
            last_token_usage: None,
            run_usage: Default::default(),
            run_faults: Default::default(),
            refills: Default::default(),
            made_sound: false,
            cards_shown: Vec::new(),
            suggest_followups: false,
            last_call: None,
            suggestion_fork: None,
            cached_system_prompt: None,
            owner_memory: None,
            memory_cwd: None,
            accumulated_token_estimate: 0,
            last_assistant_text: None,
            near_day: None,
            native_tool_mode: false,
        })
    }

    /// Check if the agent's cwd has entered/left a git project and update
    /// ws_root + invalidate the cached system prompt accordingly. Any cd —
    /// even inside one repo — also reloads the memory index, which is keyed
    /// on the directory the session stands in.
    pub fn check_working_folder_change(&mut self) {
        use crate::engine::tools::search_exec_find_git_root;
        let cwd = self.tools.builtins.cwd();
        // Canonicalize to resolve symlinks (e.g. /tmp → /private/tmp on macOS)
        let cwd = cwd.canonicalize().unwrap_or(cwd);
        if self.memory_cwd.as_ref() != Some(&cwd) {
            if self.memory_cwd.is_some() {
                tracing::info!("Memory index: cwd now {}", cwd.display());
                self.cached_system_prompt = None;
            }
            self.memory_cwd = Some(cwd.clone());
        }
        let git_root = search_exec_find_git_root(&cwd);
        // If inside a git repo, use the git root. Otherwise use the cwd itself
        // so Read/Glob/Grep resolve relative paths from where the agent actually is.
        let new_ws_root = git_root.unwrap_or(cwd);
        if new_ws_root != self.cfg.ws_root {
            tracing::info!(
                "Working folder changed: {} → {}",
                self.cfg.ws_root.display(),
                new_ws_root.display()
            );
            self.cfg.ws_root = new_ws_root.clone();
            // Update the tools root so Read/Write/Edit/Glob/Grep resolve
            // relative paths from the new workspace root.
            self.tools.builtins.set_workspace_root(new_ws_root.clone());
            self.cached_system_prompt = None; // Force rebuild with new CLAUDE.md
        }
    }

    pub fn set_spec(&mut self, agent_id: String, spec: AgentSpec, system_prompt: String) {
        self.agent_id = Some(agent_id);
        self.reasoning_effort = spec.reasoning_effort.clone();
        self.spec = Some(spec);
        self.spec_system_prompt = Some(system_prompt);
    }

    pub fn set_manager_context(&mut self, manager: Arc<AgentManager>) {
        if let Some(agent_id) = &self.agent_id {
            self.tools.set_context(manager, agent_id.clone());
        }
    }

    pub fn set_task(&mut self, task: String) {
        self.task = Some(task);
        self.observations.clear();
        self.context_records.clear();
        self.next_context_id = 1;
        self.chat_history.clear();
    }

    pub fn set_parent_agent(&mut self, parent_agent_id: Option<String>) {
        self.parent_agent_id = parent_agent_id;
    }

    pub fn set_parent_run_id(&mut self, parent_run_id: Option<String>) {
        self.parent_run_id = parent_run_id;
    }

    pub fn set_delegation_depth(&mut self, depth: usize, max_depth: usize) {
        self.tools.builtins.set_delegation_depth(depth);
        self.tools.builtins.set_max_delegation_depth(max_depth);
    }

    pub fn set_run_id(&mut self, run_id: Option<String>) {
        self.run_id = run_id.clone();
        self.tools.set_run_id(run_id);
    }

    /// Whether this run's reply is held for the caller (`reply_held`): a
    /// turn the engine started, of which no page shows anything.
    pub fn reply_is_held(&self) -> bool {
        self.reply_held
    }

    pub fn get_task(&self) -> Option<String> {
        self.task.clone()
    }

    /// Cache which provider-backed capabilities (Memory_*, etc.) have a
    /// live provider for this session. Drives tool-schema injection and
    /// permission-tier lookup.
    ///
    /// Skill-defined tools (FetchReddit, ScanDisk, PageUpdate, …) are NOT
    /// loaded here. Each skill's tool defs are registered into
    /// `engine.tools.skill_tools` lazily, when the skill is activated for
    /// the session via `activate_skill` — `/skill-name`, the `Skill`
    /// tool, session-bound, or trigger-prefix paths. User sessions that
    /// never activate a skill stay clean: only built-ins + active
    /// capabilities visible to the model.
    /// No-op stub. Memory is an MCP server discovered at runtime
    /// (`mcp_client`); there is no capability activation set anymore.
    /// Kept as a public method until callers stop invoking it.
    pub async fn load_skill_tools(&mut self, skills: &dyn SkillRegistry) {
        let _ = skills;
        if self.spec.is_none() {}
        // Reserved for future per-session tool wiring (e.g. dynamically
        // installed skill-declared tools); currently nothing to do.
    }

    /// Read what this engine takes from outside itself — its agent's file,
    /// the installed skills (`available_skills_metadata`), the config's limits and safety
    /// settings, the routing chain, the model list and the agent's default
    /// model — when any of it changed since this engine last read it
    /// (`mark_skills_changed`, `mark_settings_changed`,
    /// `mark_agents_changed`), or never did. The
    /// one reader: at build and at the start of each turn, so a change
    /// reaches a live session at its next turn without dropping its engine
    /// (and what it holds: its prompt, what the person declined, its plan).
    /// A running turn is not touched — it holds the engine until it ends.
    /// The generation is read before the rest, so a change landing between
    /// the two is read again next time, never missed.
    pub async fn read_changes_if_any(&mut self, manager: &crate::engine::agent::AgentManager) {
        let now = manager.changes_generation();
        if self.read_at == Some(now) {
            return;
        }
        self.available_skills_metadata = manager.skills.list_metadata().await;
        self.installed_skills = manager.skills.list_skills().await;
        self.installed_skills.sort_by(|a, b| a.name.cmp(&b.name));
        self.read_spec(manager).await;
        self.read_settings(manager).await;
        self.read_at = Some(now);
    }

    /// The agent's file again. One that is gone, or cannot be read, leaves
    /// the open chat on what it has.
    async fn read_spec(&mut self, manager: &crate::engine::agent::AgentManager) {
        let (Some(root), Some(agent_id)) = (&self.spec_root, &self.agent_id) else {
            return;
        };
        match manager.agents.find(root, agent_id).await {
            Ok(Some(file)) => self.set_spec(agent_id.clone(), file.spec, file.system_prompt),
            Ok(None) => {}
            Err(err) => tracing::warn!("Agent file of {agent_id} not read again: {err}"),
        }
    }

    async fn read_settings(&mut self, manager: &crate::engine::agent::AgentManager) {
        let config = manager.get_config_snapshot().await;
        let models = manager.models.read().await.clone();
        self.cfg.apply_settings(&config);
        self.default_models = config.routing.default_models.clone();
        self.allow_model_fallback = config.routing.model_fallback;
        let frontmatter = self.spec.as_ref().and_then(|s| s.model.clone());
        self.declares_own_model = self.agent_id.as_deref().is_some_and(|agent| {
            crate::engine::agent::AgentManager::declared_model(
                &config,
                &models,
                agent,
                frontmatter.clone(),
            )
            .is_some()
        });
        let default = self.agent_id.as_deref().and_then(|agent| {
            crate::engine::agent::AgentManager::default_model_for(
                &config,
                &models,
                agent,
                frontmatter,
            )
        });
        self.model_manager = models;
        self.follow_default_model(default);
    }

    /// Populate `available_agents_metadata` with (name, description) pairs
    /// for every agent visible to `project_root`. Parallel to
    /// `load_available_skills_metadata` — the engine consults
    /// `AgentRegistry` rather than reaching into `AgentManager.agents`
    /// directly so the lookup can be stubbed in tests.
    pub async fn load_available_agents_metadata(
        &mut self,
        agents: &dyn crate::engine::agent::registry::AgentRegistry,
        project_root: &std::path::Path,
    ) {
        if let Ok(specs) = agents.list(project_root).await {
            self.available_agents_metadata = specs
                .into_iter()
                .map(|s| (s.spec.name, s.spec.description))
                .collect();
        }
    }

    pub(crate) async fn is_cancelled(&self) -> bool {
        let Some(run_id) = &self.run_id else {
            return false;
        };
        let Some(manager) = self.tools.get_manager() else {
            return false;
        };
        manager.is_run_cancelled(run_id).await
    }

    /// The name the running agent's events and rows carry.
    pub(crate) fn agent_name(&self) -> String {
        self.agent_id.clone().unwrap_or_else(|| "unknown".to_string())
    }

    /// The status line says the model is at work again.
    pub(crate) async fn emit_thinking(&self) {
        self.emit(crate::engine::agent::AgentEvent::AgentStatus {
            agent_id: self.agent_name(),
            status: "thinking".to_string(),
            detail: Some(format!("Thinking ({})", self.model_id)),
            parent_id: self.parent_agent_id.clone(),
            run_id: self.run_id.clone(),
            parent_run_id: self.parent_run_id.clone(),
        })
        .await;
    }

    pub(crate) fn outbound_target(&self) -> String {
        self.parent_agent_id
            .clone()
            .unwrap_or_else(|| "user".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::path::PathBuf;

    fn cfg() -> EngineConfig {
        EngineConfig::from_app_config(
            &crate::config::Config::default(),
            PathBuf::from("/tmp"),
            InterfaceMode::Web,
        )
    }
    fn set(items: &[&str]) -> HashSet<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    /// An engine takes the standing compaction instruction trimmed, at
    /// build and when the config changes; a blank one is none.
    #[test]
    fn an_engine_takes_the_standing_compact_instructions() {
        let mut config = crate::config::Config::default();
        config.agent.compact_instructions = Some("  Keep the paths.  ".into());
        let mut engine =
            EngineConfig::from_app_config(&config, PathBuf::from("/tmp"), InterfaceMode::Web);
        assert_eq!(
            engine.compact_instructions.as_deref(),
            Some("Keep the paths.")
        );
        config.agent.compact_instructions = Some("   ".into());
        engine.apply_settings(&config);
        assert_eq!(engine.compact_instructions, None);
    }

    /// A new engine falls back as a config with no word on it does: the
    /// default is decided once, by `RoutingConfig::default`.
    #[test]
    fn a_new_engine_takes_model_fallback_from_the_routing_default() {
        let models =
            std::sync::Arc::new(crate::provider::models::ModelManager::new_with_credentials(
                vec![],
                &crate::credentials::Credentials::default(),
            ));
        let engine = AgentEngine::new(cfg(), models, "m".into(), AgentRole::Lead).unwrap();
        assert_eq!(
            engine.allow_model_fallback,
            crate::config::RoutingConfig::default().model_fallback
        );
    }

    #[test]
    fn test_skill_tool_scope_restricts_and_intersects() {
        // No restrictions → all tools allowed.
        let c = cfg();
        assert!(c.effective_tool_restrictions().is_none());
        assert!(c.is_tool_allowed("Bash"));

        // Skill-only scope narrows to the skill's declared tools.
        let mut c = cfg();
        c.skill_allowed_tools = Some(set(&["Read", "Bash", "AskUser", "mcp__memory__memory_add"]));
        assert!(c.is_tool_allowed("Bash"));
        assert!(c.is_tool_allowed("AskUser"));
        assert!(c.is_tool_allowed("mcp__memory__memory_add"));
        assert!(!c.is_tool_allowed("WebFetch"));

        // Skill ∩ mission → only tools in BOTH survive.
        let mut c = cfg();
        c.skill_allowed_tools = Some(set(&["Read", "Bash", "Edit"]));
        c.session_toolset =
            crate::engine::session_spec::Tools::Mission(Some(set(&["Read", "Bash"])));
        let eff = c.effective_tool_restrictions().unwrap();
        assert_eq!(eff, set(&["Read", "Bash"]));
        assert!(!c.is_tool_allowed("Edit"));
    }
}
