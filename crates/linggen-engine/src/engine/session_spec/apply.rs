//! Writing a spec onto an engine: the one writer of a session's prompt
//! profile, tool restriction, interactivity, world and framing. A turn's
//! place narrows the turn on top of it (`turn_place::bind`) and puts back
//! what it narrowed when the turn ends.

use super::{Driver, Framing, Permission, SessionSpec, Work};
use crate::engine::prompt::profile::PromptProfile;
use crate::engine::AgentEngine;
use std::collections::HashSet;
use std::path::PathBuf;

impl SessionSpec {
    /// Make this the engine's spec: its prompt profile, tool restriction,
    /// who answers beyond the grants, its world and its framing.
    pub fn apply(&self, engine: &mut AgentEngine) {
        self.write(engine, None);
    }

    /// The prompt profile this spec gives: the asking person's sections (the
    /// owner's when none claimed the run), its memory, its framing.
    pub fn profile(&self) -> PromptProfile {
        let mut profile = match &self.policy {
            Some(policy) => policy.prompt_profile.clone(),
            None => PromptProfile::owner(),
        };
        self.memory.narrow(&mut profile);
        profile.task_bootstrap = self.framing == Framing::Task;
        match self.driver {
            Driver::Typed => profile,
            Driver::LiveVoice => profile.for_a_live_voice(),
        }
    }

    fn write(&self, engine: &mut AgentEngine, kept: Option<PlaceScope>) {
        let mut profile = self.profile();
        if let Some(kept) = kept {
            kept.restore(&mut profile);
        }
        let (consumer_tools, consumer_skills) = self.consumer_sets();
        let changed = engine.session_spec.work != self.work
            || engine.session_spec.creator != self.creator
            || engine.prompt_profile != profile
            || engine.cfg.session_toolset != self.tools
            || engine.cfg.consumer_allowed_tools != consumer_tools
            || engine.cfg.consumer_allowed_skills != consumer_skills;
        engine.prompt_profile = profile;
        engine.cfg.session_toolset = self.tools.clone();
        engine.cfg.consumer_allowed_tools = consumer_tools;
        engine.cfg.consumer_allowed_skills = consumer_skills;
        self.write_permission_answer(&mut engine.session_permissions, self.permission);
        engine.session_creator = self.creator.clone();
        // Subagents inherit the asking person's policy through delegation.
        engine.tools.builtins.session_policy = self.policy.clone();
        engine.tools.builtins.parent_work = self.work;
        engine.tools.builtins.delegated_session = self.preset == super::Preset::Delegate
            || matches!(self.tools, super::Tools::Delegate { .. });
        engine.tools.builtins.parent_ceiling = self.ceiling;
        if changed {
            engine.cached_system_prompt = None;
        }
        engine.session_spec = self.clone();
    }

    /// Write the effective flags, never the unbounded input.
    fn write_permission_answer(
        &self,
        permissions: &mut crate::engine::permission::SessionPermissions,
        answer: Permission,
    ) {
        let answer = self.answer_under_ceiling(answer);
        permissions.interactive = answer == Permission::Interactive;
        permissions.ask_caller = answer == Permission::AskCaller;
    }

    /// A ceiling ends the question, whoever would otherwise answer it.
    fn answer_under_ceiling(&self, answer: Permission) -> Permission {
        if self.ceiling.is_some() {
            Permission::Unattended
        } else {
            answer
        }
    }

    fn consumer_sets(&self) -> (Option<HashSet<String>>, Option<HashSet<String>>) {
        match &self.policy {
            Some(policy) => (policy.allowed_tools.clone(), policy.allowed_skills.clone()),
            None => (None, None),
        }
    }
}

impl AgentEngine {
    /// The spec this engine runs under.
    pub fn session_spec(&self) -> &SessionSpec {
        &self.session_spec
    }

    /// Change this engine's spec and apply it. The memory scope a place
    /// already entered this turn stays (the place puts it back itself).
    pub fn respec(&mut self, change: impl FnOnce(&mut SessionSpec)) {
        let mut spec = self.session_spec.clone();
        change(&mut spec);
        let kept = PlaceScope::of(&self.prompt_profile);
        spec.write(self, Some(kept));
    }

    /// Put a mission in charge of this engine: its body is the prompt's
    /// runbook, and `change` makes the spec its run's (its tools, its
    /// memory, who answers). A prompt cached before predates the body.
    pub fn take_up_mission(
        &mut self,
        mission: crate::engine::ActiveMission,
        change: impl FnOnce(&mut SessionSpec),
    ) {
        self.active_mission = Some(mission);
        self.respec(change);
        self.cached_system_prompt = None;
    }

    /// How much of the memory this engine's member recalls per turn: `count`
    /// rows at no less than `min_score` (`None`: the store's floor). A
    /// member's own, in any session it speaks in; the configured recall
    /// until a member tunes it (the companion's, from her settings).
    pub fn tune_recall(&mut self, count: usize, min_score: Option<f32>) {
        self.cfg.memory_recall_count = count;
        self.cfg.memory_inject_min_score = min_score;
        self.cfg.recall_tuned = true;
    }

    /// Whether a mission is in charge of this engine.
    pub fn runs_mission(&self) -> bool {
        self.active_mission.is_some()
    }

    /// Whether this engine runs a coding session: its spec's work is `code`
    /// (a preset that takes the tag, or a `Task` child of such a session),
    /// and the session's stored tag still says so — turning Coding off takes
    /// effect at the next permission check, not only at the next turn.
    pub(crate) fn is_coding_session(&self) -> bool {
        if self.session_spec.work != Some(Work::Code) {
            return false;
        }
        match self.session_dir.as_deref() {
            Some(dir) => crate::state_fs::sessions::stored_work(dir) == Some(Work::Code),
            None => true,
        }
    }

    /// How many steps (a model reply and its tool calls) one turn of this
    /// engine may take: a coding session's own limit, else the chat limit.
    /// The one place that says so; the loop reads it once per turn.
    pub(crate) fn step_limit(&self) -> usize {
        if self.is_coding_session() {
            self.cfg.coding_max_iters
        } else {
            self.cfg.max_iters
        }
    }

    /// Whether the stored settings call for a default path grant. This
    /// is not turn interactivity: the ceiling doesn't change the grants.
    pub(crate) fn seeds_default_grant(&self) -> bool {
        self.session_permissions.interactive
            && self.cfg.consumer_allowed_tools.is_none()
            && self.cfg.session_toolset.allowlist().is_none()
    }

    /// Make the loaded flags reflect who can answer in this loop.
    pub(crate) fn settle_loaded_permissions(&mut self) {
        let answer = self.permission_answer(self.seeds_default_grant());
        self.session_spec
            .write_permission_answer(&mut self.session_permissions, answer);
    }

    /// Who can answer, including before settlement if grants were preloaded.
    pub(crate) fn turn_permission_answer(&self) -> Permission {
        self.session_spec
            .answer_under_ceiling(self.permission_answer(self.session_permissions.interactive))
    }

    fn permission_answer(&self, interactive: bool) -> Permission {
        if interactive {
            Permission::Interactive
        } else if self.session_permissions.ask_caller {
            Permission::AskCaller
        } else {
            Permission::Unattended
        }
    }

    /// Re-run the turn's live authority callback (if any) and monotonically
    /// tighten the engine's spec. No-op for local turns (`live_authority` is
    /// `None`). Returns `Err(reason)` when the turn must fail closed.
    pub(crate) async fn refresh_live_authority(&mut self) -> Result<(), String> {
        let Some(check) = self.live_authority.clone() else {
            return Ok(());
        };
        let snapshot = check().await?;
        self.tighten_authority(snapshot)
    }

    /// Monotonically tighten `self.session_spec` from `live` via `respec` (the
    /// single spec writer). Never elevates ceiling, policy grants, or approval.
    pub(crate) fn tighten_authority(
        &mut self,
        live: crate::engine::session_policy::LiveAuthority,
    ) -> Result<(), String> {
        use super::Approval;
        use crate::engine::permission::PermissionMode;

        let approval_rank = |a: Approval| match a {
            Approval::Ask => 0u8,
            Approval::Auto => 1,
            Approval::Full => 2,
        };

        let mut next = self.session_spec.clone();

        if let Some(live_c) = live.ceiling.filter(|c| *c < PermissionMode::Admin) {
            next.ceiling = Some(match next.ceiling {
                Some(cur) => cur.min(live_c),
                None => live_c,
            });
        }

        if let Some(live_p) = live.policy {
            match &mut next.policy {
                Some(cur) => {
                    if cur.whose != live_p.whose {
                        return Err("Access revoked: account changed".to_string());
                    }
                    match (&mut cur.allowed_skills, live_p.allowed_skills) {
                        (Some(c), Some(l)) => c.retain(|s| l.contains(s)),
                        (None, Some(l)) => cur.allowed_skills = Some(l),
                        (_, None) => {}
                    }
                    match (&mut cur.allowed_models, live_p.allowed_models) {
                        (Some(c), Some(l)) => c.retain(|m| l.contains(m)),
                        (None, Some(l)) => cur.allowed_models = Some(l),
                        (_, None) => {}
                    }
                    match (&mut cur.allowed_tools, live_p.allowed_tools) {
                        (Some(c), Some(l)) => c.retain(|t| l.contains(t)),
                        (None, Some(l)) => cur.allowed_tools = Some(l),
                        (_, None) => {}
                    }
                    cur.locked |= live_p.locked;
                }
                None => {
                    next.policy = Some(live_p);
                }
            }
        }

        if let Some(live_a) = live.approval {
            next.approval = Some(match next.approval {
                Some(cur) if approval_rank(cur) <= approval_rank(live_a) => cur,
                _ => live_a,
            });
        }
        if next.ceiling.is_some() && next.approval == Some(Approval::Full) {
            next.approval = Some(Approval::Ask);
        }

        if !self.model_id.is_empty() {
            if let Some(allowed) = next.policy.as_ref().and_then(|p| p.allowed_models.as_ref()) {
                if !allowed.iter().any(|m| m == &self.model_id) {
                    return Err(format!(
                        "Access revoked: model '{}' is no longer allowed",
                        self.model_id
                    ));
                }
            }
        }

        let turn_skill = self
            .tools
            .builtins
            .turn_place
            .as_ref()
            .and_then(|p| p.skill.as_deref());
        let active_skill = self.active_skill.as_ref().map(|s| s.name.as_str());
        for skill in [turn_skill, active_skill].into_iter().flatten() {
            if next
                .policy
                .as_ref()
                .is_some_and(|p| !p.is_skill_allowed(skill))
            {
                return Err(format!(
                    "Access revoked: app '{}' is no longer allowed",
                    skill
                ));
            }
        }

        if next != self.session_spec {
            self.respec(|spec| *spec = next);
        }
        Ok(())
    }
}

/// The memory scope a turn's place sets on the profile (`turn_place::bind`).
struct PlaceScope {
    memory_context: Option<String>,
    memory_app_dir: Option<PathBuf>,
    memory_recall_min_score: Option<f32>,
    memory_recall_count: Option<usize>,
}

impl PlaceScope {
    fn of(profile: &PromptProfile) -> Self {
        Self {
            memory_context: profile.memory_context.clone(),
            memory_app_dir: profile.memory_app_dir.clone(),
            memory_recall_min_score: profile.memory_recall_min_score,
            memory_recall_count: profile.memory_recall_count,
        }
    }

    fn restore(self, profile: &mut PromptProfile) {
        profile.memory_context = self.memory_context;
        profile.memory_app_dir = self.memory_app_dir;
        profile.memory_recall_min_score = self.memory_recall_min_score;
        profile.memory_recall_count = self.memory_recall_count;
    }
}
