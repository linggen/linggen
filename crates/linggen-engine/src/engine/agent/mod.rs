use crate::config::Config;
use crate::engine::agent::locks::LockManager;
use crate::engine::agent::record::{AgentSpec, AgentSpecFile};
use crate::engine::agent::registry::AgentRegistry;
use crate::engine::mission::MissionRegistry;
use crate::engine::model_choice;
use crate::engine::session_spec::{preset_of, Preset, SessionSpec};
use crate::engine::side::Side;
use turn_line::TurnLine;
use crate::engine::skill::SkillRegistry;
use crate::engine::{AgentEngine, AgentRole, EngineConfig, InterfaceMode, Plan};
use crate::provider::models::ModelManager;
use crate::state_fs::{SessionStore, StateFile, StateFs};
use crate::util::LockExt;

pub use crate::agent_ids::{COMPANION_AGENT_ID, LEAD_AGENT_ID};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use tokio::sync::{mpsc, Mutex, RwLock};
use tokio::time::Instant;
use tracing::{info, warn};

pub mod event;
pub mod locks;
pub mod met;
pub mod presence;
pub(crate) mod mac_input;
pub mod record;
pub mod registry;
pub mod runs;
pub mod runs_api;
pub mod turn_line;

pub use event::AgentEvent;
pub use crate::front::Front;
pub use presence::{Beat, Presence, PresenceBoard, USER_TURN_SURFACE};
pub use runs::{AgentRunRecord, AgentRunStatus, RunStore};

pub struct ProjectContext {
    pub agents: Mutex<HashMap<String, Arc<Mutex<AgentEngine>>>>,
    pub state_fs: StateFs,
}

pub struct AgentManager {
    config: RwLock<Config>,
    config_dir: Option<PathBuf>,
    pub projects: Mutex<HashMap<String, Arc<ProjectContext>>>,
    pub locks: Mutex<LockManager>,
    pub models: RwLock<Arc<ModelManager>>,
    /// Mission lookup. The daemon's loader implements it; editing and
    /// scheduling go through the loader the server holds, not through here.
    pub missions: Arc<dyn MissionRegistry>,
    pub skills: Arc<dyn SkillRegistry>,
    /// Agent specs by id. The daemon's disk loader implements it; the
    /// engine consults it whenever an agent needs to be resolved by id.
    pub agents: Arc<dyn AgentRegistry>,
    /// Global flat session store at `~/.linggen/sessions/`.
    pub global_sessions: &'static SessionStore,
    /// Live engines, one per (session, member agent, side of Ling). Private:
    /// engines are added by `get_or_create_session_agent` (the text side)
    /// and `voice_engine` (a live talk's), and removed only with their
    /// session (`remove_session_engine`). A change of settings, models or
    /// skills never drops them — it is `mark_settings_changed` /
    /// `mark_skills_changed`, and each engine reads it at its next turn.
    session_engines: Mutex<HashMap<(String, String, Side), Arc<Mutex<AgentEngine>>>>,
    /// Each session's turn lock: one turn of the text side runs at a time in
    /// a session, whichever member's. Held for the whole turn, taken before
    /// the engine's. A live talk does not hold it (`session_floors`).
    session_turns: std::sync::Mutex<HashMap<String, Arc<Mutex<()>>>>,
    /// Each session's floor: held by a live talk for its whole length, and
    /// by every turn that waits for one (`turn_line`).
    session_floors: std::sync::Mutex<HashMap<String, Arc<Mutex<()>>>>,
    working_places: Mutex<HashMap<String, HashMap<String, WorkingPlaceEntry>>>,
    cancelled_runs: Mutex<HashSet<String>>,
    /// Per-tool-block cancellation flags (block_id → AtomicBool).
    tool_cancel_flags: std::sync::Mutex<HashMap<String, Arc<AtomicBool>>>,
    events: mpsc::UnboundedSender<(AgentEvent, Option<String>)>,
    /// Pending plans awaiting user approval, keyed by "{project_root}|{session_id}|{agent_id}".
    pending_plans: Mutex<HashMap<String, PendingPlan>>,
    /// In-memory run store — replaces file-based RunStore. Shared across all operations.
    pub run_store: Arc<crate::engine::agent::RunStore>,
    /// Last activity time per agent, keyed by "{project_root}|{agent_id}".
    last_activity: Mutex<HashMap<String, Instant>>,
    /// Interface mode passed into every EngineConfig.
    interface_mode: InterfaceMode,
    /// Monotonic per-agent seq counter for short, memorable run ids
    /// (e.g. `ling01-…`, `ling02-…`); the suffix (`process_epoch`) keeps ids
    /// apart across restarts.
    run_id_counters: std::sync::Mutex<HashMap<String, u64>>,
    /// Live user-presence signal, fed by a throttled client beat
    /// (`POST /api/presence`) — only recency, focus, and a typing flag, never
    /// keystroke content — one reading per surface. Read by the `sense` tool.
    presence: std::sync::Mutex<PresenceBoard>,
    /// Sessions whose current turn was woken by an `agent_chat` — that turn may
    /// not emit another `agent_chat` (the one-hop loop-break; a fresh user
    /// message re-arms it). Turns serialize per session, so a session key is
    /// unambiguous.
    agent_chat_sessions: std::sync::Mutex<HashSet<String>>,
    /// The most recent top-level session per agent: `agent_id → (session_id,
    /// repo_path)`. Survives run completion (the run store is in-flight only), so
    /// `agent_chat` can deliver a message into the agent's current chat.
    latest_session_by_agent: std::sync::Mutex<HashMap<String, (String, String)>>,
    /// `config.pet.muted`, readable without the config lock — every spoken
    /// line checks it.
    pet_muted: AtomicBool,
    /// The open-network switch (`config.server.open_lan`), read at every
    /// request without the config lock.
    open_lan: AtomicBool,
    /// The model the latest sign-in made the default
    /// (`adopt_default_after_sign_in`), until the default changes again.
    signed_in_default: std::sync::Mutex<Option<String>>,
    /// `config.agent.daily_session`, readable without the config lock —
    /// her voice's fan-out, which is sync, reads it per line.
    daily_session: AtomicBool,
    /// How many times what engines read from outside themselves has changed
    /// since boot: the skills on disk or the settings and models. Only
    /// [`Self::mark_skills_changed`] and [`Self::mark_settings_changed`] move
    /// it; each engine compares it at its next turn and reads again
    /// (`read_changes_if_any`).
    changes_generation: std::sync::atomic::AtomicU64,
    /// Which agents appear only once met, and which have been
    /// (`met.rs`) — the one gate every surface asks.
    pub met: met::MetGate,
    /// Native sessions' background shells and subagents.
    pub background: crate::engine::background::Background,
    pub(crate) run_messages: std::sync::Mutex<std::collections::HashMap<String, Vec<String>>>,
    /// Runs' liveness: a run lives while its starter holds its `RunLife`.
    pub(crate) run_lives: std::sync::Mutex<HashMap<String, std::sync::Weak<()>>>,
}

/// A plan waiting for the person's decision, and the background-task ends
/// told to its agent meanwhile: they wait behind it, in order.
pub struct PendingPlan {
    pub plan: Plan,
    pub held: Vec<String>,
}

fn plan_key(project_root: &str, session_id: Option<&str>, agent_id: &str) -> String {
    format!("{}|{}|{}", project_root, session_id.unwrap_or("default"), agent_id)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkingPlaceEntry {
    pub repo_path: String,
    pub file_path: String,
    pub agent_id: String,
    pub run_id: Option<String>,
    pub last_modified: u64,
}

impl AgentManager {
    fn normalize_agent_id(agent_id: &str) -> String {
        agent_id.trim().to_lowercase()
    }

    fn canonical_project_root(project_root: &Path) -> PathBuf {
        crate::util::resolve_path(project_root)
    }

    fn model_override_for_agent(config: &Config, agent_id: &str) -> Option<String> {
        config
            .agents
            .iter()
            .find(|a| a.id.eq_ignore_ascii_case(agent_id))
            .and_then(|a| a.model.clone())
    }

    fn normalize_model_choice(raw: Option<String>) -> Option<String> {
        raw.and_then(|value| {
            let trimmed = value.trim();
            if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("inherit") {
                None
            } else {
                Some(trimmed.to_string())
            }
        })
    }

    /// The model an agent declares for itself and this machine can run: the
    /// config's override of it, else its frontmatter `model:`. `None`: it
    /// declares none (or an unusable one), so it takes what its asker gives —
    /// a Task child, the parent's model (`AgentEngine::run_as_child`) — or the
    /// routing default. The one place "does this agent declare a model" is
    /// decided; `resolve_model_id` starts from it.
    fn declared_model(
        config: &Config,
        models: &ModelManager,
        agent_id: &str,
        frontmatter_model: Option<String>,
    ) -> Option<String> {
        // 1. Config agent override
        if let Some(choice) =
            Self::normalize_model_choice(Self::model_override_for_agent(config, agent_id))
        {
            if let Ok(live) = model_choice::live(models, model_choice::Asker::Owner, &choice) {
                return Some(live);
            }
            warn!(
                "Agent override model '{}' not found in configured models; falling through",
                choice
            );
        }

        // 2. Frontmatter model
        if let Some(choice) = Self::normalize_model_choice(frontmatter_model) {
            if let Ok(live) = model_choice::live(models, model_choice::Asker::Owner, &choice) {
                return Some(live);
            }
            warn!(
                "Agent frontmatter model '{}' not found in configured models; falling through",
                choice
            );
        }
        None
    }

    /// Not asked through `model_choice::resolve`: this chain is what `resolve`
    /// starts from (the standing model it falls back to), so it cannot ask it.
    ///
    /// Resolve the model ID for an agent, using the following priority chain:
    /// 1. Config agent override (if exists in configured models)
    /// 2. Frontmatter model (if exists in configured models)
    /// 3. First model in routing.default_models
    /// 4. First configured model
    ///
    /// `skip_dead_auth` passes over a routing default whose credentials are
    /// absent; a session that may not switch models keeps it instead
    /// ([`Self::intended_model_id`]).
    fn resolve_model_id(
        config: &Config,
        models: &ModelManager,
        agent_id: &str,
        frontmatter_model: Option<String>,
        skip_dead_auth: bool,
    ) -> Result<String> {
        let model_ids: std::collections::HashSet<&str> =
            config.chat_models().map(|m| m.id.as_str()).collect();

        // 1 and 2: what the agent itself declares.
        if let Some(declared) = Self::declared_model(config, models, agent_id, frontmatter_model) {
            return Ok(declared);
        }

        // 3. First model in routing.default_models. Checked against the
        // ModelManager (not just config.models) so built-in models like
        // Linggen Cloud can be the default too. An entry whose credentials
        // are absent (signed-out cloud/ChatGPT) is passed over rather than
        // returned — a default that can only bail AUTH_REQUIRED must not
        // shadow a working model further down the chain. It is remembered,
        // though: if nothing else resolves, failing on it keeps the clear
        // sign-in message instead of "No models configured". With automatic
        // switching off, the configured fallbacks aren't standing candidates.
        let mut auth_dead_default: Option<String> = None;
        let chain = &config.routing.default_models;
        let use_fallbacks = config.routing.model_fallback;
        let candidates = if use_fallbacks { chain.as_slice() } else { &chain[..chain.len().min(1)] };
        for dm in candidates {
            if model_ids.contains(dm.as_str()) || model_choice::is_here(models, dm) {
                if !use_fallbacks || !skip_dead_auth || models.model_auth_ok(dm) {
                    return Ok(dm.clone());
                }
                if auth_dead_default.is_none() {
                    auth_dead_default = Some(dm.clone());
                }
                warn!(
                    "Default model '{}' has no usable credentials right now; falling through",
                    dm
                );
            }
        }

        // 4. First configured model
        if let Some(m) = config.chat_models().next() {
            return Ok(m.id.clone());
        }

        // Nothing else exists: hand back the auth-dead default so the turn
        // fails with its AUTH_REQUIRED sign-in message, not a config error.
        auth_dead_default
            .ok_or_else(|| anyhow::anyhow!(crate::cannot_run::NO_MODELS_CONFIGURED))
    }

    /// The model an agent runs on by its own chain, as a fresh engine of it
    /// would get (`resolve_model_id`) — for an engine reading it again.
    pub(crate) fn default_model_for(
        config: &Config,
        models: &ModelManager,
        agent_id: &str,
        frontmatter_model: Option<String>,
    ) -> Option<String> {
        let normalized = Self::normalize_agent_id(agent_id);
        Self::resolve_model_id(config, models, &normalized, frontmatter_model, true).ok()
    }

    /// `ling01-mh3k9x`: the agent's count this process, then the moment the
    /// process began (base 36). Rows keep a run's id (`ChatMsg::run_id`), so
    /// it must never repeat after a restart — the chat binds by it alone.
    fn make_run_id(&self, agent_id: &str) -> String {
        let mut counters = self.run_id_counters.lock_ok();
        let seq = counters.entry(agent_id.to_string()).or_insert(0);
        *seq += 1;
        format!("{}{:02}-{}", agent_id, *seq, process_epoch())
    }

    /// Build a fully-initialized `AgentEngine` for the given project + agent_id.
    ///
    /// Centralizes the construction sequence shared by
    /// `get_or_create_session_agent` and `spawn_delegation_engine`:
    ///
    /// 1. Resolve the agent spec and effective model id.
    /// 2. Build the engine with `EngineConfig::from_app_config(...)`.
    /// 3. Apply routing/spec setters and load skill metadata.
    ///
    /// Caching is the caller's responsibility — this helper never inserts into
    /// the project or session engine maps.
    ///
    /// `apply_delegation_depth=false` skips `set_delegation_depth(0, ...)` —
    /// used by `spawn_delegation_engine` whose caller chooses the depth.
    async fn build_engine_for_agent(
        self: &Arc<Self>,
        project_root: &Path,
        normalized_id: &str,
        apply_delegation_depth: bool,
    ) -> Result<AgentEngine> {
        let agent_spec = self
            .agents
            .find(project_root, normalized_id)
            .await?
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "Agent '{}' not found in {}/agents",
                    normalized_id,
                    project_root.display()
                )
            })?;

        let config = self.config.read().await.clone();
        let models = self.models.read().await.clone();
        let model_id = Self::resolve_model_id(
            &config,
            &models,
            normalized_id,
            agent_spec.spec.model.clone(),
            true,
        )?;
        let declares_own_model = Self::declared_model(
            &config,
            &models,
            normalized_id,
            agent_spec.spec.model.clone(),
        )
        .is_some();

        let mut engine = AgentEngine::new(
            EngineConfig::from_app_config(&config, project_root.to_path_buf(), self.interface_mode),
            models,
            model_id,
            AgentRole::Lead,
        )?;

        engine.declares_own_model = declares_own_model;
        engine.set_spec(
            normalized_id.to_string(),
            agent_spec.spec,
            agent_spec.system_prompt,
        );
        engine.set_manager_context(self.clone());
        if apply_delegation_depth {
            engine.set_delegation_depth(0, config.agent.max_delegation_depth);
        }
        engine.load_skill_tools(self.skills.as_ref()).await;
        // Skills, routing chain, models: the one reader, as every turn has it.
        engine.read_changes_if_any(self).await;
        engine
            .load_available_agents_metadata(self.agents.as_ref(), project_root)
            .await;
        // An agent not met yet is not one to hand work to.
        engine
            .available_agents_metadata
            .retain(|(name, _)| self.met.present(&Self::normalize_agent_id(name)));
        Ok(engine)
    }

    pub fn new(
        config: Config,
        config_dir: Option<PathBuf>,
        skills: Arc<dyn SkillRegistry>,
        agents: Arc<dyn AgentRegistry>,
        missions: Arc<dyn MissionRegistry>,
        interface_mode: InterfaceMode,
    ) -> (
        Arc<Self>,
        mpsc::UnboundedReceiver<(AgentEvent, Option<String>)>,
    ) {
        let (tx, rx) = mpsc::unbounded_channel();
        let models = Arc::new(ModelManager::new(config.models.clone(), &config.chatgpt_unticked));
        let pet_muted = AtomicBool::new(config.pet.muted);
        let open_lan = AtomicBool::new(config.server.open_lan);
        let daily_session = AtomicBool::new(config.agent.daily_session_enabled());
        crate::language::set_setting(config.language.clone());
        (
            Arc::new(Self {
                config: RwLock::new(config),
                config_dir,
                projects: Mutex::new(HashMap::new()),
                locks: Mutex::new(LockManager::new()),
                models: RwLock::new(models),
                missions,
                skills,
                agents,
                working_places: Mutex::new(HashMap::new()),
                cancelled_runs: Mutex::new(HashSet::new()),
                tool_cancel_flags: std::sync::Mutex::new(HashMap::new()),
                events: tx,
                pending_plans: Mutex::new(HashMap::new()),
                run_store: Arc::new(crate::engine::agent::RunStore::new()),
                last_activity: Mutex::new(HashMap::new()),
                interface_mode,
                global_sessions: SessionStore::global(),
                session_engines: Mutex::new(HashMap::new()),
                session_turns: std::sync::Mutex::new(HashMap::new()),
                session_floors: std::sync::Mutex::new(HashMap::new()),
                run_id_counters: std::sync::Mutex::new(HashMap::new()),
                presence: std::sync::Mutex::new(PresenceBoard::default()),
                agent_chat_sessions: std::sync::Mutex::new(HashSet::new()),
                latest_session_by_agent: std::sync::Mutex::new(HashMap::new()),
                pet_muted,
                open_lan,
                signed_in_default: std::sync::Mutex::new(None),
                daily_session,
                changes_generation: Default::default(),
                met: met::MetGate::new(crate::paths::met_dir(), || {
                    crate::account::resolve_token().is_some()
                }),
                background: Default::default(),
                run_messages: Default::default(),
                run_lives: Default::default(),
            }),
            rx,
        )
    }

    /// The skills on disk changed: every engine, live or cached, reads its
    /// skill list again at its next turn. No engine is dropped and none is
    /// waited on — a running turn keeps its engine and all it holds (what the
    /// person declined, its prompt, its plan) and stays the session's.
    /// Called only from the server's one follow-up, `skills_changed`.
    pub fn mark_skills_changed(&self) {
        self.mark_changed();
    }

    /// The config or the model list changed: every engine, live or cached,
    /// reads its limits, routing chain, models and default model again at
    /// its next turn — dropping none, as for skills. Called by
    /// `apply_config` and the server's `reload_models`, the two places the
    /// settings or models are replaced.
    pub fn mark_settings_changed(&self) {
        self.mark_changed();
    }

    fn mark_changed(&self) {
        self.changes_generation
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }

    /// Which change an engine's copies reflect (`mark_*_changed`).
    pub(crate) fn changes_generation(&self) -> u64 {
        self.changes_generation
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Whether the pet's voice is off on this machine.
    pub fn pet_muted(&self) -> bool {
        self.pet_muted.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Whether anyone on this network may come in without pairing
    /// (`config.server.open_lan`).
    pub fn open_lan(&self) -> bool {
        self.open_lan.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Turn the open-network switch on or off: the one writer. Saved with the
    /// config, and in force for the next request — no restart.
    pub async fn set_open_lan(&self, on: bool) -> Result<()> {
        let mut cfg = self.config.write().await;
        if cfg.server.open_lan != on {
            let mut next = cfg.clone();
            next.server.open_lan = on;
            next.save_runtime(self.config_dir.as_deref())?;
            *cfg = next;
        }
        self.open_lan.store(on, std::sync::atomic::Ordering::Relaxed);
        Ok(())
    }

    /// Whether the daily session is on (`config.agent.daily_session`),
    /// read without the config lock.
    pub fn daily_session(&self) -> bool {
        self.daily_session.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Turn the pet's voice off or on. Saved with the config — without
    /// rebuilding any engine, since nothing a session runs with depends on
    /// it — and announced to every surface.
    pub async fn set_pet_muted(&self, muted: bool) -> Result<()> {
        {
            let mut cfg = self.config.write().await;
            if cfg.pet.muted != muted {
                let mut next = cfg.clone();
                next.pet.muted = muted;
                next.save_runtime(self.config_dir.as_deref())?;
                *cfg = next;
            }
        }
        self.pet_muted
            .store(muted, std::sync::atomic::Ordering::Relaxed);
        let _ = self.events.send((AgentEvent::PetVoice { muted }, None));
        Ok(())
    }

    /// Set the apps the owner opened to agents outside Linggen
    /// (`Config::outside_apps`): the one writer. Saved with the config,
    /// without rebuilding any engine — the MCP door reads it at each call.
    pub async fn set_outside_apps(&self, apps: Vec<String>) -> Result<()> {
        let mut cfg = self.config.write().await;
        if cfg.outside_apps != apps {
            let mut next = cfg.clone();
            next.outside_apps = apps;
            next.save_runtime(self.config_dir.as_deref())?;
            *cfg = next;
        }
        Ok(())
    }

    pub fn register_tool_cancel_flag(&self, block_id: &str) -> Arc<AtomicBool> {
        let flag = Arc::new(AtomicBool::new(false));
        self.tool_cancel_flags
            .lock_ok()
            .insert(block_id.to_string(), Arc::clone(&flag));
        flag
    }

    pub fn clear_tool_cancel_flag(&self, block_id: &str) {
        self.tool_cancel_flags.lock_ok().remove(block_id);
    }

    /// Record a presence beat from a client surface. Carries no keystroke
    /// content — only recency, focus, and a typing flag. Each surface keeps its
    /// own reading (`presence.rs`), so one surface never overwrites another.
    pub fn update_presence(&self, beat: Beat) {
        let now = crate::util::now_ts_secs();
        let front = {
            let mut board = self.presence.lock_ok();
            board.record(beat, now);
            board.front(now)
        };
        crate::perception::stretch::observe(now, front);
    }

    /// The page in front of the person now — what a stretch of use is kept
    /// for (`perception::stretch`).
    pub fn presence_front(&self, now: u64) -> Option<Front> {
        self.presence.lock_ok().front(now)
    }

    /// Whether the person is at a page showing `app` now (`None`: the main
    /// page) — `PresenceBoard::at_page`.
    pub fn presence_at_page(&self, app: Option<&str>) -> bool {
        self.presence.lock_ok().at_page(app, crate::util::now_ts_secs())
    }

    /// A person who just typed to an agent is present, wherever they typed it.
    ///
    /// The beat above is sent by browser surfaces only, so a turn from a skill
    /// page, the phone, or any client that never beats used to read as "away" —
    /// and Yinyue heralded "their reply is ready" at someone watching it arrive
    /// (2026-09-10, chatting with Ling on the DJ page). A message is the least
    /// deniable presence signal there is: they typed it a moment ago. It is a
    /// surface of its own, aging out like any other.
    pub fn mark_user_turn_presence(&self) {
        let app = self.presence_snapshot().app;
        self.update_presence(Beat {
            surface: Some(USER_TURN_SURFACE.to_string()),
            focused: true,
            typing: true,
            idle_ms: 0,
            app,
        });
    }

    /// The person sent a turn in a coding tool outside Linggen (`host` from
    /// the MCP door's `x-linggen-turn`, `host_plugins::Host`).
    pub fn note_host_turn(&self, host: &str) -> bool {
        self.presence.lock_ok().record_host_turn(host, crate::util::now_ts_secs())
    }

    /// Where the person has been working outside Linggen lately.
    pub fn presence_elsewhere(&self) -> Vec<presence::HostActivity> {
        self.presence.lock_ok().elsewhere(crate::util::now_ts_secs())
    }

    /// The person's presence now — the most present live surface — for the
    /// `sense` tool and the herald watch.
    pub fn presence_snapshot(&self) -> Presence {
        self.presence.lock_ok().snapshot(crate::util::now_ts_secs())
    }

    /// Mark a session's current turn as woken by an `agent_chat` (loop-break).
    pub fn mark_agent_chat_session(&self, session_id: &str) {
        self.agent_chat_sessions
            .lock_ok()
            .insert(session_id.to_string());
    }

    /// Clear the agent_chat mark once the turn finishes.
    pub fn clear_agent_chat_session(&self, session_id: &str) {
        self.agent_chat_sessions.lock_ok().remove(session_id);
    }

    /// True while this session's current turn was woken by an `agent_chat` — the
    /// `agent_chat` tool refuses to relay onward, so the chain stops at one hop.
    pub fn is_agent_chat_session(&self, session_id: &str) -> bool {
        self.agent_chat_sessions.lock_ok().contains(session_id)
    }

    /// Record the agent's current top-level session (for `agent_chat` delivery).
    pub fn record_latest_session(&self, agent_id: &str, session_id: &str, repo_path: &str) {
        self.latest_session_by_agent.lock_ok().insert(
            agent_id.to_string(),
            (session_id.to_string(), repo_path.to_string()),
        );
    }

    /// The agent's most recent top-level `(session_id, repo_path)`, if any.
    pub fn latest_session(&self, agent_id: &str) -> Option<(String, String)> {
        self.latest_session_by_agent
            .lock_ok()
            .get(agent_id)
            .cloned()
    }

    pub async fn get_or_create_project(&self, root: PathBuf) -> Result<Arc<ProjectContext>> {
        let root = root
            .canonicalize()
            .map_err(|e| anyhow::anyhow!("Invalid project path: {}", e))?;
        let mut projects = self.projects.lock().await;
        let key = root.to_string_lossy().to_string();
        if let Some(ctx) = projects.get(&key) {
            return Ok(ctx.clone());
        }

        let state_fs = StateFs::new(root.clone());
        let ctx = Arc::new(ProjectContext {
            agents: Mutex::new(HashMap::new()),
            state_fs,
        });

        projects.insert(key, ctx.clone());
        Ok(ctx)
    }

    /// Get or create `agent_id`'s engine in a session — one per member, its
    /// text side. The session's turn lock (`session_turn`) keeps two from
    /// running at once; each member keeps its own cached thread, prompt and
    /// model.
    pub async fn get_or_create_session_agent(
        self: &Arc<Self>,
        session_id: &str,
        project_root: &PathBuf,
        agent_id: &str,
    ) -> Result<Arc<Mutex<AgentEngine>>> {
        self.engine_of(session_id, project_root, agent_id, Side::Text).await
    }

    /// The engine of `agent_id`'s voice in a session: a live talk's own,
    /// held for the whole talk beside the text side's, with its own cached
    /// prompt. Every row it saves is the voice's. Called by the talk alone
    /// (`server::live_talk::turn`; lock: `voice_engine_is_the_talks_alone`).
    pub async fn voice_engine(
        self: &Arc<Self>,
        session_id: &str,
        project_root: &PathBuf,
        agent_id: &str,
    ) -> Result<Arc<Mutex<AgentEngine>>> {
        self.engine_of(session_id, project_root, agent_id, Side::Voice).await
    }

    /// One side's engine of a member in a session, built at first use.
    async fn engine_of(
        self: &Arc<Self>,
        session_id: &str,
        project_root: &PathBuf,
        agent_id: &str,
        side: Side,
    ) -> Result<Arc<Mutex<AgentEngine>>> {
        let normalized_id = Self::normalize_agent_id(agent_id);
        // Before the cached engine: the account may have left since.
        self.refuse_signed_out(&normalized_id)?;
        let key = (session_id.to_string(), normalized_id.clone(), side);
        if let Some(engine) = self.session_engines.lock().await.get(&key) {
            return Ok(engine.clone());
        }

        // A session pinned to a workspace (a mission's, an agent run's)
        // wins over the caller's guess: the UI routes into a fresh mission
        // session before the scheduler dispatches, and the engine must
        // stand where the mission does.
        let meta = self
            .global_sessions
            .get_session_meta(session_id)
            .ok()
            .flatten();
        // The lowest point every native turn passes: an old Claude session
        // (2.5.1, hosted by the retired Claude Agent SDK) is a read-only
        // record and never gets an engine, whichever door a turn came by.
        refuse_foreign_runtime(meta.as_ref())?;
        let pinned_root = meta
            .as_ref()
            .filter(|m| matches!(m.creator.as_str(), "mission" | "agent" | "external"))
            .map(|m| m.cwd.as_str())
            .map(|cwd| crate::util::resolve_path(std::path::Path::new(cwd)));
        let project_root =
            pinned_root.unwrap_or_else(|| Self::canonical_project_root(project_root));
        let mut engine = self
            .build_engine_for_agent(&project_root, &normalized_id, true)
            .await?;
        engine.side = side;

        // Apply any per-session compact config persisted in session.yaml so a
        // skill's previously-set threshold + focus survive engine restart
        // without needing to be re-pushed on every iframe mount.
        if let Some(meta) = &meta {
            engine.set_compaction(meta.compact_threshold, meta.compact_focus.clone());
            let creator = meta.creator.clone();
            engine.respec(|spec| spec.creator = Some(creator));
            // An `agent_run` delegate keeps its toolset and its caller in its
            // record, and no door restores them for a turn the engine starts
            // (a restart's continue turn, a task's end): an engine rebuilt
            // since the run began is given them here, once, at its birth.
            // Every other kind of session is set by the door of each turn.
            if preset_of(meta) == Preset::Delegate {
                let kept = SessionSpec::of(meta);
                engine.respec(|spec| *spec = kept);
            }
        }

        let agent = Arc::new(Mutex::new(engine));
        // Re-check under lock to handle concurrent creation race.
        // If another task created the engine while we were building ours, use theirs.
        let mut engines = self.session_engines.lock().await;
        if let Some(existing) = engines.get(&key) {
            return Ok(existing.clone());
        }
        engines.insert(key, agent.clone());
        Ok(agent)
    }

    /// Every member's live text engine in a session: what a change to the
    /// session pushes into. A live talk's own engine (`voice_engine`) is not
    /// among them, and needs none of it pushed:
    /// - it is locked for the whole talk, so a push would wait for the hang-up;
    /// - grants it pulls: every call reads the session's table again first
    ///   (`sync_session_grants` in `tool_exec`), so a grant made mid-talk
    ///   holds at its next call (system test `a_grant_made_mid_talk_holds_at_the_voices_next_call`);
    /// - it keeps no thread (its opening reads the file) and never compacts,
    ///   so a Clear, a compaction or a compaction setting has nothing in it
    ///   to change;
    /// - its turn's settings (level, place, folder) are read at its door as
    ///   the talk opens; a `cd` the text side makes moves only the text
    ///   engine, as it does for every engine (`Tools::cwd` is the engine's).
    pub async fn session_engines_of(&self, session_id: &str) -> Vec<Arc<Mutex<AgentEngine>>> {
        self.session_engines
            .lock()
            .await
            .iter()
            .filter(|((sid, _, side), _)| sid == session_id && *side == Side::Text)
            .map(|(_, e)| e.clone())
            .collect()
    }

    /// Put a live engine in a session, as `get_or_create_session_agent` does.
    #[cfg(test)]
    pub(crate) async fn insert_session_engine(
        &self,
        session_id: &str,
        agent_id: &str,
        engine: Arc<Mutex<AgentEngine>>,
    ) {
        self.session_engines
            .lock()
            .await
            .insert((session_id.to_string(), agent_id.to_string(), Side::Text), engine);
    }

    /// Remove a session's engines when the session is deleted.
    pub async fn remove_session_engine(&self, session_id: &str) {
        self.session_engines
            .lock()
            .await
            .retain(|(sid, _, _), _| sid != session_id);
        self.session_turns.lock_ok().remove(session_id);
        self.session_floors.lock_ok().remove(session_id);
    }

    /// The session's line of turns (`turn_line`). A turn — any member's,
    /// from any path — holds its turn lock from start to end, so two never
    /// run at once in a session; all but a person's typed words wait for a
    /// live talk too.
    pub fn session_turn(&self, session_id: &str) -> TurnLine {
        TurnLine {
            floor: self.session_floor(session_id),
            turn: self.session_turns.lock_ok().entry(session_id.to_string()).or_default().clone(),
        }
    }

    /// The session's floor, which a live talk holds for its whole length
    /// (`server::live_talk::turn`); every other turn reaches it through
    /// [`Self::session_turn`].
    pub fn session_floor(&self, session_id: &str) -> Arc<Mutex<()>> {
        self.session_floors.lock_ok().entry(session_id.to_string()).or_default().clone()
    }

    /// A held or reserved turn lock means the session's turn line is not
    /// empty: the text side's; a live talk is not a turn of it.
    pub fn has_pending_turn(&self, session_id: &str) -> bool {
        let turns = self.session_turns.lock_ok();
        turns.get(session_id).is_some_and(|turn| turn.try_lock().is_err())
    }

    /// Every session whose turn line is not empty now.
    pub fn sessions_with_pending_turn(&self) -> Vec<String> {
        let turns = self.session_turns.lock_ok();
        turns
            .iter()
            .filter(|(_, turn)| turn.try_lock().is_err())
            .map(|(sid, _)| sid.clone())
            .collect()
    }

    /// Fraction of its soft context limit a session's **live** thread is
    /// using — the fullest member's — or `None` when no member has a cached
    /// engine idle enough to read (mid-turn engines are locked). Yinyue's
    /// rolling-session resolver reads this to decide when to roll to a
    /// fresh segment instead of compacting a long companion thread.
    pub async fn session_context_fraction(&self, session_id: &str) -> Option<f32> {
        let mut most: Option<f32> = None;
        for engine_arc in self.session_engines_of(session_id).await {
            let Ok(engine) = engine_arc.try_lock() else {
                continue;
            };
            let limit = engine.context_soft_token_limit();
            if limit == 0 {
                continue;
            }
            let f = engine.accumulated_token_estimate as f32 / limit as f32;
            most = Some(most.map_or(f, |m| m.max(f)));
        }
        most
    }

    /// Apply a runtime path-mode grant to the live engine for a session.
    ///
    /// Returns true if a live engine was found and mutated, false otherwise
    /// (caller still owns the disk write — this only propagates the change
    /// into the running engine so subsequent permission checks see it
    /// without a reload). Mirrors the in-memory mutation the consent flow
    /// performs at `tool_exec.rs:387` so out-of-band PATCHes from skill
    /// iframes are observed by the same agent without a session restart.
    pub async fn apply_runtime_grant(
        &self,
        session_id: &str,
        path: &str,
        mode: crate::engine::permission::PermissionMode,
    ) -> bool {
        let engines = self.session_engines_of(session_id).await;
        for engine_arc in &engines {
            let mut engine = engine_arc.lock().await;
            if engine.session_permissions.place.is_none() {
                engine.session_permissions.set_path_mode(path, mode);
                engine.sync_session_grants();
            }
        }
        !engines.is_empty()
    }

    /// Take back the grant on exactly `path` in every live engine of
    /// `session_id` (the session's own place), as [`Self::apply_runtime_grant`]
    /// adds one: the disk file alone would leave a running engine's copy.
    pub async fn remove_runtime_grant(&self, session_id: &str, path: &str) {
        for engine_arc in &self.session_engines_of(session_id).await {
            let mut engine = engine_arc.lock().await;
            if engine.session_permissions.place.is_none()
                && engine.session_permissions.remove_path_mode(path)
            {
                engine.sync_session_grants();
            }
        }
    }

    /// Create a fresh, uncached `AgentEngine` for a single delegation call.
    ///
    /// Unlike `get_or_create_session_agent`, the returned engine is **not** cached.  It is intended for one-shot delegation tasks that run concurrently — each
    /// spawned delegation gets its own engine instance, avoiding the lock contention / deadlock
    /// that would occur if two delegations tried to share a single `Arc<Mutex<AgentEngine>>`.
    pub async fn spawn_delegation_engine(
        self: &Arc<Self>,
        project_root: &PathBuf,
        agent_id: &str,
    ) -> Result<AgentEngine> {
        let project_root = Self::canonical_project_root(project_root);
        let normalized_id = Self::normalize_agent_id(agent_id);
        // Skip set_delegation_depth — the caller (run_delegation) sets the
        // depth + max_depth itself based on the parent engine's depth.
        self.build_engine_for_agent(&project_root, &normalized_id, false)
            .await
    }

    pub async fn is_path_allowed(
        &self,
        project_root: &PathBuf,
        agent_id: &str,
        path: &str,
    ) -> bool {
        // Important: do NOT lock a live agent engine here.
        // `write_file` is called while the engine mutex is already held by run_agent_loop,
        // and re-locking that same engine causes a deadlock.
        // All paths are currently allowed (no per-agent path restrictions).
        let _ = (project_root, agent_id, path);
        true
    }

    /// The agents that are here: every installed spec, less the ones that
    /// appear only once met and have not been (`met.rs`). The listing every
    /// surface reads — the agent list, the `@` picker, the settings editor.
    pub async fn list_agent_specs(&self, project_root: &Path) -> Result<Vec<AgentSpecFile>> {
        let mut specs = self.agents.list(project_root).await?;
        specs.retain(|s| self.met.present(&s.agent_id));
        Ok(specs)
    }

    pub async fn list_agents(&self, project_root: &PathBuf) -> Result<Vec<AgentSpec>> {
        let mut out = Vec::new();
        for entry in self.list_agent_specs(project_root).await? {
            out.push(entry.spec);
        }
        Ok(out)
    }

    /// Every `(agent id, name)` a leading `@name` may address — ids, spec
    /// names and declared aliases of the agents a person may address.
    pub async fn mention_names(&self, project_root: &Path) -> Vec<(String, String)> {
        let Ok(specs) = self.list_agent_specs(project_root).await else {
            return Vec::new();
        };
        specs
            .iter()
            .flat_map(|s| {
                s.mention_names()
                    .into_iter()
                    .map(|n| (s.agent_id.clone(), n.to_string()))
            })
            .collect()
    }

    /// The model `agent_id` runs on by its own chain (config override,
    /// frontmatter, routing default) — what a fresh engine of it gets.
    pub async fn agent_model_id(&self, project_root: &Path, agent_id: &str) -> Option<String> {
        let normalized = Self::normalize_agent_id(agent_id);
        let spec = self.agents.find(project_root, &normalized).await.ok()??;
        let config = self.config.read().await.clone();
        let models = self.models.read().await.clone();
        Self::resolve_model_id(&config, &models, &normalized, spec.spec.model.clone(), true).ok()
    }

    /// [`Self::agent_model_id`] without passing over a routing default whose
    /// sign-in is missing: the model the agent is meant to run on. A session
    /// that may not switch models takes it, so a dead credential fails the
    /// turn on that model, named — not on the next one down the chain.
    pub async fn intended_model_id(&self, project_root: &Path, agent_id: &str) -> Option<String> {
        let normalized = Self::normalize_agent_id(agent_id);
        let spec = self.agents.find(project_root, &normalized).await.ok()??;
        let config = self.config.read().await.clone();
        let models = self.models.read().await.clone();
        Self::resolve_model_id(
            &config,
            &models,
            &normalized,
            spec.spec.model.clone(),
            false,
        )
        .ok()
    }

    /// Resolve the skill's declared model, below the configured agent override
    /// and above the chat chain. An unavailable choice leaves the default alone.
    pub async fn app_model_id(&self, agent_id: &str, skill: &crate::engine::skill::Skill, may_switch: bool) -> Option<String> {
        let config = self.get_config_snapshot().await;
        let choice = skill.model.as_ref()?;
        let models = self.models.read().await;
        if may_switch && !models.model_auth_ok(choice) {
            return None;
        }
        Self::resolve_model_id(&config, &models, agent_id, Some(choice.clone()), may_switch).ok()
    }

    pub async fn agent_exists(&self, project_root: &Path, agent_id: &str) -> bool {
        matches!(self.agents.find(project_root, agent_id).await, Ok(Some(_)))
    }

    pub async fn invalidate_agent_cache(
        &self,
        project_root: &PathBuf,
        agent_id: Option<&str>,
    ) -> Result<()> {
        let project_root = Self::canonical_project_root(project_root);
        let key = project_root.to_string_lossy().to_string();
        let ctx = {
            let projects = self.projects.lock().await;
            projects.get(&key).cloned()
        };
        let Some(ctx) = ctx else {
            return Ok(());
        };

        let mut agents = ctx.agents.lock().await;
        if let Some(agent_id) = agent_id {
            let normalized = Self::normalize_agent_id(agent_id);
            agents.remove(&normalized);
            info!("Invalidated cached agent '{}' for {}", normalized, key);
        } else {
            agents.clear();
            info!("Invalidated all cached agents for {}", key);
        }
        Ok(())
    }

    pub async fn upsert_working_place(
        &self,
        repo_path: &str,
        agent_id: &str,
        file_path: &str,
        run_id: Option<String>,
    ) {
        let now = crate::util::now_ts_secs();
        let entry = WorkingPlaceEntry {
            repo_path: repo_path.to_string(),
            file_path: file_path.to_string(),
            agent_id: agent_id.to_string(),
            run_id,
            last_modified: now,
        };
        let mut places = self.working_places.lock().await;
        let repo = places.entry(repo_path.to_string()).or_default();
        // Key by run_id when available to avoid collision when the same agent runs
        // in multiple sessions simultaneously.
        let key = entry.run_id.as_deref().unwrap_or(agent_id).to_string();
        repo.insert(key, entry);
    }

    /// A run's working paths are kept per run and cleared when that run ends.
    pub async fn clear_working_place_for_run(&self, run_id: &str) {
        let mut places = self.working_places.lock().await;
        let repos: Vec<String> = places.keys().cloned().collect();
        for repo in repos {
            if let Some(repo_map) = places.get_mut(&repo) {
                repo_map.retain(|_, entry| entry.run_id.as_deref() != Some(run_id));
                if repo_map.is_empty() {
                    places.remove(&repo);
                }
            }
        }
    }

    pub async fn list_working_places_for_repo(&self, repo_path: &str) -> Vec<WorkingPlaceEntry> {
        let places = self.working_places.lock().await;
        places
            .get(repo_path)
            .map(|repo| repo.values().cloned().collect())
            .unwrap_or_default()
    }

    pub async fn get_config_snapshot(&self) -> Config {
        self.config.read().await.clone()
    }

    /// A sign-in was made: when the default model cannot run now and the
    /// sign-in makes another ready, that one becomes the default (saved and
    /// applied like any config change). Returns the new default, which a
    /// page tells as one line (`signed_in_default`). A default that can run
    /// stays. The decision is `model_choice::after_sign_in`; this applies it.
    pub async fn adopt_default_after_sign_in(
        &self,
        signed_in: crate::config::SignIn,
    ) -> Option<String> {
        // Each sign-in tells its own outcome: an earlier line does not stand
        // for this one.
        *self.signed_in_default.lock_ok() = None;
        let mut config = self.get_config_snapshot().await;
        let chosen = {
            let models = self.models.read().await;
            let default = config.routing.default_models.first().map(String::as_str);
            model_choice::after_sign_in(&models, default, signed_in)?
        };
        config.make_default(&chosen);
        if let Err(e) = self.apply_config(config).await {
            warn!("A sign-in made {chosen} ready, but the default could not be saved: {e}");
            return None;
        }
        *self.signed_in_default.lock_ok() = Some(chosen.clone());
        Some(chosen)
    }

    /// The model a sign-in made the default, while it still is the default
    /// (`adopt_default_after_sign_in`): what a page tells in one line.
    pub async fn signed_in_default(&self) -> Option<String> {
        let made = self.signed_in_default.lock_ok().clone()?;
        let config = self.config.read().await;
        (config.routing.default_models.first() == Some(&made)).then_some(made)
    }

    pub async fn apply_config(&self, new_config: Config) -> Result<()> {
        new_config.validate()?;
        // Write to disk first — if this fails, in-memory state remains unchanged.
        new_config.save_runtime(self.config_dir.as_deref())?;
        let new_models = Arc::new(ModelManager::new(new_config.models.clone(), &new_config.chatgpt_unticked));
        *self.models.write().await = new_models;
        crate::language::set_setting(new_config.language.clone());
        crate::provider::set_first_event_timeout(new_config.routing.first_event_timeout_secs);
        *self.config.write().await = new_config.clone();
        self.daily_session.store(
            new_config.agent.daily_session_enabled(),
            std::sync::atomic::Ordering::Relaxed,
        );
        let was_muted = self
            .pet_muted
            .swap(new_config.pet.muted, std::sync::atomic::Ordering::Relaxed);
        if was_muted != new_config.pet.muted {
            let _ = self.events.send((
                AgentEvent::PetVoice {
                    muted: new_config.pet.muted,
                },
                None,
            ));
        }

        // Apply log level change at runtime.
        if let Some(ref level) = new_config.logging.level {
            crate::logging::set_log_level(level);
        }

        // Project-level cached agents are rebuilt on next use; session
        // engines are kept — each reads the new settings at its next turn.
        let keys: Vec<String> = {
            let projects = self.projects.lock().await;
            projects.keys().cloned().collect()
        };
        for key in keys {
            let root = PathBuf::from(&key);
            let _ = self.invalidate_agent_cache(&root, None).await;
        }
        self.mark_settings_changed();

        let _ = self.events.send((AgentEvent::StateUpdated, None));
        Ok(())
    }

    /// Persist a chat message to the global flat session store.
    pub async fn add_chat_message(
        &self,
        _ws_root: &std::path::Path,
        session_id: &str,
        msg: &crate::state_fs::sessions::ChatMsg,
    ) {
        if let Err(e) = self.global_sessions.add_chat_message(session_id, msg) {
            tracing::warn!("Failed to persist chat message: {}", e);
        }
    }

    pub async fn send_event(&self, event: AgentEvent, session_id: Option<String>) {
        let _ = self.events.send((event, session_id));
    }

    /// A new plan replaces the old one; ends already held keep waiting.
    pub async fn set_pending_plan(
        &self,
        project_root: &str,
        agent_id: &str,
        session_id: Option<&str>,
        plan: Plan,
    ) {
        let key = plan_key(project_root, session_id, agent_id);
        let mut plans = self.pending_plans.lock().await;
        match plans.get_mut(&key) {
            Some(pending) => pending.plan = plan,
            None => {
                plans.insert(key, PendingPlan { plan, held: Vec::new() });
            }
        }
    }

    /// Hold `notice` behind the agent's pending plan in this session. Gives
    /// it back when no plan waits, so the caller tells it now.
    pub async fn hold_behind_plan(&self, session_id: &str, agent_id: &str, notice: String) -> Option<String> {
        let suffix = format!("|{session_id}|{agent_id}");
        let mut plans = self.pending_plans.lock().await;
        let Some(pending) = plans.iter_mut().find(|(key, _)| key.ends_with(&suffix)) else {
            return Some(notice);
        };
        pending.1.held.push(notice);
        None
    }

    /// Take the plan for the person's decision, with the ends held behind it.
    pub async fn take_pending_plan(
        &self,
        project_root: &str,
        agent_id: &str,
        session_id: Option<&str>,
    ) -> Option<PendingPlan> {
        let key = plan_key(project_root, session_id, agent_id);
        self.pending_plans.lock().await.remove(&key)
    }

    /// The person moved on without deciding: the agent's plans in this
    /// session stop waiting. Returns the ends they held, in order.
    pub async fn drop_pending_plans(&self, session_id: &str, agent_id: &str) -> Vec<String> {
        let suffix = format!("|{session_id}|{agent_id}");
        let mut plans = self.pending_plans.lock().await;
        let keys: Vec<String> = plans.keys().filter(|key| key.ends_with(&suffix)).cloned().collect();
        keys.iter().filter_map(|key| plans.remove(key)).flat_map(|p| p.held).collect()
    }

    /// The session is gone: its plans and what they held go with it.
    pub async fn forget_session_plans(&self, session_id: &str) {
        let infix = format!("|{session_id}|");
        self.pending_plans.lock().await.retain(|key, _| !key.contains(&infix));
    }

    /// Edit the plan_text and summary of a pending plan in-place.
    /// Returns the updated plan, or `None` if the in-memory map has no entry
    /// (e.g. after daemon restart — caller should fall back to session-history
    /// recovery).
    pub async fn edit_pending_plan(
        &self,
        project_root: &str,
        agent_id: &str,
        session_id: Option<&str>,
        text: &str,
    ) -> Option<Plan> {
        let key = plan_key(project_root, session_id, agent_id);
        let mut plans = self.pending_plans.lock().await;
        let plan = &mut plans.get_mut(&key)?.plan;
        plan.set_plan_text(text);
        Some(plan.clone())
    }

    /// Record that an agent performed activity (finished run, received message, etc.)
    pub async fn update_agent_activity(&self, project_root: &str, agent_id: &str) {
        let key = format!("{}|{}", project_root, agent_id);
        self.last_activity.lock().await.insert(key, Instant::now());
    }

    pub async fn sync_world_state(&self, project_root: &Path) -> Result<()> {
        let project_root = project_root
            .canonicalize()
            .unwrap_or_else(|_| project_root.to_path_buf());
        let ctx = self.get_or_create_project(project_root.clone()).await?;
        let tasks = ctx.state_fs.list_tasks()?;
        // All agents are patch-capable; pick the first.
        let patch_agent_id = self
            .list_agent_specs(&project_root)
            .await?
            .into_iter()
            .next()
            .map(|entry| entry.agent_id);

        let active_patch_task = tasks.iter().find(|(meta, _)| match meta {
            StateFile::CoderTask {
                status,
                assigned_to,
                ..
            } => {
                status == "active"
                    && patch_agent_id
                        .as_ref()
                        .map(|agent_id| assigned_to == agent_id)
                        .unwrap_or(false)
            }
            _ => false,
        });

        if let Some((StateFile::CoderTask { id, .. }, body)) = active_patch_task {
            let Some(patch_agent_id) = patch_agent_id else {
                return Ok(());
            };
            // Drop the agents-map guard before waiting on the engine (held
            // for a whole turn).
            let worker = ctx.agents.lock().await.get(&patch_agent_id).cloned();
            if let Some(worker) = worker {
                let mut engine = worker.lock().await;
                let current_task = engine.get_task();
                if current_task.as_deref() != Some(body) {
                    tracing::info!("Syncing active task {} to {} agent", id, patch_agent_id);
                    engine.set_task(body.clone());
                    let _ = self.events.send((
                        AgentEvent::TaskUpdate {
                            agent_id: patch_agent_id,
                            task: body.clone(),
                        },
                        None,
                    ));
                }
            }
        }

        Ok(())
    }
}

/// An old Claude session (`SessionMeta::is_old_claude`) has no engine:
/// this is the one check every turn passes. The doors before it refuse
/// early with `server::old_claude::READ_ONLY`.
fn refuse_foreign_runtime(meta: Option<&crate::state_fs::sessions::SessionMeta>) -> Result<()> {
    if let Some(meta) = meta.filter(|m| m.is_old_claude()) {
        anyhow::bail!(
            "Session {} is an old Claude session: read-only.",
            meta.id
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::AgentManager;

    #[test]
    fn no_native_engine_is_built_for_a_claude_session() {
        let claude = crate::state_fs::sessions::SessionMeta {
            runtime: crate::state_fs::sessions::SessionRuntime::ClaudeAgentSdk,
            ..Default::default()
        };
        assert!(super::refuse_foreign_runtime(Some(&claude)).is_err());
        let native = crate::state_fs::sessions::SessionMeta::default();
        assert!(super::refuse_foreign_runtime(Some(&native)).is_ok());
        assert!(super::refuse_foreign_runtime(None).is_ok());
    }

    /// Rule: a sign-in whose model can run, with a default that cannot, makes
    /// that model the default — saved, the chain behind it kept; a second
    /// sign-in with the default now ready changes nothing.
    #[tokio::test]
    async fn a_sign_in_makes_the_first_ready_model_the_default() {
        let _board = crate::provider::models::board_test_guard();
        let dir = tempfile::tempdir().unwrap();
        let keyed: crate::config::ModelConfig = serde_json::from_value(serde_json::json!({
            "id": "adopt-keyed", "provider": "openai",
            "url": "https://api.acme.example/v1", "model": "k", "api_key": "k",
        }))
        .unwrap();
        let mut config = crate::config::Config::default();
        config.models = vec![keyed];
        // Fresh install: Linggen Cloud, which the test home is signed out of.
        config.routing.default_models = vec![crate::provider::models::LINGGEN_CLOUD_MODEL_ID.into()];
        let empty = || std::sync::Arc::new(crate::engine::test_registries::Empty);
        let (manager, _events) = AgentManager::new(
            config,
            Some(dir.path().to_path_buf()),
            empty(),
            empty(),
            empty(),
            crate::engine::InterfaceMode::Web,
        );
        let said = manager.adopt_default_after_sign_in(crate::config::SignIn::Key).await;
        assert_eq!(said.as_deref(), Some("adopt-keyed"));
        assert_eq!(manager.signed_in_default().await.as_deref(), Some("adopt-keyed"));
        let chain = manager.get_config_snapshot().await.routing.default_models;
        assert_eq!(chain, ["adopt-keyed"], "sign-in does not add a fallback");
        let saved = std::fs::read_to_string(crate::config::Config::runtime_config_path(Some(dir.path()))).unwrap();
        assert!(saved.contains("adopt-keyed"), "{saved}");
        assert_eq!(manager.adopt_default_after_sign_in(crate::config::SignIn::Key).await, None);
        assert_eq!(manager.signed_in_default().await, None, "the earlier line does not stand");
    }

    #[test]
    fn normalize_model_choice_treats_inherit_as_none() {
        assert_eq!(AgentManager::normalize_model_choice(None), None);
        assert_eq!(
            AgentManager::normalize_model_choice(Some("inherit".to_string())),
            None
        );
        assert_eq!(
            AgentManager::normalize_model_choice(Some("  InHeRiT ".to_string())),
            None
        );
        assert_eq!(
            AgentManager::normalize_model_choice(Some(" local_ollama ".to_string())),
            Some("local_ollama".to_string())
        );
    }

    /// An agent's own model named by a retired built-in id runs as its
    /// successor, as a chat's, a companion's and a mission's do.
    #[test]
    fn a_retired_agent_model_runs_as_its_successor() {
        let models = crate::provider::models::ModelManager::new_with_credentials(
            vec![],
            &crate::credentials::Credentials::default(),
        );
        let config = crate::config::Config::default();
        let chosen =
            AgentManager::resolve_model_id(&config, &models, "ling", Some("gpt-6-sol".into()), true)
                .unwrap();
        assert_eq!(chosen, "gpt-6.2-sol");
    }
}

#[cfg(test)]
mod plan_hold_tests {
    use super::*;

    fn manager() -> Arc<AgentManager> {
        AgentManager::new(
            Config::default(),
            None,
            Arc::new(crate::engine::test_registries::Empty),
            Arc::new(crate::engine::test_registries::Empty),
            Arc::new(crate::engine::test_registries::Empty),
            InterfaceMode::Web,
        )
        .0
    }

    fn plan(summary: &str) -> Plan {
        Plan {
            summary: summary.into(),
            status: crate::engine::PlanStatus::Planned,
            plan_text: String::new(),
            items: Vec::new(),
        }
    }

    /// Ends wait behind a pending plan in order, for that agent only; a new
    /// plan keeps them; the take hands them over with the plan, and an end
    /// after the take is told at once — never stranded.
    #[tokio::test]
    async fn held_task_ends_are_released_in_order_once() {
        let m = manager();
        assert_eq!(m.hold_behind_plan("s", "ling", "early".into()).await.as_deref(), Some("early"));
        m.set_pending_plan("/r", "ling", Some("s"), plan("one")).await;
        assert!(m.hold_behind_plan("s", "ling", "first".into()).await.is_none());
        assert_eq!(m.hold_behind_plan("s", "yinyue", "hers".into()).await.as_deref(), Some("hers"));
        assert_eq!(m.hold_behind_plan("t", "ling", "elsewhere".into()).await.as_deref(), Some("elsewhere"));
        m.set_pending_plan("/r", "ling", Some("s"), plan("two")).await;
        assert!(m.hold_behind_plan("s", "ling", "second".into()).await.is_none());
        let taken = m.take_pending_plan("/r", "ling", Some("s")).await.unwrap();
        assert_eq!(taken.plan.summary, "two");
        assert_eq!(taken.held, ["first", "second"]);
        assert!(m.take_pending_plan("/r", "ling", Some("s")).await.is_none());
        assert_eq!(m.hold_behind_plan("s", "ling", "late".into()).await.as_deref(), Some("late"));
    }

    /// Moving on drops the agent's plan and hands back what it held; a
    /// deleted session's plans go untold.
    #[tokio::test]
    async fn moving_on_or_deleting_lets_go_of_the_plan() {
        let m = manager();
        m.set_pending_plan("/r", "ling", Some("s"), plan("one")).await;
        m.hold_behind_plan("s", "ling", "first".into()).await;
        assert_eq!(m.drop_pending_plans("s", "ling").await, ["first"]);
        assert!(m.drop_pending_plans("s", "ling").await.is_empty());
        assert_eq!(m.hold_behind_plan("s", "ling", "next".into()).await.as_deref(), Some("next"));

        m.set_pending_plan("/r", "ling", Some("s"), plan("a")).await;
        m.set_pending_plan("/r", "yinyue", Some("s"), plan("b")).await;
        m.set_pending_plan("/r", "ling", Some("t"), plan("c")).await;
        m.forget_session_plans("s").await;
        assert!(m.take_pending_plan("/r", "ling", Some("s")).await.is_none());
        assert!(m.take_pending_plan("/r", "yinyue", Some("s")).await.is_none());
        assert!(m.take_pending_plan("/r", "ling", Some("t")).await.is_some());
    }
}

#[cfg(test)]
mod pet_voice_tests {
    use super::*;

    fn manager() -> Arc<AgentManager> {
        AgentManager::new(
            Config::default(),
            None,
            Arc::new(crate::engine::test_registries::Empty),
            Arc::new(crate::engine::test_registries::Empty),
            Arc::new(crate::engine::test_registries::Empty),
            InterfaceMode::Web,
        )
        .0
    }

    /// One agent speaks at a time in a session: two turns there — whoever
    /// runs them — serialize; another session's turn runs beside them.
    #[tokio::test]
    async fn two_turns_in_one_session_serialize_and_another_session_runs_beside() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let manager = manager();
        let in_s1 = Arc::new(AtomicUsize::new(0));
        let most_in_s1 = Arc::new(AtomicUsize::new(0));
        let both = Arc::new(AtomicUsize::new(0));
        let most_both = Arc::new(AtomicUsize::new(0));
        let mut tasks = Vec::new();
        for sid in ["s1", "s1", "s2"] {
            let turn = manager.session_turn(sid);
            let (in_s1, most_in_s1) = (in_s1.clone(), most_in_s1.clone());
            let (both, most_both) = (both.clone(), most_both.clone());
            tasks.push(tokio::spawn(async move {
                let _held = turn.lock_owned().await;
                let now = both.fetch_add(1, Ordering::SeqCst) + 1;
                most_both.fetch_max(now, Ordering::SeqCst);
                if sid == "s1" {
                    let now = in_s1.fetch_add(1, Ordering::SeqCst) + 1;
                    most_in_s1.fetch_max(now, Ordering::SeqCst);
                }
                tokio::time::sleep(std::time::Duration::from_millis(30)).await;
                if sid == "s1" {
                    in_s1.fetch_sub(1, Ordering::SeqCst);
                }
                both.fetch_sub(1, Ordering::SeqCst);
            }));
        }
        for t in tasks {
            t.await.unwrap();
        }
        assert_eq!(
            most_in_s1.load(Ordering::SeqCst),
            1,
            "never two at once in s1"
        );
        assert_eq!(most_both.load(Ordering::SeqCst), 2, "s2 ran beside s1");
        assert!(manager.session_turn("s1").same_as(&manager.session_turn("s1")));
    }

    #[tokio::test]
    async fn the_open_network_switch_is_off_saved_and_kept_by_a_settings_save() {
        let dir = tempfile::tempdir().unwrap();
        let (manager, _rx) = AgentManager::new(
            Config::default(),
            Some(dir.path().to_path_buf()),
            Arc::new(crate::engine::test_registries::Empty),
            Arc::new(crate::engine::test_registries::Empty),
            Arc::new(crate::engine::test_registries::Empty),
            InterfaceMode::Web,
        );
        assert!(!manager.open_lan(), "off by default");
        manager.set_open_lan(true).await.unwrap();
        assert!(manager.open_lan(), "in force at once, no restart");
        let saved = std::fs::read_to_string(Config::runtime_config_path(Some(dir.path()))).unwrap();
        assert!(saved.contains("open_lan = true"), "kept across a restart");
        // A page saving its own copy of the config does not move it.
        let mut stale = Config::default();
        stale.keep_open_lan(&manager.get_config_snapshot().await);
        assert!(stale.server.open_lan);
        manager.set_open_lan(false).await.unwrap();
        assert!(!manager.open_lan());
        let saved = std::fs::read_to_string(Config::runtime_config_path(Some(dir.path()))).unwrap();
        assert!(!saved.contains("open_lan"), "off is not written");
    }

    #[tokio::test]
    async fn muting_is_saved_announced_and_read_without_the_config_lock() {
        let dir = tempfile::tempdir().unwrap();
        let (manager, mut rx) = AgentManager::new(
            Config::default(),
            Some(dir.path().to_path_buf()),
            Arc::new(crate::engine::test_registries::Empty),
            Arc::new(crate::engine::test_registries::Empty),
            Arc::new(crate::engine::test_registries::Empty),
            InterfaceMode::Web,
        );
        assert!(!manager.pet_muted());

        manager.set_pet_muted(true).await.unwrap();
        assert!(manager.pet_muted());
        assert!(matches!(
            rx.recv().await,
            Some((AgentEvent::PetVoice { muted: true }, None))
        ));
        let saved = std::fs::read_to_string(Config::runtime_config_path(Some(dir.path()))).unwrap();
        assert!(saved.contains("muted = true"), "kept across a restart");
        assert!(manager.get_config_snapshot().await.pet.muted);

        manager.set_pet_muted(false).await.unwrap();
        assert!(!manager.pet_muted());
        assert!(matches!(
            rx.recv().await,
            Some((AgentEvent::PetVoice { muted: false }, None))
        ));
    }
}

/// When this process began, in milliseconds, base 36 — the same for every
/// run id it makes.
fn process_epoch() -> &'static str {
    static EPOCH: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    EPOCH.get_or_init(|| {
        let mut n = crate::util::now_ts_ms();
        let mut out = Vec::new();
        while n > 0 {
            out.push(b"0123456789abcdefghijklmnopqrstuvwxyz"[(n % 36) as usize]);
            n /= 36;
        }
        out.reverse();
        String::from_utf8(out).unwrap_or_default()
    })
}
