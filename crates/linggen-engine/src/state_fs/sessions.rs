use crate::util::default_true;
use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::sync::Mutex;

/// Flat-file session and chat message store.
///
/// Directory layout:
/// ```text
/// <project>/.linggen/sessions/
///   <session_id>/
///     session.yaml      # SessionMeta
///     messages.jsonl     # one ChatMsg per line, append-only
/// ```
pub struct SessionStore {
    sessions_dir: PathBuf,
    append_lock: Mutex<()>,
    meta_lock: Mutex<()>,
    /// Held while a session's usage ledger is written and while the session
    /// is removed (`session_usage.rs`).
    pub(super) usage_lock: Mutex<()>,
    /// How many times each session's history was rewritten in place (a
    /// compaction, a clear) through this store. A member's cached thread
    /// from before a rewrite is stale (`chat::thread`).
    rewrites: Mutex<std::collections::HashMap<String, u64>>,
    /// The place of each session's running turn, kept beside its turn lock.
    pub running_places: super::running_places::RunningPlaces,
}

fn default_creator() -> String {
    "user".to_string()
}

/// The files the 2.5.1 Claude host kept in a session's folder besides its
/// conversation: the one list ([`SessionStore::forget_old_claude_files`]).
const OLD_CLAUDE_FILES: &[&str] = &[
    "claude.json",
    "claude-subagents.json",
    "claude-usage.json",
    "claude-capabilities.json",
    "claude-auto-ok",
    "claude-trust-declined.json",
];

/// Who runs a session's turns. Every session Linggen makes is `Linggen`.
/// `ClaudeAgentSdk` is a session the Claude Agent SDK hosted up to 2.5.1:
/// that runtime is gone, so such a session is a read-only record — it opens,
/// renames, clears and deletes, takes no turn, and offers to continue in a
/// new Linggen session (`doc/session.md` § Old Claude sessions). The
/// one check every native turn passes is `refuse_foreign_runtime`
/// (`engine/agent/mod.rs`); the doors before it refuse early with a reason.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "test-support"), derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "snake_case")]
pub enum SessionRuntime {
    #[default]
    Linggen,
    ClaudeAgentSdk,
}

impl SessionRuntime {
    /// Private: whether a session is an old Claude one is asked of
    /// [`SessionMeta::is_old_claude`], the one place that decides it.
    fn is_linggen(&self) -> bool {
        *self == Self::Linggen
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "test-support"), derive(ts_rs::TS), ts(export))]
pub struct SessionMeta {
    pub id: String,
    #[serde(default, skip_serializing_if = "SessionRuntime::is_linggen")]
    pub runtime: SessionRuntime,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_session_id: Option<String>,
    pub title: String,
    pub created_at: u64,
    /// Last-activity timestamp (mtime of the session's messages.jsonl),
    /// derived at list time — never persisted to session.yaml.
    #[serde(skip)]
    pub updated_at: u64,
    /// When set, this skill is bound to the session and activated on every message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skill: Option<String>,
    /// Who created this session: "user", "skill", "mission", "agent"
    #[serde(default = "default_creator")]
    pub creator: String,
    /// The agents at this session's table, the lead (the one whose tools
    /// an ordinary session uses) first. Each keeps its own model override.
    /// See `doc/session.md`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub agents: Vec<SessionMember>,
    /// What a session recorded before `agents` existed — read once, moved
    /// into `agents` ([`SessionMeta::migrate_members`]), never written.
    #[serde(flatten, skip_serializing)]
    #[cfg_attr(any(test, feature = "test-support"), ts(skip))]
    pub legacy: LegacyMember,
    /// The folder the agent works in. Never empty: set when the session is
    /// made, moved by a `cd`; a session.yaml written without one gets it when
    /// read ([`SessionMeta::settle_cwd`]) and keeps it from its next write.
    #[serde(default)]
    pub cwd: String,
    /// The last git repo `cwd` was in, also from a subdirectory. Sticky: a
    /// move to a folder in no repo keeps it ([`SessionMeta::set_cwd`]); None
    /// only while the session has never been in a repo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// The repo's name — last segment of `project` (e.g. "linggen").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_name: Option<String>,
    /// Originating mission ID (when creator is "mission").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mission_id: Option<String>,
    /// User ID of the session creator (owner or consumer's linggen.dev user_id).
    /// Used to isolate sessions by user in proxy rooms.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        alias = "consumer_user_id"
    )]
    pub user_id: Option<String>,
    /// The account this Mac's own use stood as when the session was made
    /// (`account::data::named_account`): none for the home account, as on
    /// every session kept before it was written. Stamped once, by the store,
    /// as the session is made ([`SessionStore::add_session`]), and never
    /// changed. Whose a session is — this and `user_id` read together — is
    /// decided in one place, `server::day_session::may_enter`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "test-support"), ts(skip))]
    pub mac_account: Option<crate::account::data::DataAccount>,
    /// Per-session override of the auto-compaction trigger fraction of
    /// `context_window_tokens`. None = the engine default, the window less a
    /// headroom (`engine::compaction::trigger_tokens`). Set via
    /// POST /api/chat/compact_config; persisted so it survives engine restart.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compact_threshold: Option<f32>,
    /// Per-session hint passed to the summarization model on every auto-compact
    /// pass. None = no hint. Set via the same endpoint as `compact_threshold`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compact_focus: Option<String>,
    /// True once the session title has been "locked" — either auto-derived
    /// from user input crossing the threshold OR explicitly set by the
    /// user via the rename UI. When true, the auto-rename routine stays
    /// silent.
    ///
    /// Defaults to **true** for legacy sessions (missing field in the YAML
    /// on disk → deserialized as true), so the rollout doesn't retro-
    /// rename anything created before this feature shipped. Only fresh
    /// user-creator sessions explicitly set `title_locked: false` at
    /// creation to opt into the auto-rename pool. Skill / mission
    /// sessions also create with `true` because their titles are
    /// canonical (skill name / mission name) and shouldn't be rewritten.
    #[serde(default = "default_true")]
    pub title_locked: bool,
    /// Tools no member of this session is offered or may call — a tool's
    /// name or a whole MCP server (`mcp__memory`). Set when the session is
    /// made (`POST /api/sessions`): a scratch session that must not write
    /// the real memory store withholds the memory server.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub withheld_tools: Vec<String>,
    /// Whether a failed model call may be answered by another model. None:
    /// the usual — it may (see `routing.model_fallback`). `false`: the run
    /// fails on the model the session asked for, naming it and the
    /// provider's reason. Sessions made through the delegation front door
    /// (`agent_run`) start with `false`; the model picker's switch sets it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_fallback: Option<bool>,
    /// How much this conversation thinks, for every member and whatever
    /// model answers: a value the model offers (`ModelManager::effort_choices`).
    /// None: inherit the chat default (`[uses] chat_effort`). Kept even when
    /// a later model lacks the value; that call goes to the provider's default
    /// (`provider::models::effort`, the one resolver).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// The mode of a talk last opened here (`realtime` or `cascade`): a
    /// switch on the talk bar sticks for the session. None: the session's
    /// default. Written and read only by `server::live_talk::mode`, the one
    /// place that knows the modes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "test-support"), ts(optional))]
    pub talk_mode: Option<String>,
    /// The values this session is bound to — the bound skill's declared
    /// session parameters (`session-params`), set once when the session is
    /// made (`POST /api/sessions` `params`) and checked against the
    /// declaration then. Empty: the skill as it runs unbound. See
    /// `doc/skill-spec.md` § Session parameters.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub params: std::collections::BTreeMap<String, String>,
}

/// The values one session is bound to, by declared name
/// ([`SessionMeta::params`]). `engine::skill::params` re-exports it.
pub type SessionParams = std::collections::BTreeMap<String, String>;

/// One agent at a session's table.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "test-support"), derive(ts_rs::TS), ts(export))]
pub struct SessionMember {
    pub id: String,
    /// This member's model in this session. None: the agent's own chain
    /// (agent config, routing default; the companion's `pet.model`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

impl SessionMember {
    pub fn new(id: &str) -> Self {
        Self {
            id: id.to_string(),
            model: None,
        }
    }
}

/// The one agent and model a session pinned before it had members.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct LegacyMember {
    #[serde(default)]
    pub agent_id: Option<String>,
    #[serde(default)]
    pub model_id: Option<String>,
}

impl SessionMeta {
    /// Whether this is a Claude session from 2.5.1 or before: a read-only
    /// record this engine takes no turn in. The one place that decides it —
    /// every door, the preset, restart and the heralds ask here
    /// (`old_claude_lock_tests`); the page asks `ui/src/lib/oldClaude.mts`.
    pub fn is_old_claude(&self) -> bool {
        !self.runtime.is_linggen()
    }

    /// Give a session with no folder its own: its project, else where a
    /// session like it starts — a skill's in the skill's folder, any other
    /// in the default workspace. True when it had none.
    pub fn settle_cwd(&mut self) -> bool {
        if !self.cwd.trim().is_empty() {
            return false;
        }
        self.cwd = self
            .project
            .clone()
            .filter(|p| !p.trim().is_empty())
            .unwrap_or_else(|| fallback_cwd(self.skill.as_deref()));
        true
    }

    /// Move the session to the folder `cwd`. Its project follows into the
    /// git repo the folder is in ([`project_of`]); a folder in no repo keeps
    /// the project it had, so a shell bouncing out of the repo keeps it.
    pub fn set_cwd(&mut self, cwd: &str) {
        self.cwd = cwd.to_string();
        if let (Some(project), name) = project_of(cwd) {
            (self.project, self.project_name) = (Some(project), name);
        }
    }

    /// Give a session that has a folder but no project the repo its folder
    /// is in — sessions made before the project followed the folder.
    fn settle_project(&mut self) {
        if self.project.is_some() || self.cwd.trim().is_empty() {
            return;
        }
        (self.project, self.project_name) = project_of(&self.cwd);
    }

    /// Move what the session recorded before it had members into `agents`:
    /// its pinned agent and model become a one-member list; a session that
    /// pinned neither seats the agents that answered there (`answered`, in
    /// the order they first spoke). True when anything moved.
    pub fn migrate_members(&mut self, answered: impl FnOnce() -> Vec<String>) -> bool {
        if !self.agents.is_empty() {
            return false;
        }
        let legacy = std::mem::take(&mut self.legacy);
        if legacy.agent_id.is_none() && legacy.model_id.is_none() {
            self.agents = answered().iter().map(|id| SessionMember::new(id)).collect();
            return !self.agents.is_empty();
        }
        let id = legacy
            .agent_id
            .or_else(|| answered().into_iter().next())
            .unwrap_or_else(|| crate::agent_ids::LEAD_AGENT_ID.to_string());
        self.agents = vec![SessionMember {
            id,
            model: legacy.model_id,
        }];
        true
    }

    /// Keep the session's own effort; `None` returns it to the inherited choice.
    pub fn set_effort(&mut self, effort: Option<String>) {
        self.effort = effort;
    }

    /// Whether a failed model call may move to another model in this session.
    pub fn allows_model_fallback(&self) -> bool {
        self.model_fallback.unwrap_or(true)
    }

    /// The member `id`, if seated.
    pub fn member(&self, id: &str) -> Option<&SessionMember> {
        self.agents.iter().find(|m| m.id == id)
    }

    /// Keep `model` as member `id`'s model, seating it if it isn't yet.
    /// True when anything changed.
    pub fn set_member_model(&mut self, id: &str, model: Option<String>) -> bool {
        match self.agents.iter_mut().find(|m| m.id == id) {
            Some(m) if m.model == model => false,
            Some(m) => {
                m.model = model;
                true
            }
            None => {
                self.agents.push(SessionMember {
                    id: id.to_string(),
                    model,
                });
                true
            }
        }
    }
}

/// Where a session with no folder of its own works: a skill's in the
/// skill's folder, any other in the default workspace.
pub fn fallback_cwd(skill: Option<&str>) -> String {
    let dir = match skill.filter(|s| !s.trim().is_empty()) {
        Some(name) => crate::paths::global_skills_dir().join(name),
        None => crate::paths::default_workspace(),
    };
    crate::util::resolve_path(&dir)
        .to_string_lossy()
        .to_string()
}

/// The project a session working in `cwd` belongs to: the git repo the
/// folder is in, even from a subdirectory — its root and its name. None
/// outside any repo.
pub fn project_of(cwd: &str) -> (Option<String>, Option<String>) {
    let Some(root) = crate::project_root::find_git_root(std::path::Path::new(cwd)) else {
        return (None, None);
    };
    let name = root.file_name().map(|n| n.to_string_lossy().to_string());
    (Some(root.to_string_lossy().to_string()), name)
}

/// A session.yaml as read: its folder and project settled
/// ([`SessionMeta::settle_cwd`], [`SessionMeta::settle_project`]).
fn parse_meta(content: &str) -> Result<SessionMeta> {
    let mut meta: SessionMeta = serde_norway::from_str(content)?;
    meta.settle_cwd();
    meta.settle_project();
    Ok(meta)
}

/// A session as written: never without a folder.
fn meta_yaml(meta: &SessionMeta) -> Result<String> {
    if !meta.cwd.trim().is_empty() {
        return Ok(serde_norway::to_string(meta)?);
    }
    let mut settled = meta.clone();
    settled.settle_cwd();
    Ok(serde_norway::to_string(&settled)?)
}

/// `meta` as it is kept at `kept` (its `session.yaml`): the one place a
/// session is stamped with the account this Mac's own use stands as
/// (`SessionMeta::mac_account`). A new session is stamped now; a session
/// already kept keeps the stamp it has — none, for one kept before stamps —
/// whatever `meta` says, so writing a session again never moves it to
/// another account.
fn stamped(meta: &SessionMeta, kept: &std::path::Path) -> SessionMeta {
    let mut meta = meta.clone();
    meta.mac_account = match fs::read_to_string(kept) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            crate::account::data::named_account(&crate::account::data::this_mac())
        }
        Ok(text) => parse_meta(&text).ok().and_then(|kept| kept.mac_account),
        Err(_) => None,
    };
    meta
}

/// The agents that answered in `rows`, in the order they first spoke.
pub fn answering_agents(rows: &[ChatMsg]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for r in rows {
        if r.from_id == r.agent_id && !r.is_observation && !out.contains(&r.agent_id) {
            out.push(r.agent_id.clone());
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChatMsg {
    pub agent_id: String,
    pub from_id: String,
    pub to_id: String,
    pub content: String,
    pub timestamp: u64,
    pub is_observation: bool,
    /// A person's message: the id the surface that sent it gave its own
    /// bubble, so that surface can match the two (the row may hold other
    /// words than were typed — an `@name` is not kept). None otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_id: Option<String>,
    /// A tool's result row: the call failed (an error, a cancel, a refusal).
    /// The history views read each saved call's status from it. Rows written
    /// before 2026-10-06 have none (`call_failed` reads their text).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub failed: bool,
    /// A person's message the session's own agent is continuing from another
    /// device ("iphone"): stored as the user's, shown and read as a hand-off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<String>,
    /// The hand-off in the agent's own voice ('ChatMsg::via_note').
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via_note: Option<String>,
    /// The pictures a person's message carried, as file names under the
    /// session's `images/` folder ([`SessionStore::keep_images`]). Rows
    /// before 2026-10-19 kept none: their pictures were never stored.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<String>,
    /// The run that wrote the row: every row a run saves (its calls, their
    /// results, its words, its final reply) carries it, and the chat binds
    /// the row to that run's live bubble by it (session.md § Runs). A
    /// person's message has none — it opens the turn before a run exists.
    /// Rows before 2026-10-22 have none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    /// The place the row was written in (`TurnPlace::key`: the skill's name,
    /// or `:home`), stamped as it is saved while a turn runs in the session.
    /// Rows before places, and rows no turn wrote, have none: they are the
    /// session's own place ([`ChatMsg::place_in`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<String>,
    /// A person's message they spoke aloud to Yinyue (`/api/stt`) and she
    /// heard: the words are as typed, the row says they were spoken, so a
    /// page can show it. Rows before 2026-11-21 have none.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub heard: bool,
    /// The side of Ling that wrote the row (`engine::side`): the voice's
    /// rows of a live talk say so; the text side's say nothing, as every row
    /// before sides. Read through [`ChatMsg::side`] alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub side: Option<super::side::Side>,
    /// Her offers on this line of hers, each under her label: buttons a page
    /// draws under her words (`doc/perception-spec.md` §5). Written by her one
    /// row writer (`resident::spoken::keep_row`) and read for the wire by
    /// `api::page_rows` alone (`structure_lock_tests.rs`). Rows before
    /// 2026-12-20 kept her labels as `[offer N: label]` text in `content`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub offers: Vec<crate::perception::offer::Shown>,
    /// A tool's result row: the card it put beside the agent's words
    /// (`engine::tool_card`), kept as it was then. The model reads `content`,
    /// which has none of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card: Option<crate::card::ToolCard>,
}

pub use super::row_author::COMPACTION_SENDER;

impl ChatMsg {
    /// The side of Ling that wrote this row: the one reader of `side`.
    pub fn side(&self) -> super::side::Side {
        super::side::Side::of_row(self.side)
    }

    /// The key of the place this row was written in, in session `meta`.
    pub fn place_in(&self, meta: &SessionMeta) -> String {
        match &self.place {
            Some(key) => key.clone(),
            None => super::turn_place::TurnPlace::of_session(Some(meta))
                .key()
                .to_string(),
        }
    }

    /// The place this row belongs to in session `meta`, as a Clear and a
    /// page's fold ask it: `None` for the compaction summary, which is the
    /// whole session's — no place's Clear takes it, no page folds it.
    pub fn place_of(&self, meta: &SessionMeta) -> Option<String> {
        if self.author() == super::RowAuthor::Compaction {
            return None;
        }
        Some(self.place_in(meta))
    }
}

impl SessionStore {
    /// The one store on the global sessions folder (`paths::global_sessions_dir`),
    /// for the whole process: every writer shares its locks and running places.
    /// The manager holds it as `global_sessions`; code with no manager at hand
    /// asks here. Never build a second one (`structure_lock_tests.rs`).
    pub fn global() -> &'static SessionStore {
        static GLOBAL: std::sync::OnceLock<SessionStore> = std::sync::OnceLock::new();
        GLOBAL.get_or_init(|| Self::with_sessions_dir(crate::paths::global_sessions_dir()))
    }

    /// A store kept for the rest of the process, for a test that puts its
    /// own sessions folder in the manager's place.
    #[cfg(any(test, feature = "test-support"))]
    pub fn leaked(sessions_dir: PathBuf) -> &'static SessionStore {
        Box::leak(Box::new(Self::with_sessions_dir(sessions_dir)))
    }

    /// Create a store rooted at the given sessions directory.
    pub fn with_sessions_dir(sessions_dir: PathBuf) -> Self {
        Self {
            sessions_dir,
            append_lock: Mutex::new(()),
            meta_lock: Mutex::new(()),
            usage_lock: Mutex::new(()),
            rewrites: Mutex::new(std::collections::HashMap::new()),
            running_places: Default::default(),
        }
    }

    // ------------------------------------------------------------------
    // Session CRUD
    // ------------------------------------------------------------------

    pub fn add_session(&self, meta: &SessionMeta) -> Result<()> {
        Self::validate_id(&meta.id)?;
        let dir = self.session_dir(&meta.id);
        fs::create_dir_all(&dir)?;
        let yaml_path = dir.join("session.yaml");
        let meta = stamped(meta, &yaml_path);
        fs::write(yaml_path, meta_yaml(&meta)?)?;
        // Create empty messages file
        let msgs_path = dir.join("messages.jsonl");
        if !msgs_path.exists() {
            fs::write(&msgs_path, "")?;
        }
        Ok(())
    }

    /// Keep `meta` as a new session — only when none is kept under its id:
    /// an existing `session.yaml` is never written over, whoever made it
    /// first and whether or not it can be read. True when this made it.
    pub fn add_session_if_new(&self, meta: &SessionMeta) -> Result<bool> {
        Self::validate_id(&meta.id)?;
        let dir = self.session_dir(&meta.id);
        fs::create_dir_all(&dir)?;
        let yaml = meta_yaml(&stamped(meta, &dir.join("session.yaml")))?;
        // Written whole beside it, then put in place only if none is there
        // yet: a reader never sees a half-made file, and a failed write
        // leaves no file to block the next maker.
        let mut tmp = tempfile::NamedTempFile::new_in(&dir)?;
        tmp.write_all(yaml.as_bytes())?;
        tmp.as_file().sync_all()?;
        match tmp.persist_noclobber(dir.join("session.yaml")) {
            Ok(_) => {}
            Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => return Ok(false),
            Err(e) => return Err(e.error.into()),
        }
        let msgs_path = dir.join("messages.jsonl");
        if !msgs_path.exists() {
            fs::write(&msgs_path, "")?;
        }
        Ok(true)
    }

    pub fn get_session_meta(&self, session_id: &str) -> Result<Option<SessionMeta>> {
        let yaml_path = self.session_dir(session_id).join("session.yaml");
        if !yaml_path.exists() {
            return Ok(None);
        }
        let content = fs::read_to_string(&yaml_path)?;
        let mut meta = parse_meta(&content)?;
        let answered = || {
            self.get_chat_history(session_id)
                .map(|rows| answering_agents(&rows))
                .unwrap_or_default()
        };
        if meta.migrate_members(answered) {
            // Re-read under the edit lock so migration never overwrites another edit.
            if let Ok(fresh) = self.edit(session_id, |fresh| fresh.clone()) {
                meta = fresh;
            }
        }
        Ok(Some(meta))
    }

    /// The values session `session_id` is bound to, when it is a session of
    /// `skill`; `None` when it isn't (or doesn't exist). A session's params
    /// are its own skill's declarations — never handed to another skill.
    pub fn params_for(
        &self,
        session_id: &str,
        skill: &str,
    ) -> Option<std::collections::BTreeMap<String, String>> {
        match self.get_session_meta(session_id) {
            Ok(Some(meta)) if meta.skill.as_deref() == Some(skill) => Some(meta.params),
            _ => None,
        }
    }

    pub fn list_sessions(&self) -> Result<Vec<SessionMeta>> {
        self.list_sessions_paginated(None, None)
    }

    /// List sessions with optional pagination. Results are sorted newest-first.
    /// `limit` caps how many are returned; `offset` skips that many from the top.
    pub fn list_sessions_paginated(
        &self,
        limit: Option<usize>,
        offset: Option<usize>,
    ) -> Result<Vec<SessionMeta>> {
        if !self.sessions_dir.exists() {
            return Ok(Vec::new());
        }
        let mut sessions = Vec::new();
        for entry in fs::read_dir(&self.sessions_dir)? {
            let entry = entry?;
            if !entry.file_type()?.is_dir() {
                continue;
            }
            let yaml_path = entry.path().join("session.yaml");
            if yaml_path.exists() {
                let content = fs::read_to_string(&yaml_path)?;
                match parse_meta(&content) {
                    Ok(mut meta) => {
                        // A listing reads no transcripts: only a pinned
                        // agent or model moves here (see get_session_meta).
                        meta.migrate_members(Vec::new);
                        // Last activity = when the transcript last grew. A
                        // session touched today should surface as today's,
                        // however old its creation date.
                        meta.updated_at = fs::metadata(entry.path().join("messages.jsonl"))
                            .and_then(|m| m.modified())
                            .ok()
                            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                            .map(|d| d.as_secs())
                            .unwrap_or(meta.created_at);
                        sessions.push(meta)
                    }
                    Err(e) => {
                        tracing::warn!(
                            "Skipping corrupt session.yaml at {}: {}",
                            yaml_path.display(),
                            e
                        );
                    }
                }
            }
        }
        sessions.sort_by(|a, b| {
            b.updated_at
                .cmp(&a.updated_at)
                .then_with(|| b.created_at.cmp(&a.created_at))
                .then_with(|| a.id.cmp(&b.id))
        });
        let off = offset.unwrap_or(0);
        if off > 0 {
            sessions = sessions.into_iter().skip(off).collect();
        }
        if let Some(lim) = limit {
            sessions.truncate(lim);
        }
        Ok(sessions)
    }

    /// Return total session count without reading YAML files (just counts directories).
    pub fn count_sessions(&self) -> usize {
        if !self.sessions_dir.exists() {
            return 0;
        }
        fs::read_dir(&self.sessions_dir)
            .map(|entries| {
                entries
                    .filter_map(|e| e.ok())
                    .filter(|e| e.file_type().map(|ft| ft.is_dir()).unwrap_or(false))
                    .filter(|e| e.path().join("session.yaml").exists())
                    .count()
            })
            .unwrap_or(0)
    }

    pub fn rename_session(&self, session_id: &str, new_title: &str) -> Result<()> {
        self.edit(session_id, |meta| {
            meta.title = new_title.to_string();
            // Any explicit rename locks the title against auto-rename.
            meta.title_locked = true;
        })
    }

    /// The one way to change an existing session's file: read it, let `f`
    /// change it, write it back — all under the store's lock, and written
    /// through a temporary file so a reader never sees half of one. Two
    /// changes at once both survive.
    ///
    /// `f` must not call back into this store's `edit` or `get_session_meta`
    /// (the lock is not re-entrant) and cannot await.
    pub fn edit<R>(&self, session_id: &str, f: impl FnOnce(&mut SessionMeta) -> R) -> Result<R> {
        Self::validate_id(session_id)?;
        let _guard = self.meta_lock.lock().unwrap_or_else(|e| e.into_inner());
        let path = self.session_dir(session_id).join("session.yaml");
        if !path.exists() {
            bail!("Session not found: {}", session_id);
        }
        let mut meta = parse_meta(&fs::read_to_string(&path)?)?;
        meta.migrate_members(|| {
            self.get_chat_history(session_id)
                .map(|rows| answering_agents(&rows))
                .unwrap_or_default()
        });
        let result = f(&mut meta);
        let yaml = meta_yaml(&meta)?;
        let mut temp = tempfile::NamedTempFile::new_in(self.session_dir(session_id))?;
        temp.write_all(yaml.as_bytes())?;
        temp.persist(&path)?;
        Ok(result)
    }

    /// Merge a change of the session's compact settings into session.yaml and
    /// return the pair as kept: `Some` sets a field (an empty focus clears
    /// it), `None` keeps it. Read, merge and write under the one lock
    /// (`edit`), so two partial changes at once both survive. An error when
    /// the session's file is not there or cannot be written.
    pub fn update_compact_config(
        &self,
        session_id: &str,
        threshold: Option<f32>,
        focus: Option<String>,
    ) -> Result<(Option<f32>, Option<String>)> {
        self.edit(session_id, |meta| {
            if threshold.is_some() {
                meta.compact_threshold = threshold;
            }
            if let Some(focus) = focus {
                meta.compact_focus = (!focus.is_empty()).then_some(focus);
            }
            (meta.compact_threshold, meta.compact_focus.clone())
        })
    }

    /// Whether a failed model call may move to another model in session
    /// `session_id`. True for a session that does not exist or cannot be read:
    /// the switch only ever turns the fallback off.
    pub fn model_fallback_allowed(&self, session_id: &str) -> bool {
        self.get_session_meta(session_id)
            .ok()
            .flatten()
            .is_none_or(|m| m.allows_model_fallback())
    }

    /// Keep `allowed` as the session's model-fallback switch. Read-modify-write
    /// on the stored meta; false when the session is not there.
    pub fn set_model_fallback(&self, session_id: &str, allowed: bool) -> Result<bool> {
        Self::validate_id(session_id)?;
        let yaml_path = self.session_dir(session_id).join("session.yaml");
        if !yaml_path.exists() {
            return Ok(false);
        }
        self.edit(session_id, |meta| meta.model_fallback = Some(allowed))?;
        Ok(true)
    }

    /// The session's own effort choice (`SessionMeta::effort`); None for no
    /// choice, an unreadable session, or one that is not there.
    pub fn effort_of(&self, session_id: &str) -> Option<String> {
        self.get_session_meta(session_id)
            .ok()
            .flatten()
            .and_then(|m| m.effort)
    }

    /// Keep `effort` as the session's choice; `None` returns it to the
    /// inherited one. Read-modify-write; false when the session is not there.
    pub fn set_effort(&self, session_id: &str, effort: Option<String>) -> Result<bool> {
        Self::validate_id(session_id)?;
        if !self.session_dir(session_id).join("session.yaml").exists() {
            return Ok(false);
        }
        self.edit(session_id, |meta| meta.set_effort(effort))?;
        Ok(true)
    }

    /// Remove what the 2.5.1 Claude host kept in an old Claude session's
    /// folder beside its conversation: the resume pointer, the subagents'
    /// records and the usage figure. Clear on such a session calls this, so
    /// nothing is left that could bring the cleared conversation back.
    pub fn forget_old_claude_files(&self, session_id: &str) {
        if Self::validate_id(session_id).is_err() {
            return;
        }
        let dir = self.session_dir(session_id);
        for name in OLD_CLAUDE_FILES {
            let _ = fs::remove_file(dir.join(name));
        }
    }

    pub fn remove_session(&self, session_id: &str) -> Result<()> {
        Self::validate_id(session_id)?;
        let dir = self.session_dir(session_id);
        // Held for the whole removal: a ledger write in flight finishes first
        // and none starts on a folder that is going.
        let _held = self.usage_lock.lock().unwrap_or_else(|e| e.into_inner());
        if dir.exists() {
            fs::remove_dir_all(dir)?;
        }
        Ok(())
    }

    // ------------------------------------------------------------------
    // Chat messages
    // ------------------------------------------------------------------

    pub fn add_chat_message(&self, session_id: &str, msg: &ChatMsg) -> Result<()> {
        Self::validate_id(session_id)?;
        let dir = self.session_dir(session_id);
        fs::create_dir_all(&dir)?;
        let msgs_path = dir.join("messages.jsonl");
        let mut line = serde_json::to_string(&self.stamped(session_id, msg))?;
        line.push('\n');
        let _guard = self.append_lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(msgs_path)?;
        file.write_all(line.as_bytes())?;
        Ok(())
    }

    /// `msg` with the place of the turn running in the session, when it
    /// names none of its own and a turn's place is kept.
    fn stamped<'a>(&self, session_id: &str, msg: &'a ChatMsg) -> std::borrow::Cow<'a, ChatMsg> {
        if msg.place.is_some() {
            return std::borrow::Cow::Borrowed(msg);
        }
        let Some(place) = self.running_places.of(session_id, msg.side()) else {
            return std::borrow::Cow::Borrowed(msg);
        };
        std::borrow::Cow::Owned(ChatMsg {
            place: Some(place.key().to_string()),
            ..msg.clone()
        })
    }

    pub fn get_chat_history(&self, session_id: &str) -> Result<Vec<ChatMsg>> {
        Self::validate_id(session_id)?;
        let msgs_path = self.session_dir(session_id).join("messages.jsonl");
        if !msgs_path.exists() {
            return Ok(Vec::new());
        }
        let file = fs::File::open(msgs_path)?;
        let reader = BufReader::new(file);
        let mut messages = Vec::new();
        for line in reader.lines() {
            let line = line?;
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            match serde_json::from_str::<ChatMsg>(trimmed) {
                Ok(msg) => {
                    messages.push(msg);
                }
                Err(e) => {
                    tracing::warn!("Skipping corrupt JSONL line: {}", e);
                }
            }
        }
        Ok(messages)
    }

    /// Empty a session's history, under the lock every rewrite and append
    /// takes ([`edit_chat_history`](Self::edit_chat_history)): a summary being
    /// written in never meets a clear halfway.
    pub fn clear_chat_history(&self, session_id: &str) -> Result<usize> {
        Self::validate_id(session_id)?;
        let _guard = self.append_lock.lock().unwrap_or_else(|e| e.into_inner());
        let msgs_path = self.session_dir(session_id).join("messages.jsonl");
        if !msgs_path.exists() {
            return Ok(0);
        }
        // Count existing lines first
        let file = fs::File::open(&msgs_path)?;
        let count = BufReader::new(file)
            .lines()
            .map_while(Result::ok)
            .filter(|l| !l.trim().is_empty())
            .count();
        // Truncate
        fs::write(&msgs_path, "")?;
        self.note_rewrite(session_id);
        Ok(count)
    }

    /// Rewrite a session's history from what it holds now, with appends held
    /// off meanwhile: a row written while `edit` runs can't be lost.
    pub fn edit_chat_history(
        &self,
        session_id: &str,
        edit: impl FnOnce(Vec<ChatMsg>) -> Vec<ChatMsg>,
    ) -> Result<()> {
        let _guard = self.append_lock.lock().unwrap_or_else(|e| e.into_inner());
        let rows = self.get_chat_history(session_id)?;
        let edited = edit(rows.clone());
        if edited == rows {
            return Ok(());
        }
        self.rewrite_chat_history(session_id, &edited)
    }

    /// Replace the entire chat history for a session with the given messages.
    pub fn rewrite_chat_history(&self, session_id: &str, msgs: &[ChatMsg]) -> Result<()> {
        Self::validate_id(session_id)?;
        let dir = self.session_dir(session_id);
        fs::create_dir_all(&dir)?;
        let msgs_path = dir.join("messages.jsonl");
        let mut buf = String::new();
        for msg in msgs {
            let line = serde_json::to_string(msg)?;
            buf.push_str(&line);
            buf.push('\n');
        }
        fs::write(msgs_path, buf)?;
        self.note_rewrite(session_id);
        Ok(())
    }

    fn note_rewrite(&self, session_id: &str) {
        let mut all = self.rewrites.lock().unwrap_or_else(|e| e.into_inner());
        *all.entry(session_id.to_string()).or_default() += 1;
    }

    /// How many times the session's history was rewritten in place through
    /// this store.
    pub fn rewrite_count(&self, session_id: &str) -> u64 {
        let all = self.rewrites.lock().unwrap_or_else(|e| e.into_inner());
        all.get(session_id).copied().unwrap_or(0)
    }

    /// The newest `count` rows that `wanted` takes, oldest first: read from
    /// the end, so a long day costs no more than its last lines.
    pub fn newest_rows(&self, session_id: &str, count: usize, wanted: impl Fn(&ChatMsg) -> bool) -> Result<Vec<ChatMsg>> {
        Self::validate_id(session_id)?;
        let kept = match fs::read_to_string(self.session_dir(session_id).join("messages.jsonl")) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            kept => kept?,
        };
        let rows = kept.lines().rev().filter_map(|line| serde_json::from_str::<ChatMsg>(line).ok());
        let mut rows: Vec<ChatMsg> = rows.filter(wanted).take(count).collect();
        rows.reverse();
        Ok(rows)
    }

    /// The number of rows the session holds, and the rows from index `skip`
    /// on — the earlier ones are counted, not parsed.
    pub fn rows_since(&self, session_id: &str, skip: usize) -> Result<(usize, Vec<ChatMsg>)> {
        Self::validate_id(session_id)?;
        let msgs_path = self.session_dir(session_id).join("messages.jsonl");
        if !msgs_path.exists() {
            return Ok((0, Vec::new()));
        }
        let reader = BufReader::new(fs::File::open(msgs_path)?);
        let mut total = 0;
        let mut rows = Vec::new();
        for line in reader.lines() {
            let line = line?;
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if total >= skip {
                match serde_json::from_str::<ChatMsg>(trimmed) {
                    Ok(msg) => rows.push(msg),
                    Err(e) => tracing::warn!("Skipping corrupt JSONL line: {}", e),
                }
            }
            total += 1;
        }
        Ok((total, rows))
    }

    // ------------------------------------------------------------------
    // Helpers
    // ------------------------------------------------------------------

    pub fn session_dir(&self, session_id: &str) -> PathBuf {
        self.sessions_dir.join(session_id)
    }

    fn validate_id(id: &str) -> Result<()> {
        if !safe_session_id(id) {
            bail!("Session ID is not safe as a folder name: {id:?}");
        }
        Ok(())
    }
}

/// The longest session id kept: a folder name's limit on the file systems
/// the engine runs on (255 bytes); the id is the folder's whole name.
const MAX_SESSION_ID_BYTES: usize = 255;

/// Whether `id` is safe as a session's folder name under the sessions
/// folder: not empty, not too long, not dot-leading (no `.`, `..` or hidden
/// folder), and no `/`, `\`, `..` or NUL that could make it another path.
/// The one rule — every place that turns a session id into a path asks this
/// (a lock test below fails when a second copy of the check appears).
pub fn safe_session_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_SESSION_ID_BYTES
        && !id.starts_with('.')
        && !id.contains(['/', '\\', '\0'])
        && !id.contains("..")
}

/// Ids each site that turns a session id into a path must refuse; tests at
/// each site plant a folder where the id would lead and check it is left
/// alone.
#[cfg(test)]
pub(crate) const UNSAFE_SESSION_IDS: &[&str] =
    &["", ".", "..", ".hidden", "a/b", "a\\b", "../x", "a..b"];

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_store() -> (SessionStore, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::with_sessions_dir(dir.path().join(".linggen/sessions"));
        (store, dir)
    }

    /// One rule says whether a session id is safe as a folder name: the
    /// unsafe ids and an over-long one are refused, the ids the engine makes
    /// pass.
    #[test]
    fn a_session_id_is_safe_as_a_folder_name_by_one_rule() {
        for id in UNSAFE_SESSION_IDS {
            assert!(!safe_session_id(id), "{id:?}");
        }
        assert!(!safe_session_id(&"x".repeat(MAX_SESSION_ID_BYTES + 1)));
        assert!(!safe_session_id("a\0b"));
        assert!(safe_session_id(&"x".repeat(MAX_SESSION_ID_BYTES)));
        for id in [
            "sess-1-a",
            "sess-1763600000000-1a2b3c4d",
            "sess-day-2026-11-16",
            "sess-day-2026-11-16-p-752d667269656e64",
            "sess-yinyue",
            "concurrent",
        ] {
            assert!(safe_session_id(id), "{id}");
        }
    }

    /// A session is kept only under an id safe as a folder name.
    #[test]
    fn a_session_is_kept_only_under_an_id_safe_as_a_folder_name() {
        let (store, _dir) = temp_store();
        let meta = |id: &str| SessionMeta {
            id: id.into(),
            cwd: "/tmp".into(),
            ..Default::default()
        };
        let through: Vec<_> = UNSAFE_SESSION_IDS
            .iter()
            .filter(|id| {
                store.add_session(&meta(id)).is_ok() || store.add_session_if_new(&meta(id)).is_ok()
            })
            .collect();
        assert!(through.is_empty(), "kept under an unsafe id: {through:?}");
    }

    /// The check that a session id is safe as a folder name is written once,
    /// in [`safe_session_id`]: a copy of it at a site (a session id tested
    /// for `..`, `/` or `\\` by hand) fails here.
    #[test]
    fn a_session_id_is_checked_by_the_one_rule_only() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let copy = regex::Regex::new(
            r#"\b(sid|session_id|session)\s*\.\s*contains\(\s*(\[\s*)?("\.\."|'/'|"/"|'\\\\')"#,
        )
        .unwrap();
        let mut files = Vec::new();
        for dir in ["src", "../../src"] {
            let mut stack = vec![root.join(dir)];
            while let Some(d) = stack.pop() {
                for e in std::fs::read_dir(&d).unwrap().flatten() {
                    let p = e.path();
                    if p.is_dir() {
                        stack.push(p);
                    } else if p.extension().is_some_and(|x| x == "rs") {
                        files.push(p);
                    }
                }
            }
        }
        let mut found: Vec<String> = Vec::new();
        for f in &files {
            let text = std::fs::read_to_string(f).unwrap();
            for (n, line) in text.lines().enumerate() {
                if copy.is_match(line) {
                    found.push(format!("{}:{}", f.display(), n + 1));
                }
            }
        }
        assert!(
            found.is_empty(),
            "ask state_fs::sessions::safe_session_id instead: {found:#?}"
        );
    }

    #[test]
    fn concurrent_session_edits_keep_both_fields() {
        let (store, _dir) = temp_store();
        store
            .add_session(&SessionMeta {
                id: "concurrent".into(),
                cwd: "/tmp".into(),
                ..Default::default()
            })
            .unwrap();
        let barrier = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            for title in [true, false] {
                let store = &store;
                let barrier = &barrier;
                scope.spawn(move || {
                    for i in 0..300 {
                        barrier.wait();
                        store
                            .edit("concurrent", |meta| {
                                if title {
                                    meta.title = format!("title-{i}");
                                } else {
                                    meta.creator = format!("creator-{i}");
                                }
                            })
                            .unwrap();
                        barrier.wait();
                    }
                });
            }
        });
        let meta = store.get_session_meta("concurrent").unwrap().unwrap();
        assert_eq!(meta.title, "title-299");
        assert_eq!(meta.creator, "creator-299");
    }

    #[test]
    fn no_external_update_session_meta() {
        fn walk(dir: &std::path::Path, files: &mut Vec<PathBuf>) {
            for entry in fs::read_dir(dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    walk(&path, files);
                } else if path.extension().is_some_and(|ext| ext == "rs") {
                    files.push(path);
                }
            }
        }
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap();
        let mut files = Vec::new();
        walk(&root.join("src"), &mut files);
        walk(&root.join("crates/linggen-engine/src"), &mut files);
        for file in files {
            if file == root.join("crates/linggen-engine/src/state_fs/sessions.rs") {
                continue;
            }
            assert!(
                !fs::read_to_string(&file)
                    .unwrap()
                    .contains("update_session_meta"),
                "{}",
                file.display()
            );
        }
    }

    /// Write a session.yaml as an older engine did: no `cwd:` at all.
    fn legacy_session(store: &SessionStore, id: &str, extra: &str) {
        let dir = store.session_dir(id);
        fs::create_dir_all(&dir).unwrap();
        let yaml = format!("id: {id}\ntitle: Old\ncreated_at: 1\n{extra}");
        fs::write(dir.join("session.yaml"), yaml).unwrap();
        fs::write(dir.join("messages.jsonl"), "").unwrap();
    }

    fn yaml_of(store: &SessionStore, id: &str) -> String {
        fs::read_to_string(store.session_dir(id).join("session.yaml")).unwrap()
    }

    /// The model-fallback switch is stored with the session: absent means the
    /// usual (on) and writes nothing; `false` and `true` survive a reload; a
    /// session that is not there never blocks a fallback.
    #[test]
    fn a_sessions_model_fallback_switch_survives_a_reload() {
        let (store, _dir) = temp_store();
        let session = |id: &str, fallback: Option<bool>| SessionMeta {
            id: id.into(),
            title: "t".into(),
            model_fallback: fallback,
            ..Default::default()
        };
        store.add_session(&session("plain", None)).unwrap();
        store.add_session(&session("host", Some(false))).unwrap();
        assert!(!yaml_of(&store, "plain").contains("model_fallback"));
        assert!(yaml_of(&store, "host").contains("model_fallback: false"));
        let reloaded = store.get_session_meta("host").unwrap().unwrap();
        assert_eq!(reloaded.model_fallback, Some(false));
        assert!(store.model_fallback_allowed("plain"));
        assert!(!store.model_fallback_allowed("host"));
        assert!(store.model_fallback_allowed("nowhere"));
        // The picker's switch turns it back on, and off again.
        assert!(store.set_model_fallback("host", true).unwrap());
        assert!(store.model_fallback_allowed("host"));
        assert!(store.set_model_fallback("plain", false).unwrap());
        assert!(!store.model_fallback_allowed("plain"));
        assert!(!store.set_model_fallback("nowhere", false).unwrap());
        // An older session.yaml, written before the switch, reads as on.
        legacy_session(&store, "old", "");
        assert!(store.model_fallback_allowed("old"));
    }

    /// The session's effort is stored with it: absent writes nothing, a value
    /// survives a reload, clearing returns to inherit, and a session that is
    /// not there keeps nothing.
    #[test]
    fn a_sessions_effort_survives_a_reload_and_clears_to_inherit() {
        let (store, _dir) = temp_store();
        store
            .add_session(&SessionMeta {
                id: "s".into(),
                title: "t".into(),
                ..Default::default()
            })
            .unwrap();
        assert!(!yaml_of(&store, "s").contains("effort:"));
        assert_eq!(store.effort_of("s"), None);
        assert!(store.set_effort("s", Some("high".into())).unwrap());
        assert!(yaml_of(&store, "s").contains("effort: high"));
        assert_eq!(store.effort_of("s").as_deref(), Some("high"));
        assert!(store.set_effort("s", None).unwrap());
        assert!(!yaml_of(&store, "s").contains("effort:"));
        assert!(!store.set_effort("nowhere", Some("low".into())).unwrap());
        assert_eq!(store.effort_of("nowhere"), None);
    }

    /// A session's project is the git repo its folder is in, also from a
    /// subdirectory. A move out of every repo keeps it; a move into another
    /// repo switches it; a session never in a repo has none. One that was
    /// stored without a project gets it when read.
    #[test]
    fn a_sessions_project_is_the_repo_its_folder_is_in() {
        let (store, dir) = temp_store();
        let repo = dir.path().join("sanji");
        fs::create_dir_all(repo.join(".git")).unwrap();
        fs::create_dir_all(repo.join("src")).unwrap();
        let loose = dir.path().join("notes");
        fs::create_dir_all(&loose).unwrap();
        let path = |p: &std::path::Path| p.to_string_lossy().to_string();

        let mut meta = SessionMeta::default();
        meta.set_cwd(&path(&repo.join("src")));
        assert_eq!(meta.project, Some(path(&repo)));
        assert_eq!(meta.project_name.as_deref(), Some("sanji"));
        meta.set_cwd(&path(&loose));
        assert_eq!(meta.cwd, path(&loose), "the folder follows every move");
        assert_eq!(
            meta.project_name.as_deref(),
            Some("sanji"),
            "the project sticks"
        );
        let other = dir.path().join("zoro");
        fs::create_dir_all(other.join(".git")).unwrap();
        meta.set_cwd(&path(&other));
        assert_eq!(meta.project, Some(path(&other)));
        assert_eq!(meta.project_name.as_deref(), Some("zoro"));
        let mut fresh = SessionMeta::default();
        fresh.set_cwd(&path(&loose));
        assert_eq!((fresh.project, fresh.project_name), (None, None));

        let cwd = path(&repo.join("src"));
        legacy_session(&store, "sess-1-old", &format!("cwd: {cwd}\n"));
        let old = store.get_session_meta("sess-1-old").unwrap().unwrap();
        assert_eq!(old.project_name.as_deref(), Some("sanji"));
        let listed = store.list_sessions().unwrap();
        assert_eq!(listed[0].project_name.as_deref(), Some("sanji"));
    }

    /// A session read without a folder gets one — a plain chat the default
    /// workspace, a skill's its skill folder, one with a project that project
    /// — on every read path, and keeps it from its next write.
    #[test]
    fn a_session_without_a_folder_settles_on_one() {
        let (store, _dir) = temp_store();
        legacy_session(&store, "sess-1-plain", "creator: user\n");
        legacy_session(&store, "sess-2-skill", "creator: skill\nskill: dice\n");
        legacy_session(&store, "sess-3-proj", "creator: user\nproject: /tmp\n");

        let plain = store.get_session_meta("sess-1-plain").unwrap().unwrap();
        assert_eq!(plain.cwd, fallback_cwd(None));
        assert!(plain.cwd.ends_with("workspace"), "{}", plain.cwd);
        let skill = store.get_session_meta("sess-2-skill").unwrap().unwrap();
        assert_eq!(skill.cwd, fallback_cwd(Some("dice")));
        assert!(skill.cwd.ends_with("skills/dice"), "{}", skill.cwd);
        let proj = store.get_session_meta("sess-3-proj").unwrap().unwrap();
        assert_eq!(proj.cwd, "/tmp");
        let listed = store.list_sessions().unwrap();
        assert!(
            listed.iter().all(|m| !m.cwd.is_empty()),
            "a listing gave none"
        );

        assert!(
            !yaml_of(&store, "sess-1-plain").contains("cwd:"),
            "a read wrote"
        );
        store.rename_session("sess-1-plain", "Renamed").unwrap();
        assert!(yaml_of(&store, "sess-1-plain").contains(&format!("cwd: {}", plain.cwd)));
        store.edit("sess-2-skill", |_| ()).unwrap();
        assert!(yaml_of(&store, "sess-2-skill").contains("skills/dice"));
    }

    /// The one write path never writes a session without a folder.
    #[test]
    fn a_session_is_never_written_without_a_folder() {
        let (store, _dir) = temp_store();
        let meta = SessionMeta {
            id: "sess-1-blank".into(),
            ..Default::default()
        };
        store.add_session(&meta).unwrap();
        assert!(yaml_of(&store, "sess-1-blank").contains(&format!("cwd: {}", fallback_cwd(None))));
    }

    #[test]
    fn test_session_crud() {
        let (store, _dir) = temp_store();
        let meta = SessionMeta {
            runtime: Default::default(),
            parent_session_id: None,
            id: "sess-1000-abcd1234".into(),
            title: "Test Session".into(),
            created_at: 1000,
            updated_at: 0,
            skill: None,
            creator: "user".into(),
            cwd: "/tmp".into(),
            project: None,
            project_name: None,
            mission_id: None,
            agents: Vec::new(),
            legacy: Default::default(),
            user_id: None,
            mac_account: None,
            compact_threshold: None,
            compact_focus: None,
            title_locked: false,
            withheld_tools: Vec::new(),
            model_fallback: None,
            effort: None,
            talk_mode: None,
            params: Default::default(),
        };
        store.add_session(&meta).unwrap();

        let sessions = store.list_sessions().unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].title, "Test Session");
        assert_eq!(sessions[0].id, "sess-1000-abcd1234");

        store
            .rename_session("sess-1000-abcd1234", "Renamed")
            .unwrap();
        let sessions = store.list_sessions().unwrap();
        assert_eq!(sessions[0].title, "Renamed");
        // rename_session locks the title so the auto-rename hook stays
        // silent on subsequent turns.
        let reloaded = store
            .get_session_meta("sess-1000-abcd1234")
            .unwrap()
            .unwrap();
        assert!(reloaded.title_locked);

        store.remove_session("sess-1000-abcd1234").unwrap();
        assert_eq!(store.list_sessions().unwrap().len(), 0);
    }

    /// A session's bound values survive the store: written with the meta,
    /// read back on restore, every later meta update keeping them. A session
    /// bound to nothing writes no `params` key at all.
    #[test]
    fn a_sessions_bound_params_survive_restore() {
        let (store, dir) = temp_store();
        let mut meta = SessionMeta {
            id: "sess-1-bound".into(),
            title: "t".into(),
            skill: Some("game".into()),
            params: [("save".to_string(), "lx-gu3".to_string())].into(),
            ..Default::default()
        };
        store.add_session(&meta).unwrap();
        let reopened = SessionStore::with_sessions_dir(dir.path().join(".linggen/sessions"));
        let back = reopened.get_session_meta("sess-1-bound").unwrap().unwrap();
        assert_eq!(back.params.get("save").map(String::as_str), Some("lx-gu3"));
        reopened.rename_session("sess-1-bound", "renamed").unwrap();
        let back = reopened.get_session_meta("sess-1-bound").unwrap().unwrap();
        assert_eq!(back.params.len(), 1, "an update keeps them");
        let tools_see = reopened.params_for("sess-1-bound", "game").unwrap();
        assert_eq!(tools_see.get("save").map(String::as_str), Some("lx-gu3"));
        assert!(
            reopened.params_for("sess-1-bound", "other").is_none(),
            "only its own skill's"
        );
        assert!(reopened.params_for("sess-unknown", "game").is_none());

        meta.id = "sess-2-plain".into();
        meta.params.clear();
        store.add_session(&meta).unwrap();
        let yaml = std::fs::read_to_string(store.session_dir("sess-2-plain").join("session.yaml"))
            .unwrap();
        assert!(!yaml.contains("params"), "{yaml}");
    }

    #[test]
    fn test_list_sessions_sorted_desc() {
        let (store, _dir) = temp_store();
        for (id, ts) in [("s1", 100u64), ("s2", 300), ("s3", 200)] {
            store
                .add_session(&SessionMeta {
                    runtime: Default::default(),
                    parent_session_id: None,
                    id: id.into(),
                    title: id.into(),
                    created_at: ts,
                    updated_at: 0,
                    skill: None,
                    creator: "user".into(),
                    cwd: "/tmp".into(),
                    project: None,
                    project_name: None,
                    mission_id: None,
                    agents: Vec::new(),
                    legacy: Default::default(),
                    user_id: None,
                    mac_account: None,
                    compact_threshold: None,
                    compact_focus: None,
                    title_locked: false,
                    withheld_tools: Vec::new(),
                    model_fallback: None,
                    effort: None,
                    talk_mode: None,
                    params: Default::default(),
                })
                .unwrap();
            std::fs::File::options()
                .write(true)
                .open(store.session_dir(id).join("messages.jsonl"))
                .unwrap()
                .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(ts))
                .unwrap();
        }
        let sessions = store.list_sessions().unwrap();
        let ids: Vec<&str> = sessions.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, vec!["s2", "s3", "s1"]);
    }

    #[test]
    fn test_chat_messages_roundtrip() {
        let (store, _dir) = temp_store();
        let meta = SessionMeta {
            runtime: Default::default(),
            parent_session_id: None,
            id: "s1".into(),
            title: "t".into(),
            created_at: 1000,
            updated_at: 0,
            skill: None,
            creator: "user".into(),
            cwd: "/tmp".into(),
            project: None,
            project_name: None,
            mission_id: None,
            agents: Vec::new(),
            legacy: Default::default(),
            user_id: None,
            mac_account: None,
            compact_threshold: None,
            compact_focus: None,
            title_locked: false,
            withheld_tools: Vec::new(),
            model_fallback: None,
            effort: None,
            talk_mode: None,
            params: Default::default(),
        };
        store.add_session(&meta).unwrap();

        let msg1 = ChatMsg {
            run_id: None,
            via: None,
            via_note: None,
            agent_id: "ling".into(),
            from_id: "user".into(),
            to_id: "ling".into(),
            content: "Hello".into(),
            timestamp: 1000,
            is_observation: false,
            client_id: None,
            failed: false,
            images: Vec::new(),
            place: None,
            heard: false,
            side: None,
            offers: Vec::new(),
            card: None,
        };
        let msg2 = ChatMsg {
            run_id: None,
            via: None,
            via_note: None,
            agent_id: "ling".into(),
            from_id: "ling".into(),
            to_id: "user".into(),
            content: "Hi there".into(),
            timestamp: 1001,
            is_observation: false,
            client_id: None,
            failed: false,
            images: Vec::new(),
            place: None,
            heard: false,
            side: None,
            offers: Vec::new(),
            card: None,
        };
        store.add_chat_message("s1", &msg1).unwrap();
        store.add_chat_message("s1", &msg2).unwrap();

        let history = store.get_chat_history("s1").unwrap();
        assert_eq!(history.len(), 2);
        assert_eq!(history[0].content, "Hello");
        assert_eq!(history[1].content, "Hi there");
    }

    /// A person's row keeps the id its surface sent it with; a row without
    /// one writes no key, and an older row (no key) reads as None.
    #[test]
    fn a_rows_client_id_round_trips_and_is_optional() {
        let row = |client_id: Option<&str>| ChatMsg {
            run_id: None,
            via: None,
            via_note: None,
            agent_id: "yinyue".into(),
            from_id: "user".into(),
            to_id: "yinyue".into(),
            content: "wish me luck".into(),
            timestamp: 1000,
            is_observation: false,
            client_id: client_id.map(str::to_string),
            failed: false,
            images: Vec::new(),
            place: None,
            heard: false,
            side: None,
            offers: Vec::new(),
            card: None,
        };
        let kept = serde_json::to_string(&row(Some("c-1-ab"))).unwrap();
        let back: ChatMsg = serde_json::from_str(&kept).unwrap();
        assert_eq!(back.client_id.as_deref(), Some("c-1-ab"));
        let plain = serde_json::to_string(&row(None)).unwrap();
        assert!(!plain.contains("client_id"));
        let old = r#"{"agent_id":"ling","from_id":"user","to_id":"ling","content":"hi","timestamp":1,"is_observation":false}"#;
        assert_eq!(
            serde_json::from_str::<ChatMsg>(old).unwrap().client_id,
            None
        );
    }

    #[test]
    fn test_chat_loads_all_agents_in_session() {
        let (store, _dir) = temp_store();
        store
            .add_session(&SessionMeta {
                runtime: Default::default(),
                parent_session_id: None,
                id: "s1".into(),
                title: "t".into(),
                created_at: 1000,
                updated_at: 0,
                skill: None,
                creator: "user".into(),
                cwd: "/tmp".into(),
                project: None,
                project_name: None,
                mission_id: None,
                agents: Vec::new(),
                legacy: Default::default(),
                user_id: None,
                mac_account: None,
                compact_threshold: None,
                compact_focus: None,
                title_locked: false,
                withheld_tools: Vec::new(),
                model_fallback: None,
                effort: None,
                talk_mode: None,
                params: Default::default(),
            })
            .unwrap();

        store
            .add_chat_message(
                "s1",
                &ChatMsg {
                    run_id: None,
                    via: None,
                    via_note: None,
                    agent_id: "ling".into(),
                    from_id: "user".into(),
                    to_id: "ling".into(),
                    content: "for ling".into(),
                    timestamp: 1000,
                    is_observation: false,
                    client_id: None,
                    failed: false,
                    images: Vec::new(),
                    place: None,
                    heard: false,
                    side: None,
                    offers: Vec::new(),
                    card: None,
                },
            )
            .unwrap();
        store
            .add_chat_message(
                "s1",
                &ChatMsg {
                    run_id: None,
                    via: None,
                    via_note: None,
                    agent_id: "coder".into(),
                    from_id: "user".into(),
                    to_id: "coder".into(),
                    content: "for coder".into(),
                    timestamp: 1001,
                    is_observation: false,
                    client_id: None,
                    failed: false,
                    images: Vec::new(),
                    place: None,
                    heard: false,
                    side: None,
                    offers: Vec::new(),
                    card: None,
                },
            )
            .unwrap();

        // Session loads all messages regardless of agent_id
        let all_msgs = store.get_chat_history("s1").unwrap();
        assert_eq!(all_msgs.len(), 2);
        assert_eq!(all_msgs[0].content, "for ling");
        assert_eq!(all_msgs[1].content, "for coder");
    }

    #[test]
    fn test_clear_chat_history() {
        let (store, _dir) = temp_store();
        store
            .add_session(&SessionMeta {
                runtime: Default::default(),
                parent_session_id: None,
                id: "s1".into(),
                title: "t".into(),
                created_at: 1000,
                updated_at: 0,
                skill: None,
                creator: "user".into(),
                cwd: "/tmp".into(),
                project: None,
                project_name: None,
                mission_id: None,
                agents: Vec::new(),
                legacy: Default::default(),
                user_id: None,
                mac_account: None,
                compact_threshold: None,
                compact_focus: None,
                title_locked: false,
                withheld_tools: Vec::new(),
                model_fallback: None,
                effort: None,
                talk_mode: None,
                params: Default::default(),
            })
            .unwrap();
        store
            .add_chat_message(
                "s1",
                &ChatMsg {
                    run_id: None,
                    via: None,
                    via_note: None,
                    agent_id: "ling".into(),
                    from_id: "user".into(),
                    to_id: "ling".into(),
                    content: "hello".into(),
                    timestamp: 1000,
                    is_observation: false,
                    client_id: None,
                    failed: false,
                    images: Vec::new(),
                    place: None,
                    heard: false,
                    side: None,
                    offers: Vec::new(),
                    card: None,
                },
            )
            .unwrap();

        let cleared = store.clear_chat_history("s1").unwrap();
        assert_eq!(cleared, 1);
        assert_eq!(store.get_chat_history("s1").unwrap().len(), 0);
    }

    #[test]
    fn test_remove_session_deletes_messages() {
        let (store, _dir) = temp_store();
        store
            .add_session(&SessionMeta {
                runtime: Default::default(),
                parent_session_id: None,
                id: "s1".into(),
                title: "t".into(),
                created_at: 1000,
                updated_at: 0,
                skill: None,
                creator: "user".into(),
                cwd: "/tmp".into(),
                project: None,
                project_name: None,
                mission_id: None,
                agents: Vec::new(),
                legacy: Default::default(),
                user_id: None,
                mac_account: None,
                compact_threshold: None,
                compact_focus: None,
                title_locked: false,
                withheld_tools: Vec::new(),
                model_fallback: None,
                effort: None,
                talk_mode: None,
                params: Default::default(),
            })
            .unwrap();
        store
            .add_chat_message(
                "s1",
                &ChatMsg {
                    run_id: None,
                    via: None,
                    via_note: None,
                    agent_id: "ling".into(),
                    from_id: "user".into(),
                    to_id: "ling".into(),
                    content: "hello".into(),
                    timestamp: 1000,
                    is_observation: false,
                    client_id: None,
                    failed: false,
                    images: Vec::new(),
                    place: None,
                    heard: false,
                    side: None,
                    offers: Vec::new(),
                    card: None,
                },
            )
            .unwrap();

        store.remove_session("s1").unwrap();
        // Messages file is gone with the directory
        assert!(store.get_chat_history("s1").unwrap().is_empty());
    }

    #[test]
    fn test_invalid_session_id_rejected() {
        let (store, _dir) = temp_store();
        assert!(store
            .add_session(&SessionMeta {
                runtime: Default::default(),
                parent_session_id: None,
                id: "../escape".into(),
                title: "t".into(),
                created_at: 1000,
                updated_at: 0,
                skill: None,
                creator: "user".into(),
                cwd: "/tmp".into(),
                project: None,
                project_name: None,
                mission_id: None,
                agents: Vec::new(),
                legacy: Default::default(),
                user_id: None,
                mac_account: None,
                compact_threshold: None,
                compact_focus: None,
                title_locked: false,
                withheld_tools: Vec::new(),
                model_fallback: None,
                effort: None,
                talk_mode: None,
                params: Default::default(),
            })
            .is_err());
        assert!(store
            .add_session(&SessionMeta {
                runtime: Default::default(),
                parent_session_id: None,
                id: "a/b".into(),
                title: "t".into(),
                created_at: 1000,
                updated_at: 0,
                skill: None,
                creator: "user".into(),
                cwd: "/tmp".into(),
                project: None,
                project_name: None,
                mission_id: None,
                agents: Vec::new(),
                legacy: Default::default(),
                user_id: None,
                mac_account: None,
                compact_threshold: None,
                compact_focus: None,
                title_locked: false,
                withheld_tools: Vec::new(),
                model_fallback: None,
                effort: None,
                talk_mode: None,
                params: Default::default(),
            })
            .is_err());
        assert!(store
            .add_session(&SessionMeta {
                runtime: Default::default(),
                parent_session_id: None,
                id: "".into(),
                title: "t".into(),
                created_at: 1000,
                updated_at: 0,
                skill: None,
                creator: "user".into(),
                cwd: "/tmp".into(),
                project: None,
                project_name: None,
                mission_id: None,
                agents: Vec::new(),
                legacy: Default::default(),
                user_id: None,
                mac_account: None,
                compact_threshold: None,
                compact_focus: None,
                title_locked: false,
                withheld_tools: Vec::new(),
                model_fallback: None,
                effort: None,
                talk_mode: None,
                params: Default::default(),
            })
            .is_err());
    }

    #[test]
    fn test_add_message_creates_session_dir() {
        let (store, _dir) = temp_store();
        // add_chat_message should work even if add_session wasn't called
        store
            .add_chat_message(
                "auto-created",
                &ChatMsg {
                    run_id: None,
                    via: None,
                    via_note: None,
                    agent_id: "ling".into(),
                    from_id: "user".into(),
                    to_id: "ling".into(),
                    content: "hello".into(),
                    timestamp: 1000,
                    is_observation: false,
                    client_id: None,
                    failed: false,
                    images: Vec::new(),
                    place: None,
                    heard: false,
                    side: None,
                    offers: Vec::new(),
                    card: None,
                },
            )
            .unwrap();
        let history = store.get_chat_history("auto-created").unwrap();
        assert_eq!(history.len(), 1);
    }

    /// A session made only if new is made once: a second maker, or one that
    /// finds a file it cannot read, leaves what is kept as it is.
    #[test]
    fn a_session_made_if_new_never_writes_over_a_kept_one() {
        let (store, _dir) = temp_store();
        let mut meta = SessionMeta {
            id: "sess-day-2026-11-16".into(),
            ..Default::default()
        };
        meta.title = "first".into();
        assert!(store.add_session_if_new(&meta).unwrap());
        meta.title = "second".into();
        assert!(!store.add_session_if_new(&meta).unwrap());
        assert_eq!(
            store.get_session_meta(&meta.id).unwrap().unwrap().title,
            "first"
        );
        let yaml = store.session_dir(&meta.id).join("session.yaml");
        std::fs::write(&yaml, ": not yaml [").unwrap();
        assert!(!store.add_session_if_new(&meta).unwrap());
        assert_eq!(std::fs::read_to_string(&yaml).unwrap(), ": not yaml [");
    }

    /// The maker that lost the race reads the winner's session whole: the
    /// file is visible only once its content is in it.
    #[test]
    fn a_session_made_if_new_is_never_seen_half_made() {
        let (store, _dir) = temp_store();
        let barrier = std::sync::Barrier::new(2);
        let half_seen = std::sync::atomic::AtomicUsize::new(0);
        std::thread::scope(|scope| {
            for _ in 0..2 {
                let (store, barrier, half_seen) = (&store, &barrier, &half_seen);
                scope.spawn(move || {
                    for i in 0..300 {
                        let meta = SessionMeta {
                            id: format!("sess-race-{i}"),
                            title: "made".into(),
                            cwd: "/tmp".into(),
                            ..Default::default()
                        };
                        barrier.wait();
                        if !store.add_session_if_new(&meta).unwrap() {
                            let read = store.get_session_meta(&meta.id);
                            if !matches!(read, Ok(Some(ref m)) if m.title == "made") {
                                half_seen.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            }
                        }
                    }
                });
            }
        });
        assert_eq!(half_seen.into_inner(), 0);
    }
}
