//! The `data` payload of each UI event, as a type.
//!
//! Every payload the mapping sends is one of these structs, serialized into
//! `UiEvent.data`. Under `cargo test` each derives `TS` and exports into
//! `ui/src/types/generated/` (scripts/gen-types.sh), so the UI reads the same
//! shapes the engine writes instead of `any`.

use crate::engine::events::{BackgroundTask, QueuedChatItem};
use crate::engine::model_choice::FallbackReason;
use crate::engine::tools::AskUserQuestion;
use crate::engine::{AgentOutcome, Plan};
use serde::Serialize;

#[cfg(test)]
use ts_rs::TS;

/// `message`: one chat line.
#[derive(Serialize)]
#[cfg_attr(test, derive(TS), ts(export))]
pub(super) struct MessageData {
    pub from: String,
    pub to: String,
    pub role: String,
    pub run_id: Option<String>,
    pub parent_agent_id: Option<String>,
    /// A person's message: the sending surface's id for its bubble.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub client_id: Option<String>,
    /// A hand-off: the device the user's task continues from.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub via: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub via_note: Option<String>,
    /// An agent's reply that is the spoken contract's silence
    /// (`resident::is_silent_reply`): the chat shows no words for it.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(test, ts(optional = nullable))]
    pub silent: bool,
    /// A person's message: its pictures as the engine keeps them — the same
    /// URLs the state endpoints hand out.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(test, ts(optional = nullable))]
    pub images: Vec<String>,
    /// A line of hers: its offers, each a button under her label — the same
    /// buttons a saved row's meta carries (`offers`).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(test, ts(optional = nullable))]
    pub offers: Vec<OfferButton>,
}

/// `token` carrying a reasoning token.
#[derive(Serialize)]
#[cfg_attr(test, derive(TS), ts(export))]
pub(super) struct TokenData {
    pub thinking: bool,
}

/// `text_segment`.
#[derive(Serialize)]
#[cfg_attr(test, derive(TS), ts(export))]
pub(super) struct TextSegmentData {
    pub parent_id: Option<String>,
}

/// `content_block` / `start`.
#[derive(Serialize)]
#[cfg_attr(test, derive(TS), ts(export))]
pub(super) struct ContentBlockStartData {
    pub block_id: String,
    pub block_type: String,
    pub tool: Option<String>,
    pub args: Option<String>,
    pub parent_id: Option<String>,
    pub run_id: Option<String>,
    pub parent_run_id: Option<String>,
}

/// `content_block` / `update`. A tool's extra fields (e.g. an edit's diff)
/// ride flat beside the fixed ones and win on a clash.
#[derive(Serialize)]
#[cfg_attr(test, derive(TS), ts(export))]
pub(super) struct ContentBlockUpdateData {
    pub block_id: String,
    pub status: Option<String>,
    pub summary: Option<String>,
    pub is_error: Option<bool>,
    pub parent_id: Option<String>,
    pub run_id: Option<String>,
    pub parent_run_id: Option<String>,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

/// `turn_complete`.
#[derive(Serialize)]
#[cfg_attr(test, derive(TS), ts(export))]
pub(super) struct TurnCompleteData {
    pub duration_ms: Option<u64>,
    pub context_tokens: Option<usize>,
    pub parent_id: Option<String>,
    pub run_id: Option<String>,
    pub parent_run_id: Option<String>,
}

/// `ask_user`.
#[derive(Serialize)]
#[cfg_attr(test, derive(TS), ts(export))]
pub(super) struct AskUserData {
    pub question_id: String,
    pub questions: Vec<AskUserQuestion>,
}

/// `widget_resolved`.
#[derive(Serialize)]
#[cfg_attr(test, derive(TS), ts(export))]
pub(super) struct WidgetResolvedData {
    pub widget_id: String,
}

/// `notice_told`: a notice of Ling's work was said aloud while the person
/// was away; what it is about — a run's reply, a waiting question's card —
/// shows a folded mark of it.
#[derive(Serialize)]
#[cfg_attr(test, derive(TS), ts(export))]
pub(super) struct NoticeToldData {
    pub run_id: Option<String>,
    pub question_id: Option<String>,
    /// When it was said, Unix seconds.
    pub at: u64,
    /// Her line, kept on the mark.
    pub line: String,
}

/// `followups`.
#[derive(Serialize)]
#[cfg_attr(test, derive(TS), ts(export))]
pub(super) struct FollowupsData {
    pub items: Vec<String>,
    pub run_id: Option<String>,
}

/// `model_fallback`.
#[derive(Serialize)]
#[cfg_attr(test, derive(TS), ts(export))]
pub(super) struct ModelFallbackData {
    pub preferred_model: String,
    pub actual_model: String,
    /// The two models as the picker names them: what a page says.
    pub preferred_name: String,
    pub actual_name: String,
    pub reason: FallbackReason,
    pub run_id: Option<String>,
    /// A subagent's run: the main chat's model and status stay as they are.
    pub subagent: bool,
}

/// `tool_progress`.
#[derive(Serialize)]
#[cfg_attr(test, derive(TS), ts(export))]
pub(super) struct ToolProgressData {
    pub tool: String,
    pub line: String,
    pub stream: String,
}

/// `activity`: an agent's status line.
#[derive(Serialize)]
#[cfg_attr(test, derive(TS), ts(export))]
pub(super) struct ActivityData {
    pub status: String,
    pub parent_id: Option<String>,
    pub run_id: Option<String>,
    pub parent_run_id: Option<String>,
}

/// `queue`.
#[derive(Serialize)]
#[cfg_attr(test, derive(TS), ts(export))]
pub(super) struct QueueData {
    pub items: Vec<QueuedChatItem>,
}

/// `tasks`.
#[derive(Serialize)]
#[cfg_attr(test, derive(TS), ts(export))]
pub(super) struct TasksData {
    pub tasks: Vec<BackgroundTask>,
}

/// `run` / `outcome`.
#[derive(Serialize)]
#[cfg_attr(test, derive(TS), ts(export))]
pub(super) struct OutcomeData {
    pub outcome: AgentOutcome,
}

/// `run` / `context_usage`.
#[derive(Serialize)]
#[cfg_attr(test, derive(TS), ts(export))]
pub(super) struct ContextUsageData {
    pub agent_id: String,
    pub stage: String,
    pub message_count: usize,
    pub char_count: usize,
    pub estimated_tokens: usize,
    pub token_limit: Option<usize>,
    pub actual_prompt_tokens: Option<usize>,
    pub actual_completion_tokens: Option<usize>,
    pub compressed: bool,
    pub summary_count: usize,
}

/// `run` / `subagent_spawned`.
#[derive(Serialize)]
#[cfg_attr(test, derive(TS), ts(export))]
pub(super) struct SubagentSpawnedData {
    pub subagent_id: String,
    pub task: String,
    pub subagent_run_id: Option<String>,
    pub parent_run_id: Option<String>,
}

/// `run` / `subagent_result`.
#[derive(Serialize)]
#[cfg_attr(test, derive(TS), ts(export))]
pub(super) struct SubagentResultData {
    pub subagent_id: String,
    pub outcome: AgentOutcome,
    /// The report the child handed back, when it sent one.
    pub report: Option<String>,
    pub subagent_run_id: Option<String>,
    pub parent_run_id: Option<String>,
}

/// `run` / `plan_update`.
#[derive(Serialize)]
#[cfg_attr(test, derive(TS), ts(export))]
pub(super) struct PlanUpdateData {
    pub plan: Plan,
}

/// `run` / `resync`.
#[derive(Serialize)]
#[cfg_attr(test, derive(TS), ts(export))]
pub(super) struct ResyncData {
    pub reason: String,
    pub lagged_count: Option<u64>,
}

/// `notification` for a new session. (Mission notifications carry the
/// engine's `NotificationPayload` as-is.)
#[derive(Serialize)]
#[cfg_attr(test, derive(TS), ts(export))]
pub(super) struct SessionCreatedData {
    /// Always `"session_created"`.
    #[cfg_attr(test, ts(type = "\"session_created\""))]
    pub kind: String,
    pub session_id: String,
    pub title: String,
    pub creator: String,
    pub project: Option<String>,
    pub project_name: Option<String>,
    pub skill: Option<String>,
    pub mission_id: Option<String>,
}

/// `app_launched`.
#[derive(Serialize)]
#[cfg_attr(test, derive(TS), ts(export))]
pub(super) struct AppLaunchedData {
    pub skill: String,
    pub launcher: String,
    pub url: String,
    pub title: String,
    pub width: Option<u32>,
    pub height: Option<u32>,
    /// The window that opens it answers with this (`POST /api/apps/launched`).
    pub launch: Option<String>,
}

/// `working_folder`.
#[derive(Serialize)]
#[cfg_attr(test, derive(TS), ts(export))]
pub(super) struct WorkingFolderData {
    pub cwd: String,
    pub project: Option<String>,
    pub project_name: Option<String>,
}

/// `room_chat`.
#[derive(Serialize)]
#[cfg_attr(test, derive(TS), ts(export))]
pub(super) struct RoomChatData {
    pub sender_id: String,
    pub sender_name: String,
    pub avatar_url: Option<String>,
    pub text: String,
}

/// `skill_save_changed`.
#[derive(Serialize)]
#[cfg_attr(test, derive(TS), ts(export))]
pub(super) struct SkillSaveChangedData {
    pub skill: String,
    pub version: u64,
    pub conflicts: Vec<String>,
}

/// `quests_changed`.
#[derive(Serialize)]
#[cfg_attr(test, derive(TS), ts(export))]
pub(super) struct QuestsChangedData {
    pub app: String,
}

/// `allowance_spent`.
#[derive(Serialize)]
#[cfg_attr(test, derive(TS), ts(export))]
pub(super) struct AllowanceSpentData {
    /// `"trial"` or `"monthly"`.
    pub reason: String,
}

/// `device_topic`.
#[derive(Serialize)]
#[cfg_attr(test, derive(TS), ts(export))]
pub(super) struct DeviceTopicData {
    topic: String,
    op: String,
    #[cfg_attr(test, ts(type = "unknown"))]
    payload: serde_json::Value,
    from_device: Option<String>,
}

impl DeviceTopicData {
    pub(super) fn for_receiver(
        topic: String,
        op: String,
        payload: serde_json::Value,
        from_device: Option<String>,
        about: Option<&crate::account::data::DataAccount>,
        receiver: &crate::server::person::Person,
    ) -> Option<Self> {
        let payload = crate::server::api::topic::payload_for(&topic, &op, payload, about, receiver)?;
        Some(Self {
            topic,
            op,
            payload,
            from_device,
        })
    }
}

/// `pet_voice`.
#[derive(Serialize)]
#[cfg_attr(test, derive(TS), ts(export))]
pub(super) struct PetVoiceData {
    pub muted: bool,
}

/// `pet_speak`.
#[derive(Serialize)]
#[cfg_attr(test, derive(TS), ts(export))]
pub(super) struct PetSpeakData {
    pub text: String,
    pub emotion: Option<String>,
    pub voice: bool,
    /// The line's spoken copy in clauses, in order — the surface asks
    /// `/api/tts` for each and plays the first while the rest are made.
    /// Empty when the voice is off.
    pub chunks: Vec<crate::server::api::tts_text::SpokenChunk>,
    /// The problem this line raised, if it raised one: what the bubble's
    /// "Not now" and a tapped offer answer (`POST /api/yinyue/answer`).
    pub problem: Option<String>,
    /// Its offers, each a button under her label.
    pub offers: Vec<OfferButton>,
    /// A notice that a question waits: the question, whose own card her
    /// bubble carries (its approve/deny, answered as on the page).
    pub question_id: Option<String>,
}

/// One offer as a button: her label, and what a tap runs — a skill's tool
/// through `POST /api/skills/{skill}/tools/{tool}`, or its page opened.
#[derive(Serialize)]
#[cfg_attr(test, derive(TS), ts(export))]
pub(super) struct OfferButton {
    pub label: String,
    /// `tool` or `open`.
    pub kind: String,
    pub skill: String,
    pub tool: Option<String>,
    #[cfg_attr(test, ts(type = "Record<string, unknown> | null"))]
    pub args: Option<serde_json::Value>,
    /// The tool's tier: anything above `read` asks before it runs.
    pub tier: Option<String>,
    /// The page's view to land on, for `open`.
    pub view: Option<String>,
}

impl From<crate::perception::offer::Shown> for OfferButton {
    fn from(s: crate::perception::offer::Shown) -> Self {
        use crate::perception::offer::Offer;
        match s.offer {
            Offer::Tool { skill, tool, args, tier } => Self {
                label: s.label,
                kind: "tool".into(),
                skill,
                tool: Some(tool),
                args: (!args.is_null()).then_some(args),
                tier: Some(tier.word().to_string()),
                view: None,
            },
            Offer::Open { skill, view } => Self {
                label: s.label,
                kind: "open".into(),
                skill,
                tool: None,
                args: None,
                tier: None,
                view,
            },
        }
    }
}

/// `pet_express`.
#[derive(Serialize)]
#[cfg_attr(test, derive(TS), ts(export))]
pub(super) struct PetExpressData {
    pub emotion: Option<String>,
    pub action: Option<String>,
}
