mod builtin;
use crate::util::LockExt;
pub use builtin::builtin_reaches_host;
pub use builtin::builtin_tier;
pub use builtin::{HANG_UP, HANG_UP_TAKEN, HANG_UP_WHEN, TELL_VOICE, TEXT_SIDE};
pub(crate) use builtin::builtin_card;
#[cfg(test)]
pub(crate) use builtin::carded_builtins;
pub(crate) use builtin::tool_cacheable;
pub(crate) use builtin::tool_max_duration;
pub(crate) use builtin::unavailable as unavailable_builtins;
pub(crate) use builtin::{AppCall, RightNow};

pub mod browser_def;
pub mod browser_tool;
mod commit_task;
mod file_tools;
pub(crate) use file_tools::glob_roots;
mod foreground_shell;
mod press;
mod read_picture;
pub use read_picture::human_size;
pub(crate) mod json_schema;
pub mod memory_http;
mod memory_mcp;
pub use memory_mcp::{memory_root, place_of, MemoryPlace};
mod delegation;
mod drawing;
mod search_exec;
mod tool_helpers;
mod write_tools;

pub(crate) use delegation::{run_delegation, DelegationCancelled, TaskArgs};
pub(crate) use search_exec::kill_process_group;
// The project walk lives in `crate::project_root`; these are the names its
// callers here already use.
pub use crate::project_root::find_git_root as search_exec_find_git_root;
pub use crate::project_root::project_ancestors;
pub(crate) use crate::project_root::project_ancestors_within;
pub use tool_helpers::{canonical_tool_name, canonical_tool_names};
pub(crate) use tool_helpers::full_tool_schema_entries;
pub(crate) use tool_helpers::{normalize_tool_args, summarize_tool_args};

use crate::engine::agent::AgentManager;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Mutex;
use tracing::debug;

// ── Public types ────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
pub struct ToolCall {
    pub tool: String,
    pub args: Value,
    pub block_id: Option<String>,
}

#[derive(Debug, Serialize)]
pub enum ToolResult {
    FileList(Vec<String>),
    FileContent {
        path: String,
        content: String,
        truncated: bool,
    },
    SearchMatches(Vec<SearchMatch>),
    CommandOutput {
        exit_code: Option<i32>,
        stdout: String,
        stderr: String,
    },
    Screenshot {
        url: String,
        base64: String,
        /// Its number in the session (`turn3image1`), once numbered.
        id: String,
    },
    /// A drawn picture (`GenerateImage`). Numbered into the session like a
    /// screenshot; its bytes are dropped once kept.
    Picture {
        base64: String,
        caption: String,
        /// Who drew it ("Linggen Cloud").
        source: String,
        seconds: f64,
        /// In a skill: the skill's own copy, as (url, path).
        saved: Option<(String, String)>,
        /// Its number in the session (`turn3image1`), once numbered.
        id: String,
    },
    /// A picture file `Read` opened, readied for the model (scaled like a
    /// person's pasted picture). Numbered into the session; attached to the
    /// model once when it can see (`seen`), else its bytes are dropped.
    PictureFile {
        path: String,
        /// Its file name: the caption the chat shows.
        name: String,
        /// "PNG", "JPEG", "GIF", "WebP", "HEIC".
        kind: String,
        width: u32,
        height: u32,
        /// The file's size in bytes.
        size: u64,
        base64: String,
        seen: bool,
        /// Its number in the session (`turn3image1`), once numbered.
        id: String,
    },
    Success(String),
    AgentOutcome(crate::engine::AgentOutcome),
    WebSearchResults {
        query: String,
        results: Vec<super::web_search::WebSearchResult>,
    },
    /// Pictures of a thing, each from a page a search found (`ImageSearch`).
    PictureSearchResults {
        query: String,
        pictures: Vec<super::image_search::FoundPicture>,
        /// The pictures as one contact sheet (base64 JPEG), for a model
        /// that sees only; never kept.
        #[serde(skip)]
        sheet: String,
    },
    /// Videos about a thing (`VideoSearch`).
    VideoSearchResults {
        query: String,
        videos: Vec<super::video_search::FoundVideo>,
    },
    WebFetchContent {
        url: String,
        content: String,
        content_type: String,
        truncated: bool,
        title: String,
        pictures: Vec<super::page_pictures::WebPicture>,
        /// The page's own number as a source (`turn2search1`), once numbered.
        id: String,
    },
    AskUserResponse {
        answers: Vec<AskUserAnswer>,
    },
}

/// Byte budget for one stream of process output handed back to the model.
/// Matches `Read`'s default so no command can quietly dominate the context;
/// skill tools raise or lower it with `max_output_bytes:` in frontmatter.
pub const DEFAULT_MAX_TOOL_OUTPUT_BYTES: usize = 64 * 1024;

fn floor_char_boundary(s: &str, mut i: usize) -> usize {
    if i >= s.len() {
        return s.len();
    }
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

fn ceil_char_boundary(s: &str, mut i: usize) -> usize {
    while i < s.len() && !s.is_char_boundary(i) {
        i += 1;
    }
    i
}

/// Trim one output stream to `max_bytes`, keeping the head and the tail — a
/// command's first lines say what it did, its last lines say how it ended.
/// The dropped middle becomes a marker naming the original size, so the model
/// knows it did not see everything and can narrow the command instead of
/// reasoning from a silent cut. The result is `max_bytes` of payload plus
/// that one marker line.
pub fn cap_stream(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_string();
    }
    cap_parts(s, s, s.len(), max_bytes)
}

/// [`cap_stream`] for output kept as it was read: `head` is its start and
/// `tail` its end (they may be one and the same text), `total` how long it
/// was in all. Head and tail are cut on character boundaries.
pub fn cap_parts(head: &str, tail: &str, total: usize, max_bytes: usize) -> String {
    let head_end = floor_char_boundary(head, max_bytes * 2 / 3);
    let tail_len = max_bytes - head_end;
    let tail_start = ceil_char_boundary(tail, tail.len().saturating_sub(tail_len));
    let kept = head_end + (tail.len() - tail_start);
    format!(
        "{}\n[linggen: {} bytes omitted — output was {} bytes, capped at {}. \
Narrow the command (filter, grep, head) to see the rest.]\n{}",
        &head[..head_end],
        total.saturating_sub(kept),
        total,
        max_bytes,
        &tail[tail_start..],
    )
}

impl ToolResult {
    /// The picture this result shows the model, as the note it rides with
    /// and its base64 — a screenshot, or a picture file a seeing model read.
    pub fn attachment(&self) -> Option<(String, &str)> {
        match self {
            ToolResult::Screenshot { url, base64, .. } if !base64.is_empty() => {
                Some((format!("[screenshot of {url}]"), base64))
            }
            ToolResult::PictureFile {
                path,
                base64,
                seen: true,
                ..
            } if !base64.is_empty() => Some((format!("[picture {path}]"), base64)),
            ToolResult::PictureSearchResults { query, sheet, .. } if !sheet.is_empty() => Some((
                format!("[ImageSearch \"{query}\": contact sheet, each tile labelled by its picture's number]"),
                sheet,
            )),
            _ => None,
        }
    }
}

// ── AskUser types ───────────────────────────────────────────────────────

#[derive(Debug, Deserialize, Serialize, Clone)]
#[cfg_attr(any(test, feature = "test-support"), derive(ts_rs::TS), ts(export))]
pub struct AskUserQuestion {
    pub question: String,
    pub header: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission: Option<DirectoryPermissionMetadata>,
    pub options: Vec<AskUserOption>,
    #[serde(default)]
    #[cfg_attr(any(test, feature = "test-support"), ts(as = "Option<bool>", optional))]
    pub multi_select: bool,
}

/// Context for a native directory permission question; absent for ordinary AskUser prompts.
#[derive(Debug, Deserialize, Serialize, Clone)]
#[cfg_attr(any(test, feature = "test-support"), derive(ts_rs::TS), ts(export))]
pub struct DirectoryPermissionMetadata {
    pub path: String,
    pub mode: crate::engine::permission::PermissionMode,
    /// Why this action is asked once whatever the grants, when it is: kept
    /// in process for who may answer it how
    /// (`permission::answer_is_a_tap`), never sent.
    #[serde(skip)]
    #[cfg_attr(any(test, feature = "test-support"), ts(skip))]
    pub once: Option<crate::engine::permission::OnceAsk>,
    /// The target "Allow" grants for the session, when this question's
    /// "Allow" is a grant and not one action (the person's path question,
    /// `permission::build_scoped_read_question`): kept in process, never sent.
    #[serde(skip)]
    #[cfg_attr(any(test, feature = "test-support"), ts(skip))]
    pub allow_grants: Option<String>,
}

#[derive(Debug, Deserialize, Serialize, Clone)]
#[cfg_attr(any(test, feature = "test-support"), derive(ts_rs::TS), ts(export, optional_fields = nullable))]
pub struct AskUserOption {
    pub label: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub preview: Option<String>,
}

#[derive(Debug, Deserialize)]
struct AskUserArgs {
    questions: Vec<AskUserQuestion>,
}

#[derive(Debug, Deserialize, Serialize, Clone)]
#[cfg_attr(any(test, feature = "test-support"), derive(ts_rs::TS), ts(export, optional_fields = nullable))]
pub struct AskUserAnswer {
    pub question_index: usize,
    pub selected: Vec<String>,
    pub custom_text: Option<String>,
}

/// Tools that belong to the on-screen pet/companion (Yinyue) — only an agent
/// that lists them EXPLICITLY gets them. They're excluded from the `*` wildcard
/// so a worker agent (Ling) can't drive the avatar; it asks Yinyue via
/// `agent_chat` instead.
pub(crate) fn is_pet_scoped(name: &str) -> bool {
    matches!(name, "Express")
}

/// Tools only an agent that lists them EXPLICITLY gets — never part of the
/// `*` wildcard: the pet's own ([`is_pet_scoped`]), an agent's own notes
/// (`crate::notes`), and the prompt relay.
pub(crate) fn is_listed_only(name: &str) -> bool {
    is_pet_scoped(name) || crate::notes::is_note_tool(name) || matches!(name, "answer_prompt" | "find_tools" | "use_tool")
}

/// Bridge between the synchronous tool executor and the async server state,
/// allowing the AskUser tool to emit events and block on user responses.
pub struct AskUserBridge {
    pub events_tx: crate::engine::event_bus::EventBus,
    pub pending: Arc<Mutex<HashMap<String, PendingAskUser>>>,
    pub session_id: Option<String>,
}

pub struct PendingAskUser {
    pub agent_id: String,
    pub questions: Vec<AskUserQuestion>,
    pub sender: tokio::sync::oneshot::Sender<Vec<AskUserAnswer>>,
    pub session_id: Option<String>,
    /// The run that asked (a subagent's own run inside its turn's tree):
    /// what a notice of the wait is keyed by, through its root run.
    pub run_id: Option<String>,
    /// The tool call that raised it, as its run's id and the call's id: one
    /// call asks one card at a time, a new card for each folder it reaches.
    /// `None` for a card no tool call raised, or a call with no id.
    pub call: Option<String>,
    /// Set when the session's caller (not a person in the chat) answers this
    /// permission question — an MCP `agent_run` delegate's `agent_permit`.
    pub caller_request: Option<CallerPermissionRequest>,
}

/// A permission request raised to a non-interactive session's caller.
#[derive(Debug, Clone, Serialize)]
pub struct CallerPermissionRequest {
    pub tool: String,
    pub summary: String,
    /// The whole Bash command when `summary` cut it short: the caller
    /// permits what it can read.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    pub level: crate::engine::permission::PermissionMode,
    pub path: String,
    /// The narrowest folder a session grant may cover; `None` when the
    /// target's folder is not grantable (the home folder, `/`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dir: Option<String>,
    /// What the agent said the action is for, when the call carries it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The command's effect leaves this machine: only `allow_once` or
    /// `deny` answers it.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub outward: bool,
}

#[derive(Debug, Serialize)]
pub struct SearchMatch {
    pub path: String,
    pub line: usize,
    pub snippet: String,
}

/// Sender for streaming tool progress lines (tool_name, stream_name, line).
/// Uses tokio's unbounded channel so the sender works in sync contexts
/// and the receiver can be held across async .await points.
pub type ToolProgressSender = tokio::sync::mpsc::UnboundedSender<(String, String, String)>;

// ── Tools struct ────────────────────────────────────────────────────────

type SeenFiles = HashMap<Option<String>, HashMap<PathBuf, write_tools::FileStamp>>;

#[derive(Clone)]
pub struct Tools {
    root: PathBuf,
    pub(crate) catalogue: Option<Arc<super::catalogue::Catalogue>>,
    pub(crate) read_filter: Option<Arc<dyn Fn(&Path) -> bool + Send + Sync>>,
    /// Per-session working directory. Key = session_id, value = cwd.
    /// Sessions without an entry default to `root`.
    cwd_by_session: Arc<std::sync::Mutex<std::collections::HashMap<String, PathBuf>>>,
    /// Shared by tool-call clones, not by independently created engines.
    seen_files: Arc<std::sync::Mutex<SeenFiles>>,
    manager: Option<Arc<AgentManager>>,
    agent_id: Option<String>,
    delegation_depth: usize,
    max_delegation_depth: usize,
    run_id: Option<String>,
    ask_user_bridge: Option<Arc<AskUserBridge>>,
    progress_tx: Option<ToolProgressSender>,
    prompt_store: Option<Arc<crate::prompts::PromptStore>>,
    pub session_id: Option<String>,
    /// Session policy propagated to subagents via delegation.
    /// Set by the parent engine; applied to subagent engines after spawn.
    pub(crate) session_policy: Option<super::session_policy::SessionPolicy>,
    /// The session's kind of work, carried to `Task` children (set by
    /// `SessionSpec::apply`).
    pub(crate) parent_work: Option<super::session_spec::Work>,
    /// The session spec came from a delegated run.
    pub(crate) delegated_session: bool,
    /// The current turn answers a person directly.
    pub(crate) person_spoke: bool,
    /// Those words came from this Mac itself (`TurnSettings::at_this_mac`).
    pub(crate) at_this_mac: bool,
    /// The companion's turn is one the person asked her: she reaches apps
    /// as Ling does. Copied from `AgentEngine::companion_turn` when a turn
    /// enters its place (`turn_place::bind`), the one place it is set.
    pub(crate) companion_asked: bool,
    /// The words the person said aloud to start this turn, as heard — set only
    /// on a spoken turn (`TurnSettings::heard`). What `answer_prompt` weighs
    /// is these, never the model's rendering of them.
    pub(crate) heard_aloud: Option<String>,
    /// The running turn is a look beside a live talk, and this is its talk
    /// (`TurnSettings::look`): what its memory writes read at a practice
    /// place (`memory_mcp`). Set with the turn's settings, put back with them.
    pub(crate) look: Option<crate::engine::look::Look>,
    /// The turn's ceiling, carried to `Task` children (set by
    /// `SessionSpec::apply`).
    pub(crate) parent_ceiling: Option<super::permission::PermissionMode>,
    pub(crate) parent_read_origin: super::permission::ReadOrigin,
    /// Effective tool set of the loop dispatching the current call.
    pub(crate) parent_allowed_tools: Option<std::collections::HashSet<String>>,
    /// Parent engine's path-mode grants, propagated to subagents via delegation.
    /// Mirrors `engine.session_permissions.path_modes` and is re-synced by the
    /// caller before each tool dispatch. Subagents inherit these so skill-
    /// granted paths (e.g. `~/.linggen`) don't require re-prompting inside a
    /// delegated run.
    pub(crate) parent_path_modes: Vec<super::permission::PathMode>,
    /// Parent engine's `interactive` flag. Propagated to subagents so that a
    /// non-interactive parent (mission, proxy consumer) yields a non-interactive
    /// child — prompts in unattended runs deadlock.
    pub(crate) parent_interactive: bool,
    /// When the last AskUser was answered in this session. The user-voice
    /// merge guard (memory_tool) unlocks writes that replace `from=user`
    /// rows for a short window after an answered AskUser — the ask→resolve
    /// flow the merge law prescribes. Arc-shared across clones so subagent
    /// asks count too.
    pub(crate) last_ask_user: Arc<std::sync::Mutex<Option<std::time::Instant>>>,
    /// Browser bridge hub for the browser tools (`browser_open`, `browser_read`, `browser_act`). Wired by the server;
    /// `None` in CLI/eval contexts, where browser control is unavailable.
    pub(crate) browser_bridge: Option<Arc<dyn crate::engine::tools::browser_tool::BrowserBridge>>,
    /// The active skill's name and folder, set on activation. Tools that
    /// write a skill's own files (pictures) resolve the folder here and
    /// build the `/apps/<name>/...` URL the web UI and phone can load.
    pub(crate) active_skill: crate::engine::turn_place::Held<(String, PathBuf)>,
    /// The place the running turn stands in (`turn_place`), set when it
    /// enters and cleared when it leaves; a delegated run gets its parent's.
    pub(crate) turn_place: crate::engine::turn_place::Held<crate::engine::turn_place::TurnPlace>,
    /// The running turn is Ling's in the owner's own talk at an app, with her
    /// own tools beside the app's (`PlaceTools::WithHers`): her searches read
    /// what they read at home. Set with the place, cleared with it.
    pub(crate) whole_memory: bool,
    /// The running turn's Steer (`engine/steer.rs`), wired by the server for
    /// a person's turn: a foreground Bash moves to the background on it.
    pub(crate) steer: Option<Arc<crate::engine::steer::SteerSignal>>,
    /// Set when the call running on a blocking thread is dropped (its turn
    /// stopped): every file walk looks at it at each entry and ends
    /// (`filter_read_walk`, the one place every walk passes). Without it a
    /// stopped Glob or Grep went on walking in the background.
    walk_stopped: Option<Arc<std::sync::atomic::AtomicBool>>,
}

/// Raises the walk's stop flag when the call that waits on it is dropped.
struct StopWalkOnDrop(Arc<std::sync::atomic::AtomicBool>);

impl Drop for StopWalkOnDrop {
    fn drop(&mut self) {
        self.0.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

impl Tools {
    pub fn new(root: PathBuf) -> Result<Self> {
        let cwd_by_session = Arc::new(std::sync::Mutex::new(std::collections::HashMap::new()));
        Ok(Self {
            root,
            catalogue: None,
            read_filter: None,
            walk_stopped: None,
            cwd_by_session,
            seen_files: Default::default(),
            manager: None,
            agent_id: None,
            delegation_depth: 0,
            max_delegation_depth: 2,
            run_id: None,
            ask_user_bridge: None,
            progress_tx: None,
            prompt_store: None,
            session_id: None,
            session_policy: None,
            parent_work: None,
            delegated_session: false,
            person_spoke: false,
            at_this_mac: false,
            companion_asked: false,
            heard_aloud: None,
            look: None,
            parent_ceiling: None,
            parent_read_origin: Default::default(),
            parent_allowed_tools: None,
            parent_path_modes: Vec::new(),
            parent_interactive: true,
            last_ask_user: Arc::new(std::sync::Mutex::new(None)),
            browser_bridge: None,
            active_skill: Default::default(),
            turn_place: Default::default(),
            whole_memory: false,
            steer: None,
        })
    }

    /// True when an AskUser was answered within `window` — the unlock
    /// signal for the user-voice merge guard.
    pub(crate) fn ask_user_recently(&self, window: Duration) -> bool {
        self.last_ask_user
            .lock()
            .ok()
            .and_then(|g| *g)
            .is_some_and(|t| t.elapsed() <= window)
    }

    pub fn set_context(&mut self, manager: Arc<AgentManager>, agent_id: String) {
        self.manager = Some(manager);
        self.agent_id = Some(agent_id);
    }

    pub fn set_delegation_depth(&mut self, depth: usize) {
        self.delegation_depth = depth;
    }

    pub fn set_max_delegation_depth(&mut self, max_depth: usize) {
        self.max_delegation_depth = max_depth;
    }

    /// Whether this turn answers a person's own words here: not a delegate's
    /// run, nor a turn the engine or an agent started.
    pub(crate) fn answers_a_person(&self) -> bool {
        self.person_spoke && !self.delegated_session && self.delegation_depth == 0
    }

    /// Whether this is Ling's own run in a talk of the person this Mac is
    /// signed in as: typed, spoken, or beside a live talk; no delegate's run.
    pub(crate) fn in_the_owners_talk(&self) -> bool {
        !self.is_companion() && !self.delegated_session && self.delegation_depth == 0 && self.host_is_theirs()
    }

    pub fn delegation_depth(&self) -> usize {
        self.delegation_depth
    }

    /// Who owns the background tasks this caller starts: the session's own
    /// agent by name, so they outlive its turn; a subagent by its run.
    pub(crate) fn task_owner(&self) -> Option<&str> {
        if self.delegation_depth > 0 {
            self.run_id.as_deref()
        } else {
            self.agent_id.as_deref()
        }
    }

    pub fn max_delegation_depth(&self) -> usize {
        self.max_delegation_depth
    }

    pub fn set_run_id(&mut self, run_id: Option<String>) {
        self.run_id = run_id;
    }

    pub fn set_ask_user_bridge(&mut self, bridge: Arc<AskUserBridge>) {
        self.ask_user_bridge = Some(bridge);
    }

    pub fn set_browser_bridge(
        &mut self,
        hub: Arc<dyn crate::engine::tools::browser_tool::BrowserBridge>,
    ) {
        self.browser_bridge = Some(hub);
    }

    pub fn set_progress_tx(&mut self, tx: ToolProgressSender) {
        self.progress_tx = Some(tx);
    }

    pub fn set_prompt_store(&mut self, store: Arc<crate::prompts::PromptStore>) {
        self.prompt_store = Some(store);
    }

    pub fn set_session_id(&mut self, session_id: Option<String>) {
        self.session_id = session_id;
    }

    pub fn set_steer(&mut self, steer: Option<Arc<crate::engine::steer::SteerSignal>>) {
        self.steer = steer;
    }

    /// A steer no step has taken in yet, for this top-level turn only: a
    /// subagent's own work never hands off on its parent's Steer.
    pub(crate) fn steer_pending(&self) -> bool {
        self.delegation_depth == 0 && self.steer.as_ref().is_some_and(|s| s.pending())
    }

    pub(crate) fn active_skill(&self) -> Option<&(String, PathBuf)> {
        self.active_skill.as_ref()
    }

    /// Render a prompt template with fallback.
    pub fn prompt(&self, key: &str, vars: &[(&str, &str)]) -> String {
        match &self.prompt_store {
            Some(store) => store.render_or_fallback(key, vars),
            None => format!("[missing prompt: {}]", key),
        }
    }

    pub fn ask_user_bridge(&self) -> Option<&Arc<AskUserBridge>> {
        self.ask_user_bridge.as_ref()
    }

    /// Draw one picture into the active skill's `data/pictures/` and answer
    /// with its URL. When the lane is not installed yet the install starts
    /// in the background and the reply says so in one line — a first call
    /// never blocks for a 5 GB download.
    pub fn get_manager(&self) -> Option<Arc<AgentManager>> {
        self.manager.clone()
    }

    /// The calling agent's id (the sender, for `agent_chat`).
    pub fn agent_id(&self) -> Option<&str> {
        self.agent_id.as_deref()
    }

    /// Whether the calling agent is the companion (Yinyue).
    pub(crate) fn is_companion(&self) -> bool {
        self.agent_id() == Some(crate::engine::agent::COMPANION_AGENT_ID)
    }

    /// The workspace root: where a session with no folder of its own works.
    pub(crate) fn root(&self) -> &std::path::Path {
        &self.root
    }

    /// Update the workspace root (e.g. when the agent enters a new git project).
    /// This makes Read/Write/Edit/Glob/Grep resolve relative paths from the new root.
    pub fn set_workspace_root(&mut self, new_root: PathBuf) {
        self.root = new_root;
    }

    /// What a skill tool's command is told about where it runs, as env:
    /// `LINGGEN_SESSION_ID`, and `LINGGEN_USER_TURNS` — how many messages the
    /// person has sent in this session, the one being answered included. A
    /// script that keeps count of the person's turns (a game paying a tale
    /// by turns played) takes the number from here instead of trusting the
    /// model to report each one. `LINGGEN_USER_WORDS` — only for a skill
    /// that declares the `user_words` sense (`senses`, the owning skill's) —
    /// the person's last few messages as they typed them, a JSON array of
    /// strings, newest last (hidden rows and tool observations left out, each
    /// cut at 500 characters), so a script that keeps a quote can check it was
    /// really said instead of trusting the model's copy. And
    /// `LINGGEN_RESTRICTED` — the well-known services this machine cannot
    /// reach (`youtube,google`; empty when all answer; see `reach`). Names no
    /// app. `LINGGEN_LANGUAGE` is not here: every skill command gets it at
    /// spawn (`SkillToolDef::execute`), session or not.
    pub fn tool_env(&self, senses: &[String]) -> Vec<(String, String)> {
        let restricted = crate::reach::tool_env();
        let Some(sid) = &self.session_id else {
            return restricted.into_iter().collect();
        };
        let mut env = vec![("LINGGEN_SESSION_ID".to_string(), sid.clone())];
        env.extend(restricted);
        if let Some(manager) = self.get_manager() {
            if let Ok(history) = manager.global_sessions.get_chat_history(sid) {
                let turns = history.iter().filter(|m| said_by_person(m)).count();
                env.push(("LINGGEN_USER_TURNS".to_string(), turns.to_string()));
                if senses.iter().any(|s| s == crate::senses::USER_WORDS) {
                    env.push(("LINGGEN_USER_WORDS".to_string(), user_words(&history)));
                }
            }
        }
        env
    }

    /// The values the running turn's place is bound to, for a tool of
    /// `skill` — only when the place is that skill's: a session's params are
    /// its own skill's declarations, never another skill's.
    pub fn session_params_for(
        &self,
        skill: Option<&str>,
    ) -> crate::engine::skill::params::SessionParams {
        let place = self.place();
        match skill {
            Some(name) if place.skill.as_deref() == Some(name) => place.params,
            _ => Default::default(),
        }
    }

    /// Whether this run's use reaches app `app`'s data now, and the reach
    /// that says so: whose use it is comes from the run's policy
    /// (`session_policy::reach_app_under`; none: this Mac's own). Every way a
    /// turn takes an app up, starts it, calls its actions or runs its
    /// commands asks here.
    pub fn reach_app(&self, app: &str) -> Option<crate::account::data::AppReach> {
        crate::engine::session_policy::reach_app_under(self.session_policy.as_ref(), app)
    }

    /// The account whose data this run carries (`session_policy::account_under`).
    pub fn data_account(&self) -> Option<crate::account::data::DataAccount> {
        crate::engine::session_policy::account_under(self.session_policy.as_ref())
    }

    /// Whose kept days this run may read back (`session_policy::days_under`).
    /// None for work another agent handed over, unless the person spoke in it,
    /// and none for a `Task` child: a person's talk with Ling is not a brief's
    /// to read.
    pub fn days_of(&self) -> Option<Option<String>> {
        let handed = self.delegated_session && !self.person_spoke;
        if handed || self.delegation_depth() > 0 {
            return None;
        }
        crate::engine::session_policy::days_under(self.session_policy.as_ref())
    }

    /// Whether this turn may reach this Mac's host — its tools and its own
    /// readings (`session_policy::host_is_theirs`).
    pub fn host_is_theirs(&self) -> bool {
        crate::engine::session_policy::host_is_theirs(self.session_policy.as_ref())
    }

    /// Where a call stands: the running turn's place, else — a call no turn
    /// made — the session's own (`TurnPlace::of_session`).
    pub fn place(&self) -> crate::engine::turn_place::TurnPlace {
        if let Some(place) = &*self.turn_place {
            return place.clone();
        }
        let meta = match (&self.session_id, self.get_manager()) {
            (Some(sid), Some(manager)) => manager.global_sessions.get_session_meta(sid).ok().flatten(),
            _ => None,
        };
        crate::engine::turn_place::TurnPlace::of_session(meta.as_ref())
    }

    pub fn cwd(&self) -> PathBuf {
        let map = self.cwd_by_session.lock_ok();
        if let Some(sid) = &self.session_id {
            map.get(sid).cloned().unwrap_or_else(|| self.root.clone())
        } else {
            self.root.clone()
        }
    }

    /// Seed the per-session cwd if not already set. Used when a session-bound
    /// skill activates — the skill's permission grant usually targets a
    /// specific path (e.g. ~/.linggen), and aligning session_cwd with that
    /// path lets Bash permission checks resolve to the granted mode.
    /// Callers should pass an absolute, expanded path.
    pub fn seed_session_cwd_if_unset(&self, path: PathBuf) {
        let Some(sid) = &self.session_id else { return };
        let mut map = self.cwd_by_session.lock_ok();
        map.entry(sid.clone()).or_insert(path);
    }

    /// Set this session's folder (`None`: forget it, so it is `root` again)
    /// and return the one it replaced — a place other than the session's
    /// own works in its own folder for its turn.
    pub(crate) fn replace_session_cwd(&self, path: Option<PathBuf>) -> Option<PathBuf> {
        let sid = self.session_id.as_ref()?;
        let mut map = self.cwd_by_session.lock_ok();
        match path {
            Some(p) => map.insert(sid.clone(), p),
            None => map.remove(sid),
        }
    }

    /// The running turn stands in a place other than the session's own.
    pub(crate) fn in_foreign_place(&self) -> bool {
        self.turn_place.as_ref().is_some_and(|p| !p.own)
    }

    // ── Execute dispatcher ──────────────────────────────────────────────

    /// Run a tool call by looking up the tool in the [`builtin`] registry
    /// and dispatching to its `execute` impl. Unknown tool names fall
    /// through to `ToolRegistry::execute`, which handles capability tools
    /// and skill tools.
    /// Run a synchronous, CPU-bound or filesystem-blocking closure on the
    /// blocking pool. The closure receives a clone of `Tools` so it can call
    /// `*_inner` methods that take `&self`. `label` is used in the panic
    /// error message.
    pub(super) async fn run_blocking<F, T>(&self, label: &'static str, f: F) -> Result<T>
    where
        F: FnOnce(Tools) -> Result<T> + Send + 'static,
        T: Send + 'static,
    {
        let mut tools = self.clone();
        let stopped = Arc::new(std::sync::atomic::AtomicBool::new(false));
        tools.walk_stopped = Some(stopped.clone());
        // Dropped with this future (a stopped turn): the walk ends too.
        let _stop_walk = StopWalkOnDrop(stopped);
        tokio::task::spawn_blocking(move || f(tools))
            .await
            .map_err(|e| anyhow::anyhow!("{label} panic: {e}"))?
    }

    pub(super) fn permits_read(&self, path: &Path) -> bool {
        self.read_filter.as_ref().is_none_or(|filter| filter(path))
    }

    /// Every file walk passes here: what this session may read, and an end
    /// as soon as the call is stopped (`walk_stopped`) — a pruned entry is
    /// not descended, so a stopped walk finishes at once.
    pub(super) fn filter_read_walk(&self, walker: &mut ignore::WalkBuilder) {
        let filter = self.read_filter.clone();
        let stopped = self.walk_stopped.clone();
        if filter.is_none() && stopped.is_none() {
            return;
        }
        walker.filter_entry(move |entry| {
            let live = stopped
                .as_ref()
                .is_none_or(|s| !s.load(std::sync::atomic::Ordering::Relaxed));
            live && filter.as_ref().is_none_or(|f| f(entry.path()))
        });
    }

    pub async fn execute(&self, mut call: ToolCall) -> Result<ToolResult> {
        call.args = normalize_tool_args(&call.tool, call.args);
        debug!(
            "Executing tool: {} args={}",
            call.tool,
            summarize_tool_args(&call.tool, &call.args)
        );
        if let Some(tool) = builtin::lookup(&call.tool) {
            return tool.execute(self, call).await;
        }
        // A tool from a configured MCP server. Discovered at runtime, so it
        // is not in the static registry — it is routed by its qualified
        // `mcp__<server>__<tool>` name instead. Memory calls pick up the
        // session state only the host holds on the way out; see `memory_mcp`.
        if crate::mcp_client::is_mcp_tool(&call.tool) {
            let args =
                memory_mcp::augment(self, &call.tool, std::mem::take(&mut call.args)).await?;
            let out = crate::mcp_client::registry().call(&call.tool, args).await?;
            return Ok(ToolResult::Success(out));
        }
        anyhow::bail!("unknown tool: {}", call.tool)
    }

    /// AskUser is async-native — it uses tokio oneshot + timeout + Mutex
    /// internally and was previously bridged through `block_on_async`.
    pub(super) async fn ask_user(&self, args: serde_json::Value) -> Result<ToolResult> {
        let args: AskUserArgs = serde_json::from_value(args)
            .map_err(|e| anyhow::anyhow!("invalid args for AskUser: {}", e))?;

        // Validate question count.
        if args.questions.is_empty() || args.questions.len() > 4 {
            anyhow::bail!(
                "AskUser requires 1-4 questions, got {}",
                args.questions.len()
            );
        }
        for (i, q) in args.questions.iter().enumerate() {
            if q.options.len() < 2 || q.options.len() > 6 {
                anyhow::bail!(
                    "AskUser question {} requires 2-6 options, got {}",
                    i,
                    q.options.len()
                );
            }
        }

        // Subagents are now allowed to call AskUser as long as the caller
        // wired an `ask_user_bridge` (the parent's bridge is propagated via
        // `run_delegation` so the subagent shares the same
        // pending_ask_user map + events_tx). The `AskUser` event carries
        // the emitting `agent_id`; the UI routes the widget to the right
        // surface (main chat for depth-0, SubagentPane for depth>0) based
        // on that. The 5-minute timeout below covers the previous
        // "subagent hangs waiting for an answer" concern.
        let bridge = match &self.ask_user_bridge {
            Some(b) => Arc::clone(b),
            None => {
                tracing::warn!(
                    "AskUser called with no bridge wired (agent={:?}, session={:?}) — returning CLI-blocked",
                    self.agent_id,
                    self.session_id
                );
                return Ok(ToolResult::Success(
                    self.prompt(crate::prompts::keys::ASKUSER_CLI_BLOCKED, &[]),
                ));
            }
        };

        let question_id = uuid::Uuid::new_v4().to_string();
        let agent_id = self.agent_id.clone().unwrap_or_default();
        let questions_clone = args.questions.clone();

        // Register before publishing so an immediate response cannot race registration.
        let (tx, rx) = tokio::sync::oneshot::channel();
        bridge.pending.lock().await.insert(
            question_id.clone(),
            PendingAskUser {
                agent_id: agent_id.clone(),
                questions: questions_clone,
                sender: tx,
                session_id: bridge.session_id.clone(),
                run_id: self.run_id.clone(),
                call: None,
                caller_request: None,
            },
        );
        let _ = bridge
            .events_tx
            .send(crate::engine::events::ServerEvent::AskUser {
                agent_id,
                question_id: question_id.clone(),
                questions: args.questions,
                session_id: bridge.session_id.clone(),
            });

        // Wait up to 5 minutes for a response.
        let response = tokio::time::timeout(Duration::from_secs(300), rx).await;

        // Cleanup: remove from pending map regardless of outcome.
        bridge.pending.lock().await.remove(&question_id);

        match response {
            Ok(Ok(answers)) => {
                if let Ok(mut g) = self.last_ask_user.lock() {
                    *g = Some(std::time::Instant::now());
                }
                Ok(ToolResult::AskUserResponse { answers })
            }
            Ok(Err(_)) => Ok(ToolResult::Success(
                self.prompt(crate::prompts::keys::ASKUSER_CANCELLED, &[]),
            )),
            Err(_) => Ok(ToolResult::Success(
                self.prompt(crate::prompts::keys::ASKUSER_TIMEOUT, &[]),
            )),
        }
    }
}

/// How many of the person's recent messages `LINGGEN_USER_WORDS` carries, and
/// how long each may be.
const USER_WORDS_KEEP: usize = 8;
const USER_WORDS_CHARS: usize = 500;

/// A row the person said: from "user", and neither a tool observation nor
/// a hidden row (a page's report, a nudge) nor empty. `LINGGEN_USER_TURNS`
/// counts these and `LINGGEN_USER_WORDS` quotes them.
fn said_by_person(m: &crate::state_fs::sessions::ChatMsg) -> bool {
    m.author().is_person()
        && !m.is_observation
        && !m.content.contains("[HIDDEN]")
        && !m.content.trim().is_empty()
}

/// The person's last messages as they typed them, a JSON array, newest last.
fn user_words(history: &[crate::state_fs::sessions::ChatMsg]) -> String {
    let said: Vec<String> = history
        .iter()
        .filter(|m| said_by_person(m))
        .map(|m| m.content.chars().take(USER_WORDS_CHARS).collect())
        .collect();
    let recent = &said[said.len().saturating_sub(USER_WORDS_KEEP)..];
    serde_json::to_string(recent).unwrap_or_else(|_| "[]".to_string())
}

#[cfg(test)]
mod tests {
    /// A stopped turn drops the call waiting on its blocking thread; the
    /// walk on that thread sees it and ends instead of going on in the
    /// background (a stopped Glob over a folder of repos kept the engine
    /// busy long after "stopped" was shown).
    #[tokio::test]
    async fn a_dropped_call_ends_its_file_walk() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["a.txt", "b.txt", "c.txt"] {
            std::fs::write(dir.path().join(name), "x").unwrap();
        }
        let tools = Tools::new(dir.path().to_path_buf()).unwrap();
        let (go_tx, go_rx) = std::sync::mpsc::channel::<()>();
        let (found_tx, found_rx) = std::sync::mpsc::channel::<usize>();
        let root = dir.path().to_path_buf();
        let call = tools.run_blocking("walk", move |tools| {
            // Waits until the call has been dropped, then walks.
            go_rx.recv().ok();
            let mut walker = ignore::WalkBuilder::new(&root);
            tools.filter_read_walk(&mut walker);
            let files = walker
                .build()
                .flatten()
                .filter(|e| e.file_type().is_some_and(|t| t.is_file()))
                .count();
            found_tx.send(files).ok();
            Ok(())
        });
        // Start the call, then stop it as a stopped turn does: drop it.
        let started = tokio::time::timeout(Duration::from_millis(50), call).await;
        assert!(started.is_err(), "the call waits for the signal");
        go_tx.send(()).unwrap();
        let files = found_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(files, 0, "a stopped walk reads nothing more");
    }

    use super::*;

    #[test]
    fn user_words_keeps_what_the_person_typed_newest_last() {
        let msg = |from: &str, content: &str, obs: bool| crate::state_fs::sessions::ChatMsg {
            run_id: None,
            via: None,
            via_note: None,
            agent_id: "a".into(),
            from_id: from.into(),
            to_id: "a".into(),
            content: content.into(),
            timestamp: 0,
            is_observation: obs,
            client_id: None,
            failed: false,
            images: Vec::new(),
            place: None,
            heard: false,
            side: None,
            offers: Vec::new(),
            card: None,
        };
        let mut history = vec![
            msg("user", "[HIDDEN] [scene] opened", false),
            msg("user", "hello", false),
            msg("a", "hi there", false),
            msg("user", "tool output", true),
        ];
        for i in 0..USER_WORDS_KEEP {
            history.push(msg("user", &format!("line {i}"), false));
        }
        let words: Vec<String> = serde_json::from_str(&user_words(&history)).unwrap();
        assert_eq!(words.len(), USER_WORDS_KEEP);
        assert_eq!(
            words.last().unwrap(),
            &format!("line {}", USER_WORDS_KEEP - 1)
        );
        assert!(!words
            .iter()
            .any(|w| w.contains("HIDDEN") || w == "hello" || w == "tool output"));
        let long = vec![msg("user", &"字".repeat(900), false)];
        let cut: Vec<String> = serde_json::from_str(&user_words(&long)).unwrap();
        assert_eq!(cut[0].chars().count(), USER_WORDS_CHARS);
    }

    /// `LINGGEN_USER_TURNS` counts what the person said, as `user_words`
    /// reads it: no tool observations, no hidden rows.
    #[test]
    fn user_turns_count_only_what_the_person_said() {
        let dir = tempfile::tempdir().unwrap();
        let (mut manager, _events) = crate::engine::agent::AgentManager::new(
            crate::config::Config::default(),
            None,
            Arc::new(crate::engine::test_registries::Empty),
            Arc::new(crate::engine::test_registries::Empty),
            Arc::new(crate::engine::test_registries::Empty),
            crate::engine::InterfaceMode::Web,
        );
        Arc::get_mut(&mut manager).expect("a fresh manager").global_sessions =
            crate::state_fs::SessionStore::leaked(dir.path().join("sessions"));
        let row = |from: &str, content: &str, obs: bool| crate::state_fs::sessions::ChatMsg {
            run_id: None,
            via: None,
            via_note: None,
            agent_id: "ling".into(),
            from_id: from.into(),
            to_id: "ling".into(),
            content: content.into(),
            timestamp: 0,
            is_observation: obs,
            client_id: None,
            failed: false,
            images: Vec::new(),
            place: None,
            heard: false,
            side: None,
            offers: Vec::new(),
            card: None,
        };
        for msg in [
            row("user", "hello", false),
            row("ling", "hi", false),
            row("user", "Tool Read: ok", true),
            row("user", "[HIDDEN] [scene] opened", false),
            row("user", "again", false),
        ] {
            manager.global_sessions.add_chat_message("s", &msg).unwrap();
        }
        let mut tools = Tools::new(dir.path().to_path_buf()).unwrap();
        tools.set_context(manager, "ling".into());
        tools.set_session_id(Some("s".into()));
        let env = tools.tool_env(&[]);
        let turns = env.iter().find(|(k, _)| k == "LINGGEN_USER_TURNS").map(|(_, v)| v.as_str());
        assert_eq!(turns, Some("2"));
    }

    #[test]
    fn cap_stream_passes_short_output_through() {
        let s = "all of it\n";
        assert_eq!(cap_stream(s, 1024), s);
        // Exactly at the budget is still whole.
        let exact = "x".repeat(64);
        assert_eq!(cap_stream(&exact, 64), exact);
    }

    #[test]
    fn cap_stream_keeps_head_and_tail_and_names_the_gap() {
        let s = format!("HEAD{}TAIL", "x".repeat(2000));
        let out = cap_stream(&s, 300);
        assert!(out.starts_with("HEAD"), "head survives");
        assert!(out.ends_with("TAIL"), "tail survives");
        assert!(out.contains("bytes omitted"), "the gap is named");
        assert!(out.contains(&format!("output was {} bytes", s.len())));
        // Payload stays within budget; only the marker line is extra.
        assert!(out.len() < 300 + 200);
    }

    #[test]
    fn cap_stream_cuts_on_char_boundaries() {
        // Every char is three bytes, so a byte-indexed cut lands mid-char.
        let s = "日".repeat(1000);
        let out = cap_stream(&s, 100);
        assert!(out.contains("bytes omitted"));
        assert!(out.starts_with('日') && out.ends_with('日'));
    }
}
