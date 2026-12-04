//! Skill activation: the single entry point for entering a skill context.
//!
//! Replaces the four ad-hoc writes of `engine.active_skill` that used to live in `server/chat/{handler, skill_dispatch, admin}` and
//! consolidates the four different "should I prompt? should I apply
//! grants?" rules into one place ([`ActivationMode`]).

use crate::engine::session_spec::PresetGrants;
use crate::engine::skill::Skill;
use crate::engine::turn_place::PlaceTools;
use crate::engine::AgentEngine;
use std::collections::HashSet;
use std::path::Path;

/// What kind of activation event is happening — controls whether to prompt
/// the user, whether to apply declared grants, and whether the engine
/// should treat this as a real session change vs. a read-only export.
#[derive(Debug, Clone, Copy)]
pub enum ActivationMode {
    /// Session was created bound to this skill (skill-embed sessions, the
    /// ling-mem dashboard, etc.). Implicit approval — apply grants
    /// silently when the session is interactive; non-interactive sessions
    /// (mission/consumer) keep their existing tier.
    SessionBound,
    /// User typed `/skill-name`. Prompt the user to approve grants on
    /// interactive sessions; non-interactive sessions activate without
    /// prompting (skill runs at the session's existing tier).
    SlashCommand,
    /// User input matched a registered trigger prefix (e.g. `/commit ...`
    /// when a skill claims `trigger: "/commit"`). Implicit approval — the
    /// prefix opt-in stands in for the prompt.
    Trigger,
    /// Agent invoked the skill via the built-in `Skill` tool. Tools-only
    /// activation: register the skill's tool defs into the session and
    /// set `active_skill`, but DO NOT prompt for grants and DO NOT write
    /// `session_permissions`. The Skill tool returns the SKILL.md content
    /// as a tool result; activation here is the side effect that makes
    /// the skill's tools callable on the next turn.
    ToolInvocation,
    /// Read-only — for `get_system_prompt_api`. Sets `active_skill` on a
    /// throwaway engine so prompt export reflects the skill, but never
    /// writes session_permissions, never saves to disk, never emits events.
    Export,
}

#[derive(Debug)]
pub enum ActivationOutcome {
    /// Skill is now active. `grants_changed` indicates whether
    /// `session_permissions` was modified — the caller should emit
    /// `ServerEvent::StateUpdated` so the UI's permission badge refreshes.
    Activated { grants_changed: bool },
    /// Not taken up: this private app keeps a session of its own.
    /// Nothing of it was set.
    Refused,
    /// Not taken up: the account whose use this is does not reach the
    /// app's data (`Tools::reach_app`). Nothing of it was set.
    NotReached,
}

impl AgentEngine {
    /// Enter a skill context. See [`ActivationMode`] for the per-mode rules.
    ///
    /// Sets:
    /// - `consumer_allowed_skills` (via [`apply_skill_app_scope`]) — scope
    ///   the agent's reachable skill list to what this skill declared.
    /// - `session_permissions` (when grants apply per the mode + interactive
    ///   gating) — stamp each `permission.paths` entry into `path_modes`,
    ///   skipping entries that already cover the path at the same tier.
    /// - `active_skill` — committed last.
    pub async fn activate_skill(
        &mut self,
        skill: Skill,
        mode: ActivationMode,
    ) -> ActivationOutcome {
        // Whose use this is must reach the app before anything of it — its
        // tools, grants, folder or SKILL.md — is taken up. An export reads
        // the prompt only.
        if !matches!(mode, ActivationMode::Export) && self.tools.builtins.reach_app(&skill.name).is_none() {
            tracing::info!("{}: this account does not reach it; not taken up", skill.name);
            return ActivationOutcome::NotReached;
        }
        // The chat entrance routes explicit calls. Refuse activation outside
        // the app's own place before changing tools, grants or active skill.
        let own_place = self.turn_place().is_some_and(|place| {
            place.own && place.skill.as_deref() == Some(skill.name.as_str())
        });
        let private_talk = skill.private_talk
            && self.tools.get_manager().is_none_or(|m| m.daily_session());
        if self.tools.builtins.kept_out_of_day(&skill) || (private_talk && !own_place) {
            tracing::info!("{} keeps a session of its own: not taken up", skill.name);
            return ActivationOutcome::Refused;
        }
        // Where she has her own tools beside the app's, what she takes up
        // with `Skill` is lent to her: the place stays the app's.
        if matches!(mode, ActivationMode::ToolInvocation) && self.place_tools() == PlaceTools::WithHers {
            register_skill_tools(self, &skill);
            return ActivationOutcome::Activated { grants_changed: false };
        }
        if matches!(mode, ActivationMode::SlashCommand | ActivationMode::Trigger) {
            self.skill_takes_the_turn(&skill.name);
        }
        // The session's own skill (bound at creation; an export renders
        // only that one) is the agent's place; one taken up mid-chat is not.
        self.skill_bound = matches!(mode, ActivationMode::SessionBound | ActivationMode::Export);
        // Export: throwaway engine — set active_skill + scope, no grant side
        // effects, no save, no prompt. Used by the Copy-System-Prompt button.
        // The skill's own tools are registered (into this engine's registry
        // alone, discarded with it) and the tool scope applied, so the
        // export lists the SAME tool surface the live session sends (skill
        // `allowed-tools` ∩ engine tools, plus the skill's own tools; a
        // member at its table, what the skill names for it). Unregistered,
        // the export left the skill's tools out — Ling's Look, her Story
        // (2026-10-05 live check: export 3 tools, live turn 37).
        if matches!(mode, ActivationMode::Export) {
            register_skill_tools(self, &skill);
            apply_skill_scopes(self, &skill);
            return taken_up(self.take_up(skill, false).await, false);
        }

        // ToolInvocation: agent-driven Skill tool call. Tools-only mode —
        // register skill tool defs and set active_skill, but never prompt
        // for grants and never write permissions. Cwd seeding is also
        // skipped because the agent is borrowing the skill's tools, not
        // entering its workspace.
        if matches!(mode, ActivationMode::ToolInvocation) {
            register_skill_tools(self, &skill);
            apply_skill_app_scope(self, &skill);
            return taken_up(self.take_up(skill, true).await, false);
        }

        // All remaining real activations (SessionBound, Trigger, and
        // SlashCommand) apply the skill's DECLARED permission.paths grants
        // silently — the SKILL.md declaration is the approval, so there is
        // no activation-time prompt. Anything the skill tries to touch at
        // runtime BEYOND its declared grants still hits the per-operation
        // ceiling check in `permission::check_permission`, which prompts
        // ("Switch this folder to … / Allow once / Deny"). Declared = no
        // ask; undeclared = ask. Grants are only written for interactive
        // sessions (headless missions don't persist grants).
        let grants_changed = if self.session_permissions.interactive {
            write_skill_grants(self, &skill)
        } else {
            false
        };
        register_skill_tools(self, &skill);
        apply_skill_scopes(self, &skill);
        seed_session_cwd_from_skill(self, &skill);
        taken_up(self.take_up(skill, true).await, grants_changed)
    }

    /// Lend a skill's tools to a run that is not the skill's own session —
    /// a mission the skill ships. Registers the tool defs and the skill dir
    /// they resolve against. No SKILL.md body (`active_skill` stays unset),
    /// no grants, no cwd seed: the mission body is the whole runbook and
    /// its dispatch applies grants itself.
    /// Not lent when this run's account does not reach the skill
    /// (`Tools::reach_app`).
    pub async fn lend_skill_tools(&mut self, skill: &Skill) {
        if self.tools.builtins.reach_app(&skill.name).is_none() {
            tracing::info!("{}: this account does not reach it; its tools are not lent", skill.name);
            return;
        }
        register_skill_tools(self, skill);
        self.lend_tools_dir(skill).await;
    }
}

/// The outcome of an activation whose skill was (`held`) or was not taken
/// up by the one setter (`turn_place::held`).
fn taken_up(held: bool, grants_changed: bool) -> ActivationOutcome {
    match held {
        true => ActivationOutcome::Activated { grants_changed },
        false => ActivationOutcome::Refused,
    }
}

/// Register a skill's tool defs into the engine's `skill_tools` registry.
/// Stamps the owning skill's name + dir on each entry so dispatch can
/// resolve back without a second lookup.
///
/// **Accumulation policy:** tools from earlier-activated skills stay
/// loaded. The agent keeps access to historical skill tools throughout
/// the session.
///
/// **Collision policy:** if two skills declare a tool with the same
/// name, the newer activation overwrites the older entry and a warning
/// is logged. No skill ships colliding names today; the warning is a
/// future tripwire. A skill re-activated in the same session re-registers
/// its own tools — that is a refresh, not a collision, and says nothing
/// (it logged one warning per tool on every Pulse goal until 2026-09-23).
fn register_skill_tools(engine: &mut AgentEngine, skill: &Skill) {
    if skill.disable_model_invocation {
        return;
    }
    // A page-only tool is the skill page's door, never the model's; a pet
    // tool is the companion's, never another member's.
    let companion = is_companion(engine);
    for tool_def in skill.tool_defs.iter().filter(|t| offered(t, companion)) {
        if let Some(existing) = engine.tools.skill_tools.get(&tool_def.name) {
            let prev_owner = existing.skill_name.as_deref().unwrap_or("<unknown>");
            if prev_owner != skill.name {
                tracing::warn!(
                    "skill tool name collision: '{}' from skill '{}' overwrites entry from '{}'",
                    tool_def.name,
                    skill.name,
                    prev_owner,
                );
            }
        }
        let mut def = tool_def.clone();
        def.skill_name = Some(skill.name.clone());
        if def.skill_dir.is_none() {
            def.skill_dir = skill.skill_dir.clone();
        }
        engine.tools.register_skill_tool(def);
    }
}

/// Whether a skill tool reaches this engine's model: never a page-only one,
/// and a `pet: true` one only for the companion (skill-spec.md § Pet tools).
fn offered(tool: &crate::engine::skill_tool::SkillToolDef, companion: bool) -> bool {
    !tool.page_only && (!tool.pet || companion)
}

fn is_companion(engine: &AgentEngine) -> bool {
    engine.agent_id.as_deref() == Some(crate::engine::agent::COMPANION_AGENT_ID)
}

/// Seed the engine's per-session cwd to the skill's declared `cwd:` when
/// the session doesn't already have one. Without this, permission checks
/// on skill tools (FetchReddit, etc.) resolve against the request's
/// `project_root` — usually $HOME — and trip the ExceedsCeiling prompt
/// asking for read access on the whole home directory, even though the
/// skill's own SKILL.md grant already covers its actual workspace.
fn seed_session_cwd_from_skill(engine: &AgentEngine, skill: &Skill) {
    let Some(cwd_str) = skill.cwd.as_deref() else {
        tracing::debug!(
            "[skill-activate] {} has no cwd declared — skipping seed",
            skill.name
        );
        return;
    };
    let trimmed = cwd_str.trim();
    if trimmed.is_empty() {
        return;
    }
    let home = dirs::home_dir();
    // A home-relative declaration must not seed a literal cwd if home is unknown.
    if home.is_none() && (trimmed == "~" || trimmed.starts_with("~/")) {
        return;
    }
    let expanded = crate::util::expand_tilde(Path::new(trimmed), home.as_deref());
    let prev_cwd = engine.tools.builtins.cwd();
    engine
        .tools
        .builtins
        .seed_session_cwd_if_unset(expanded.clone());
    let post_cwd = engine.tools.builtins.cwd();
    tracing::info!(
        "[skill-activate] {} cwd seed: declared={} expanded={} prev={} post={}",
        skill.name,
        cwd_str,
        expanded.display(),
        prev_cwd.display(),
        post_cwd.display(),
    );
}

/// Hold the turn to what the skill names — unless the place adds the
/// skill's tools to hers (`turn_place::toolset`), where nothing narrows.
fn apply_skill_scopes(engine: &mut AgentEngine, skill: &Skill) {
    match engine.place_tools() {
        PlaceTools::WithHers => {}
        PlaceTools::AppOnly => {
            apply_skill_app_scope(engine, skill);
            engine.cfg.skill_allowed_tools = engine.skill_tool_scope(skill);
            apply_member_tool_scope(engine, skill);
        }
    }
}

/// Scope the agent's reachable-skill list to the active skill's
/// `allow-skills` declaration. Mirrors the mission scoping path so skill
/// app sessions don't see every installed skill in the daemon — important
/// in the shared-daemon model where one ling serves many branded apps.
///
/// Default when `allow-skills` is unset: only the active skill itself.
/// `["*"]` opts out of scoping.
fn apply_skill_app_scope(engine: &mut AgentEngine, skill: &Skill) {
    let allow = skill.allow_skills.as_deref().unwrap_or(&[]);
    if allow.iter().any(|s| s == "*") {
        return;
    }
    let mut scoped: HashSet<String> = allow.iter().cloned().collect();
    scoped.insert(skill.name.clone());
    engine.cfg.consumer_allowed_skills = Some(scoped);
}

impl AgentEngine {
    /// The tool surface of a turn held to `skill`'s declared
    /// `allowed-tools`. ling supplies the personality/soul; the active skill
    /// supplies the tools. An empty/absent list means no restriction (inherit
    /// ling's full set). Only for session-entering activations (SessionBound /
    /// SlashCommand / Trigger) and their `Export` — NOT the transient
    /// `ToolInvocation` borrow, where ling keeps its own tools.
    ///
    /// `allowed-tools` gates only the shared ENGINE tools. A skill's OWN
    /// provided tools — its `tools:` capabilities plus the auto-injected
    /// `PageUpdate` for app-skills — are intrinsic to the skill and are always
    /// available, so they're unioned into the scope. (Without this an app
    /// skill that declares `allowed-tools` could never render its dashboard.)
    pub(crate) fn skill_tool_scope(&self, skill: &Skill) -> Option<HashSet<String>> {
        let mut set = crate::engine::tool_scope::compute_tool_scope(skill.allowed_tools.as_deref().unwrap_or(&[]))?;
        let companion = is_companion(self);
        set.extend(skill.tool_defs.iter().filter(|t| offered(t, companion)).map(|t| t.name.clone()));
        // A person can ask anyone to mute Yinyue — in an app's chat too.
        set.insert("Voice".to_string());
        add_own_notes(self, &mut set);
        Some(set)
    }
}

/// An agent's own notes follow it into a skill's scope when its own spec
/// lists them (`crate::notes`): they are its, not the skill's.
fn add_own_notes(engine: &AgentEngine, set: &mut std::collections::HashSet<String>) {
    let own: Vec<String> = engine.own_note_tools().map(String::from).collect();
    set.extend(own);
}

/// A member who isn't the skill's lead, and for whom the skill names tools
/// (`place.<agent>.tools`), is scoped to exactly those — the skill's own
/// set is its lead's.
fn apply_member_tool_scope(engine: &mut AgentEngine, skill: &Skill) {
    if engine.is_lead() {
        return;
    }
    let Some(agent) = engine.agent_id.clone() else {
        return;
    };
    let Some(named) = skill.place.as_ref().and_then(|p| p.tools_for(&agent)) else {
        return;
    };
    let mut scope = crate::engine::tool_scope::compute_tool_scope(named).unwrap_or_default();
    scope.insert("Voice".to_string());
    add_own_notes(engine, &mut scope);
    engine.cfg.skill_allowed_tools = Some(scope);
}

/// Stamp a skill's declared `permission.paths` grants into the engine's
/// `session_permissions`, saving to disk if `session_dir` is set.
///
/// Returns `true` when at least one grant changed the existing tier (UI
/// should refresh its permission badge). Returns `false` if the skill has
/// no permission block or every declared path is already covered at the
/// requested tier.
///
/// Intentionally does NOT broaden to cwd: the skill gets exactly what its
/// SKILL.md declared in `permission.paths` and nothing more. Auto-
/// broadening to cwd was previously done so the badge reflected the
/// skill's tier, but it silently inflated grants when cwd was a parent of
/// declared paths (e.g. cwd=~ + paths=[~/.linggen] → admin on whole
/// home).
fn write_skill_grants(engine: &mut AgentEngine, skill: &Skill) -> bool {
    let Some(perm) = skill.permission.as_ref() else {
        return false;
    };
    let changed = engine.stamp_grants(&PresetGrants::of_skill(perm));
    if changed {
        if let Some(ref sdir) = engine.session_dir {
            engine.session_permissions.save(sdir);
        }
    }
    changed
}
