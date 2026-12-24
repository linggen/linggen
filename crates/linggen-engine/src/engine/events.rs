//! `ServerEvent` and the event-payload types broadcast over WebRTC data channels.
//!
//! Each variant maps either to an internal engine event
//! ([`from_agent_event`](ServerEvent::from_agent_event)) or to a transport-layer
//! signal (queue updates, app launches, room control).

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentStatusKind {
    Idle,
    ModelLoading,
    Thinking,
    CallingTool,
    Working,
}

impl AgentStatusKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::ModelLoading => "model_loading",
            Self::Thinking => "thinking",
            Self::CallingTool => "calling_tool",
            Self::Working => "working",
        }
    }

    pub fn from_str_loose(s: &str) -> Self {
        match s.to_ascii_lowercase().as_str() {
            "idle" => Self::Idle,
            "model_loading" => Self::ModelLoading,
            "thinking" => Self::Thinking,
            "calling_tool" => Self::CallingTool,
            "working" => Self::Working,
            _ => Self::Working,
        }
    }
}
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(any(test, feature = "test-support"), derive(ts_rs::TS), ts(export))]
pub struct QueuedChatItem {
    pub id: String,
    pub agent_id: String,
    pub session_id: String,
    pub preview: String,
    pub timestamp: u64,
    /// Steer is offered: it sends the message in now (a native turn hands
    /// off what it waits on; a Claude one gets it at priority `now`). False
    /// once steered. The chat hides it while a native question is open.
    pub steerable: bool,
    /// In a day's session, the place it was sent from
    /// (`turn_place::told_place`): another page shows it as waiting from
    /// there, and only its own page offers Edit and Remove. Absent elsewhere.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "test-support"), ts(optional))]
    pub place: Option<String>,
    /// The message as sent and its pictures, kept on the engine so an Edit
    /// can hand them back; never pushed with the queue.
    #[serde(skip)]
    #[cfg_attr(any(test, feature = "test-support"), ts(skip))]
    pub text: String,
    #[serde(skip)]
    #[cfg_attr(any(test, feature = "test-support"), ts(skip))]
    pub images: Vec<String>,
    /// The line was spoken aloud (`ChatRequest::heard`): the row it becomes,
    /// when it leaves the queue, carries the mark as a direct line would.
    #[serde(skip)]
    #[cfg_attr(any(test, feature = "test-support"), ts(skip))]
    pub heard: bool,
}
/// One background task of a session (doc/background-tasks-spec.md).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(any(test, feature = "test-support"), derive(ts_rs::TS), ts(export))]
pub struct BackgroundTask {
    /// The task's own id.
    pub id: String,
    /// Session agent that started the task, if known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "test-support"), ts(optional))]
    pub owner_agent: Option<String>,
    /// Work started inside a delegated run does not wake a session agent.
    #[serde(default)]
    pub child_owner: bool,
    /// "shell", "subagent", "watch", "workflow" or the runtime's own label.
    pub kind: String,
    /// What it is: its command line or description.
    pub title: String,
    /// "running", "completed", "failed", "stopped" or "interrupted".
    pub status: String,
    /// Unix milliseconds.
    pub started_at: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "test-support"), ts(optional))]
    pub ended_at: Option<u64>,
    /// Its latest output line or activity while it runs.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "test-support"), ts(optional))]
    pub activity: Option<String>,
    /// How it ended, in a line.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "test-support"), ts(optional))]
    pub summary: Option<String>,
    /// Where its whole output is.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "test-support"), ts(optional))]
    pub output_file: Option<String>,
    /// The subagent pane tab of a background subagent.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "test-support"), ts(optional))]
    pub subagent_id: Option<String>,
    /// The place of the turn that started it (`TurnPlace::key`): its end is
    /// told there. Never pushed.
    #[serde(skip)]
    #[cfg_attr(any(test, feature = "test-support"), ts(skip))]
    pub place: Option<String>,
    /// The run whose call started it (a live talk's view tells an ask's
    /// work going on in it only when the run serving the ask started it:
    /// `talk_view`). Never pushed.
    #[serde(skip)]
    #[cfg_attr(any(test, feature = "test-support"), ts(skip))]
    pub run: Option<String>,
}

impl BackgroundTask {
    pub fn running(id: &str, kind: &str, title: &str) -> Self {
        Self {
            id: id.into(),
            owner_agent: None,
            child_owner: false,
            kind: kind.into(),
            title: title.into(),
            status: "running".into(),
            started_at: crate::util::now_ts_ms(),
            ended_at: None,
            activity: None,
            summary: None,
            output_file: None,
            subagent_id: None,
            place: None,
            run: None,
        }
    }

    pub fn is_running(&self) -> bool {
        self.status == "running"
    }

    pub fn end(&mut self, status: &str) {
        self.status = status.into();
        self.ended_at.get_or_insert_with(crate::util::now_ts_ms);
        self.activity = None;
    }
}

/// Discriminated payload for the Notification event.
/// Add new variants here to introduce new notification types.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[cfg_attr(any(test, feature = "test-support"), derive(ts_rs::TS), ts(export))]
pub enum NotificationPayload {
    MissionCompleted {
        mission_id: String,
        mission_name: String,
        status: String,
        /// Tool calls in the run that ended in failure (`run_faults`); 0 for
        /// a clean run. The run's record holds which.
        failure_count: u32,
        /// The run stopped at its step limit rather than on a final reply.
        hit_limit: bool,
        run_id: String,
        session_id: Option<String>,
    },
    /// An interactive/agent run failed (the agent loop errored out). Yinyue's
    /// watch loop turns this into a brief in-character apology to the user.
    /// Carries the failing agent so she can skip her own failures (no self-loop),
    /// and whether the failure was a missing sign-in — an auth failure has a fix
    /// the user can act on, so her line points at it instead of apologizing vaguely.
    RunFailed {
        agent_id: String,
        session_id: Option<String>,
        /// The run that failed: its chat row is what a notice of it marks.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        run_id: Option<String>,
        auth_required: bool,
    },
    /// A top-level interactive run completed successfully. Yinyue may herald it,
    /// but it fires on every reply — her watch presence-gates it (only worth a
    /// word when the user has stepped away).
    RunCompleted {
        agent_id: String,
        session_id: Option<String>,
        /// The run that finished: its reply is what a notice of it marks.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        run_id: Option<String>,
    },
}
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type")]
pub enum ServerEvent {
    StateUpdated,
    /// The Yinyue presenter set changed (a surface subscribed / released /
    /// disconnected). Carries no payload: each peer re-evaluates whether IT is
    /// the FCFS holder (against its own peer id) and the holder renders her
    /// while every other surface stays blank. See `ServerState::yinyue_*`.
    YinyuePresenterChanged,
    /// The pet has something to say — a pushed "speak" cue for every surface
    /// (pet / menubar / web overlay). Carries the line and an optional emotion;
    /// the surface fetches the audio from `/api/tts` and renders the bubble +
    /// expression. Global (no session) so it reaches all of the user's surfaces.
    /// Generic across pets/mascots (Yinyue today, others later).
    PetSpeak {
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        emotion: Option<String>,
        /// False while her voice is muted on this machine: the surface shows
        /// the bubble and fetches no audio.
        voice: bool,
        /// The session she said it in (`None`: her own thread): the line
        /// reaches the surface that session's person holds her on. Never
        /// sent to a surface.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session_id: Option<String>,
        /// The problem this line raised, when it raised one — what a "not
        /// now" or a tapped offer is answered against.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        problem: Option<String>,
        /// Its offers, each under her label: buttons the person may tap.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        offers: Vec<crate::perception::offer::Shown>,
        /// A notice that a question waits: the question it is about, so her
        /// bubble carries that question's own card.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        question_id: Option<String>,
    },
    /// A notice of Ling's work was said aloud while the person was away:
    /// the thing it is about — a run's reply (`run_id`) or a waiting
    /// question (`question_id`) — carries a folded mark of it, said `at`
    /// (Unix seconds), her line kept on it.
    NoticeTold {
        session_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        run_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        question_id: Option<String>,
        at: u64,
        line: String,
    },
    /// The pet's voice on this machine was turned off or on. Global and sent
    /// to every surface, so whichever is playing her stops at once.
    PetVoice {
        muted: bool,
    },
    /// The pet expresses on its avatar — a sustained mood and/or a one-shot
    /// gesture (no speech). Emitted by the `Express` tool. Global, like Speak.
    /// Generic across pets/mascots (Yinyue today, others later).
    PetExpress {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        emotion: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        action: Option<String>,
        /// The session of the turn that expressed it, as for `PetSpeak`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session_id: Option<String>,
    },
    /// One agent's one-way message to another. Internal — consumed by the
    /// recipient's watch loop (Yinyue), never rendered as a UI banner.
    AgentChat {
        from: String,
        to: String,
        message: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        app: Option<String>,
        /// Sent on a turn a person spoke: what it tells, they asked for.
        #[serde(default)]
        asked: bool,
        /// The session of the turn that sent it: a message from a day is
        /// delivered in that day.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session_id: Option<String>,
    },
    Message {
        from: String,
        to: String,
        content: String,
        session_id: Option<String>,
        /// Set when this message comes from a subagent — lets the UI
        /// route it into the SubagentPane instead of the main chat
        /// (matching how the activity/content-block events carry
        /// these). Both fall back to None for top-level (depth-0)
        /// messages.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        run_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent_agent_id: Option<String>,
        /// The person's message: the id its surface gave it (`ChatMsg::
        /// client_id`), echoed so that surface swaps its own bubble for
        /// what was kept instead of showing both.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        client_id: Option<String>,
        /// The device a hand-off row continues the user's task from.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        via: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        via_note: Option<String>,
        /// The pictures a person's message carried, as the URLs the state
        /// endpoints hand out (`/api/sessions/images?…`), so a surface draws
        /// them as the turn lands — no reload.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        images: Vec<String>,
        /// Her offers on her line, each under her label (`ChatMsg::offers`):
        /// the row's buttons as it lands. Only her row writer sets them.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        offers: Vec<crate::perception::offer::Shown>,
    },
    SubagentSpawned {
        parent_id: String,
        subagent_id: String,
        task: String,
        session_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subagent_run_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent_run_id: Option<String>,
    },
    SubagentResult {
        parent_id: String,
        subagent_id: String,
        outcome: crate::engine::AgentOutcome,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        report: Option<String>,
        session_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subagent_run_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent_run_id: Option<String>,
    },
    AgentStatus {
        agent_id: String,
        status: String,
        detail: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        status_id: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        lifecycle: Option<String>, // "doing" | "done"
        #[serde(skip_serializing_if = "Option::is_none")]
        parent_agent_id: Option<String>,
        session_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        run_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent_run_id: Option<String>,
    },
    QueueUpdated {
        session_id: String,
        agent_id: String,
        items: Vec<QueuedChatItem>,
    },
    /// A native background task changed (internal: the server lists it and
    /// answers its end with a turn; never a UI event itself).
    BackgroundTask {
        session_id: Option<String>,
        agent_id: String,
        task: BackgroundTask,
        notice: Option<String>,
    },
    /// A session's background task list, whole, after any change.
    TasksUpdated {
        session_id: String,
        tasks: Vec<BackgroundTask>,
    },
    ContextUsage {
        agent_id: String,
        stage: String,
        message_count: usize,
        char_count: usize,
        estimated_tokens: usize,
        #[serde(skip_serializing_if = "Option::is_none")]
        token_limit: Option<usize>,
        #[serde(skip_serializing_if = "Option::is_none")]
        actual_prompt_tokens: Option<usize>,
        #[serde(skip_serializing_if = "Option::is_none")]
        actual_completion_tokens: Option<usize>,
        compressed: bool,
        summary_count: usize,
        session_id: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        run_id: Option<String>,
    },
    Outcome {
        agent_id: String,
        outcome: crate::engine::AgentOutcome,
        session_id: Option<String>,
        /// The run this event belongs to — the key the UI binds it by.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        run_id: Option<String>,
    },
    Token {
        agent_id: String,
        token: String,
        done: bool,
        thinking: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        session_id: Option<String>,
        /// The run this event belongs to — the key the UI binds it by.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        run_id: Option<String>,
    },
    PlanUpdate {
        agent_id: String,
        plan: crate::engine::Plan,
        session_id: Option<String>,
    },
    MissionTriggered {
        mission_id: String,
        agent_id: String,
        project_root: String,
        session_id: Option<String>,
    },
    Notification(NotificationPayload),
    /// A new session was created — used to update the unified session list in real-time.
    SessionCreated {
        session_id: String,
        title: String,
        creator: String,
        project: Option<String>,
        project_name: Option<String>,
        skill: Option<String>,
        mission_id: Option<String>,
    },
    TextSegment {
        agent_id: String,
        text: String,
        parent_id: Option<String>,
        session_id: Option<String>,
        /// The run this event belongs to — the key the UI binds it by.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        run_id: Option<String>,
    },
    AskUser {
        agent_id: String,
        question_id: String,
        questions: Vec<crate::engine::tools::AskUserQuestion>,
        session_id: Option<String>,
    },
    /// Generic "widget resolved" event — dismisses any interactive widget
    /// (AskUser permission, plan approval, etc.) on all connected clients.
    WidgetResolved {
        widget_id: String,
        session_id: Option<String>,
    },
    /// What the person would most likely type next (the input's hint),
    /// stamped with the turn it follows.
    Followups {
        agent_id: String,
        items: Vec<String>,
        run_id: Option<String>,
        session_id: Option<String>,
    },
    ModelFallback {
        agent_id: String,
        preferred_model: String,
        actual_model: String,
        preferred_name: String,
        actual_name: String,
        reason: crate::engine::model_choice::FallbackReason,
        run_id: Option<String>,
        subagent: bool,
        session_id: Option<String>,
    },
    ToolProgress {
        agent_id: String,
        tool: String,
        line: String,
        stream: String, // "stdout" | "stderr"
        session_id: Option<String>,
        /// The run this event belongs to — the key the UI binds it by.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        run_id: Option<String>,
    },
    Resync {
        reason: String,
        lagged_count: Option<u64>,
    },
    /// An app-enabled skill was launched (web, bash, or url).
    AppLaunched {
        skill: String,
        launcher: String,
        url: String,
        title: String,
        width: Option<u32>,
        height: Option<u32>,
        session_id: Option<String>,
    },
    /// A new content block started within the current assistant turn.
    ContentBlockStart {
        agent_id: String,
        block_id: String,
        block_type: String,
        tool: Option<String>,
        args: Option<String>,
        parent_id: Option<String>,
        session_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        run_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent_run_id: Option<String>,
    },
    /// Update an existing content block (status change, result summary).
    ContentBlockUpdate {
        agent_id: String,
        block_id: String,
        status: Option<String>,
        summary: Option<String>,
        is_error: Option<bool>,
        parent_id: Option<String>,
        /// Optional extra payload (e.g. diff data for Edit/Write tools).
        extra: Option<serde_json::Value>,
        session_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        run_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent_run_id: Option<String>,
    },
    /// Signal that the assistant turn is complete (single finalizer).
    TurnComplete {
        agent_id: String,
        duration_ms: Option<u64>,
        context_tokens: Option<usize>,
        parent_id: Option<String>,
        session_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        run_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent_run_id: Option<String>,
    },
    /// Working folder changed — agent cd'd to a new directory.
    WorkingFolderChanged {
        session_id: String,
        cwd: String,
        project: Option<String>,
        project_name: Option<String>,
    },
    /// Room chat message — relayed between all peers in a proxy room.
    RoomChat {
        sender_id: String,
        sender_name: String,
        avatar_url: Option<String>,
        text: String,
    },
    /// Owner disabled the room — all consumer peers should disconnect.
    RoomDisabled,
    /// A skill's cloud save was pulled: the account's copy replaced the files
    /// here, so a page showing them must read again. Global — every surface;
    /// the embed chat relays it to its skill page as `save_changed`.
    /// `conflicts`: copies kept of changes made here that the pull replaced.
    SkillSaveChanged {
        skill: String,
        version: u64,
        conflicts: Vec<String>,
    },
    /// An app's quest facts changed (`<app>.json` was written in an
    /// account's quests, `place`). Told to every surface of the account
    /// whose quests they are (`account::data::store`) — a page that shows
    /// quests reads them again; the embed chat relays it to its skill page
    /// as `quests_changed`. `app` is the file stem, never read by the engine.
    QuestsChanged {
        app: String,
        #[serde(skip)]
        place: std::path::PathBuf,
    },
    /// What `account`'s person wants left alone changed here. Told to that
    /// account's surfaces and to no other, without what is on the list: a
    /// phone sends its own and is answered with both joined
    /// (`doc/webrtc-spec.md` § What is left alone).
    LeaveAloneChanged {
        #[serde(skip)]
        account: crate::account::data::DataAccount,
    },
    /// A turn was refused because the account's Linggen Cloud allowance is
    /// spent (`reason`: `"trial"` or `"monthly"`). Session-scoped, so a page
    /// whose turns run unseen (hidden kickoffs, light turns) learns it as a
    /// fact; the embed chat relays it to its skill page as `allowance_spent`.
    AllowanceSpent {
        agent_id: String,
        session_id: Option<String>,
        reason: String,
    },
    /// A device-to-device control message on a named topic (`dj`, `media`, …).
    /// The daemon is the hub: any peer publishes, every other surface of the
    /// same account receives (`about`: whose it is; none: no one's).
    /// `from_device` lets a publisher ignore its own echo.
    DeviceTopic {
        topic: String,
        op: String,
        payload: serde_json::Value,
        from_device: Option<String>,
        #[serde(skip)]
        about: Option<crate::account::data::DataAccount>,
    },
}

impl ServerEvent {
    /// Convert a 1:1 `AgentEvent` variant into the corresponding `ServerEvent`.
    /// Returns `None` for variants that require special handling (AgentStatus).
    pub fn from_agent_event(
        event: crate::engine::agent::AgentEvent,
        session_id: Option<String>,
    ) -> Option<Self> {
        use crate::engine::agent::AgentEvent;
        match event {
            AgentEvent::StateUpdated => Some(Self::StateUpdated),
            AgentEvent::Message {
                from,
                to,
                content,
                run_id,
                parent_id,
            } => Some(Self::Message {
                from,
                to,
                content,
                session_id,
                run_id,
                parent_agent_id: parent_id,
                client_id: None,
                via: None,
                via_note: None,
                images: Vec::new(),
                offers: Vec::new(),
            }),
            AgentEvent::SubagentSpawned {
                parent_id,
                subagent_id,
                task,
                subagent_run_id,
                parent_run_id,
            } => Some(Self::SubagentSpawned {
                parent_id,
                subagent_id,
                task,
                session_id,
                subagent_run_id,
                parent_run_id,
            }),
            AgentEvent::SubagentResult {
                parent_id,
                subagent_id,
                outcome,
                report,
                subagent_run_id,
                parent_run_id,
            } => Some(Self::SubagentResult {
                parent_id,
                subagent_id,
                outcome,
                report,
                session_id,
                subagent_run_id,
                parent_run_id,
            }),
            AgentEvent::Outcome {
                agent_id,
                outcome,
                run_id,
            } => Some(Self::Outcome {
                agent_id,
                outcome,
                session_id,
                run_id,
            }),
            AgentEvent::ContextUsage {
                agent_id,
                stage,
                message_count,
                char_count,
                estimated_tokens,
                token_limit,
                actual_prompt_tokens,
                actual_completion_tokens,
                compressed,
                summary_count,
                run_id,
            } => Some(Self::ContextUsage {
                agent_id,
                stage,
                message_count,
                char_count,
                estimated_tokens,
                token_limit,
                actual_prompt_tokens,
                actual_completion_tokens,
                compressed,
                summary_count,
                session_id,
                run_id,
            }),
            AgentEvent::PlanUpdate { agent_id, plan } => Some(Self::PlanUpdate {
                agent_id,
                plan,
                session_id,
            }),
            AgentEvent::AgentChat {
                from,
                to,
                message,
                app,
                asked,
            } => Some(Self::AgentChat {
                from,
                to,
                message,
                app,
                asked,
                session_id,
            }),
            AgentEvent::PetExpress { emotion, action } => Some(Self::PetExpress {
                emotion,
                action,
                session_id,
            }),
            AgentEvent::PetVoice { muted } => Some(Self::PetVoice { muted }),
            AgentEvent::BackgroundTask {
                agent_id,
                task,
                notice,
            } => Some(Self::BackgroundTask {
                session_id,
                agent_id,
                task,
                notice,
            }),
            AgentEvent::TextSegment {
                agent_id,
                text,
                parent_id,
                run_id,
            } => Some(Self::TextSegment {
                agent_id,
                text,
                parent_id,
                session_id,
                run_id,
            }),
            AgentEvent::Followups {
                agent_id,
                items,
                run_id,
            } => Some(Self::Followups {
                agent_id,
                items,
                run_id,
                session_id,
            }),
            AgentEvent::ModelFallback {
                agent_id,
                preferred_model,
                actual_model,
                preferred_name,
                actual_name,
                reason,
                run_id,
                subagent,
            } => Some(Self::ModelFallback {
                agent_id,
                preferred_model,
                actual_model,
                preferred_name,
                actual_name,
                reason,
                run_id,
                subagent,
                session_id,
            }),
            AgentEvent::ToolProgress {
                agent_id,
                tool,
                line,
                stream,
                run_id,
            } => Some(Self::ToolProgress {
                agent_id,
                tool,
                line,
                stream,
                session_id,
                run_id,
            }),
            AgentEvent::ContentBlockStart {
                agent_id,
                block_id,
                block_type,
                tool,
                args,
                parent_id,
                run_id,
                parent_run_id,
            } => {
                tracing::debug!(
                    "ContentBlockStart: agent={} type={} tool={:?}",
                    agent_id,
                    block_type,
                    tool
                );
                Some(Self::ContentBlockStart {
                    agent_id,
                    block_id,
                    block_type,
                    tool,
                    args,
                    parent_id,
                    session_id,
                    run_id,
                    parent_run_id,
                })
            }
            AgentEvent::ContentBlockUpdate {
                agent_id,
                block_id,
                status,
                summary,
                is_error,
                parent_id,
                extra,
                run_id,
                parent_run_id,
            } => Some(Self::ContentBlockUpdate {
                agent_id,
                block_id,
                status,
                summary,
                is_error,
                parent_id,
                extra,
                session_id,
                run_id,
                parent_run_id,
            }),
            AgentEvent::TurnComplete {
                agent_id,
                duration_ms,
                context_tokens,
                parent_id,
                run_id,
                parent_run_id,
            } => Some(Self::TurnComplete {
                agent_id,
                duration_ms,
                context_tokens,
                parent_id,
                session_id,
                run_id,
                parent_run_id,
            }),
            // AgentStatus needs special handling — return None.
            AgentEvent::AgentStatus { .. } => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "test-support"), derive(ts_rs::TS), ts(export))]
pub struct UiEvent {
    pub id: String,
    pub seq: u64,
    pub rev: u64,
    pub ts_ms: u64,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phase: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_root: Option<String>,
    /// The run the event belongs to: set on every event a run sends (its
    /// tokens, text, blocks, tool output, message, status, outcome, turn
    /// end), so a surface binds each to that run's bubble (session.md §
    /// Runs). Absent on events no run sends.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<serde_json::Value>,
    /// In a day's session, the place the turn running there stands in
    /// (`turn_place::told_running`), on the events that turn sends; absent
    /// anywhere else.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<String>,
}

/// The session id that reaches every surface over its control channel.
pub const GLOBAL: &str = "global";

/// Builders the server's `ui_events` mapping writes its events with.
impl UiEvent {
    pub fn phase(mut self, phase: &str) -> Self {
        self.phase = Some(phase.to_string());
        self
    }
    pub fn text(mut self, text: impl Into<String>) -> Self {
        self.text = Some(text.into());
        self
    }
    pub fn agent(mut self, agent_id: impl Into<String>) -> Self {
        self.agent_id = Some(agent_id.into());
        self
    }
    pub fn session(mut self, session_id: Option<String>) -> Self {
        self.session_id = session_id;
        self
    }
    /// The run that sent it (`UiEvent::run_id`).
    pub fn run(mut self, run_id: Option<String>) -> Self {
        self.run_id = run_id;
        self
    }
    pub fn global(mut self) -> Self {
        self.session_id = Some(GLOBAL.to_string());
        self
    }
    pub fn project_root(mut self, project_root: Option<String>) -> Self {
        self.project_root = project_root;
        self
    }
    pub fn data(mut self, data: impl serde::Serialize) -> Self {
        self.data = serde_json::to_value(data).ok();
        self
    }
}
