//! Whose tools a turn holds at an app's place (doc/session.md § The app's
//! tools and hers) — decided here alone, once, when the turn enters the
//! place. Every reader asks [`AgentEngine::place_tools`]: what is offered and
//! may be called (`prompt`), what a call is judged under (`tool_exec`), the
//! catalogue, the prompt's parts, the export. Locked by
//! `lock_tests::whose_tools_a_place_gives_is_decided_once`.

use crate::agent_ids::{COMPANION_AGENT_ID, LEAD_AGENT_ID};
use crate::engine::catalogue::cards::wire_name;
use crate::engine::permission::{PermissionMode, SessionPermissions};
use crate::engine::session_spec::{beside_the_apps_grants, Driver};
use crate::engine::skill::Skill;
use crate::engine::{AgentEngine, AgentRole};
use std::borrow::Cow;
use std::collections::HashSet;
use std::path::PathBuf;

/// Whose tools a turn holds while a skill is its place.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum PlaceTools {
    /// What the app names, and nothing else of the agent's.
    #[default]
    AppOnly,
    /// The agent's whole set as at home, the app's own beside it.
    WithHers,
}

/// What a live voice has in hand beside its place's instant tools, by the
/// engine's names: every one has a short card (`catalogue::cards`), and
/// nothing else has (design-one-agent-many-models § 5.1). Her text side, and
/// one memory search, local and read-only, so what the person mentions is
/// recognised inside her reply; all else is her text side's work. Locked by
/// `lock_tests::the_voices_hand_is_instant_but_one_search`.
pub(crate) const VOICE_HAND: [&str; 2] = [crate::engine::tools::TEXT_SIDE, VOICE_SEARCH];

/// The one name in the voice's hand that is not instant: it takes a moment.
pub(crate) const VOICE_SEARCH: &str = "mcp__memory__memory_search";

impl AgentEngine {
    /// Whose tools this turn holds at its place.
    pub(crate) fn place_tools(&self) -> PlaceTools {
        self.entered_place
            .as_ref()
            .map_or(PlaceTools::AppOnly, |entered| entered.tools)
    }

    /// Whether this turn could have an agent's whole set in reach, wherever
    /// it stands: the leading agent in an open talk, on a model that takes
    /// native tools (a live voice's does; the session's text model has no
    /// say in it). Never the companion, a mission's run or a subagent.
    pub(crate) fn may_hold_whole_set(&self) -> bool {
        let takes_tools = match self.session_spec.driver {
            Driver::Typed => self.model_manager.supports_tools(&self.model_id),
            Driver::LiveVoice => true,
        };
        takes_tools
            && self.role == AgentRole::Lead
            && self.agent_id.as_deref() != Some(COMPANION_AGENT_ID)
            && self.active_mission.is_none()
            && self.session_spec.preset.is_open_talk()
    }

    /// The decision, for a turn entering `skill`'s place: Ling, leading the
    /// owner's own talk at an app that does not keep its talk to itself, has
    /// hers too. Anyone and anything else is held to what the app names.
    pub(super) fn tools_at(&self, skill: &Skill) -> PlaceTools {
        let ling_leads = self.may_hold_whole_set()
            && self.agent_id.as_deref() == Some(LEAD_AGENT_ID)
            && self.is_lead()
            && self.parent_agent_id.is_none();
        let spec = &self.session_spec;
        let owners_own =
            spec.ceiling.is_none() && spec.policy.as_ref().is_none_or(|p| p.is_unlimited());
        match ling_leads && owners_own {
            true => PlaceTools::WithHers,
            false => PlaceTools::AppOnly,
        }
    }

    /// The person named skill `name` for this turn (`/name`, a trigger): the
    /// turn runs on that skill's set, as it does at home — unless it is the
    /// app they stand in.
    pub(crate) fn skill_takes_the_turn(&mut self, name: &str) {
        let here = self.turn_place().and_then(|place| place.skill.as_deref()) == Some(name);
        if let Some(entered) = self.entered_place.as_mut().filter(|_| !here) {
            entered.tools = PlaceTools::AppOnly;
            self.tools.builtins.whole_memory = false;
        }
    }

    /// Whether a tool this turn may call is in hand — sent with its own
    /// definition, where the turn has a directory for the rest. The one place
    /// that says so, for every driver and place.
    ///
    /// Typed: every tool but the sets that grow with what is installed (other
    /// MCP servers' tools, and the three calls the directory's entries
    /// translate to). At an app that names its tools she carries those, the
    /// app's own, whatever she takes up there, her memory and notes and the
    /// ways to ask and to be heard; a game's turn does not carry the manual of
    /// every tool she has.
    ///
    /// A live voice: [`VOICE_HAND`] and the app's own tools it names
    /// instant ([`AgentEngine::is_instant`]), unless one would take a
    /// card's name. Nothing else: she asks her text side for the rest.
    pub(crate) fn in_hand(&self, name: &str) -> bool {
        if self.session_spec.driver == Driver::LiveVoice {
            let apps_own = self.tools.skill_tools.get(name).is_some_and(|def| {
                def.skill_name.is_some()
                    && def.skill_name.as_deref() == self.active_skill.as_ref().map(|s| s.name.as_str())
            });
            let a_cards_name = VOICE_HAND.iter().any(|card| wire_name(card) == name);
            return VOICE_HAND.contains(&name) || (apps_own && self.is_instant(name) && !a_cards_name);
        }
        let memory = name.starts_with("mcp__memory__");
        let grows = name.starts_with("mcp__") && !memory;
        if grows || matches!(name, "AppTool" | "RunApp" | "Skill") {
            return false;
        }
        let app = match self.place_tools() {
            PlaceTools::AppOnly => return true,
            PlaceTools::WithHers => self.active_skill.as_ref(),
        };
        app.is_none_or(|app| app.allowed_tools.is_none() || self.is_the_apps(app, name))
            || self.tools.skill_tools.contains_key(name)
            || memory
            || self.own_note_tools().any(|note| note == name)
            || matches!(name, "AskUser" | "Voice" | crate::engine::tools::TELL_VOICE)
    }

    /// Whether a live voice's call of `name` is answered at once, with no
    /// words around it: her `text_side` (answered at the talk's door), and
    /// what the app she stands in names instant (`live.instant`). The one
    /// place that says so; the voice's prompt names the app's.
    pub(crate) fn is_instant(&self, name: &str) -> bool {
        name == crate::engine::tools::TEXT_SIDE
            || self.active_skill.as_ref().is_some_and(|app| app.live.instant.iter().any(|n| n == name))
    }

    /// Whether `name` is kept from this turn by who drives it: a live voice
    /// calls nothing out of her hand ([`AgentEngine::in_hand`]), and only a
    /// live voice calls `text_side`. Read by `is_withheld`, the gate every
    /// call passes.
    pub(crate) fn not_in_a_voices_hand(&self, name: &str) -> bool {
        match self.session_spec.driver {
            Driver::LiveVoice => !self.in_hand(name),
            Driver::Typed => name == crate::engine::tools::TEXT_SIDE,
        }
    }

    /// Why a call `is_withheld` refuses was kept from this turn, as its
    /// result says: a live voice is sent to her text side.
    pub(crate) fn why_withheld(&self, name: &str) -> &'static str {
        match self.session_spec.driver == Driver::LiveVoice && !self.in_hand(name) {
            true => "not in your hand: ask your text side (text_side, op ask)",
            false => "withheld: not available on this turn",
        }
    }

    /// Whether this turn may tell a live voice (`tell_voice`): Ling's own
    /// text side, in a session that takes a live talk, whether one is open
    /// or not, so the tools sent do not change as a talk opens and ends.
    /// Never a voice, another agent, or a subagent (a subagent's rows are
    /// not kept, and the row is what tells). The one place that decides it;
    /// `is_withheld` withholds the tool from every other turn.
    pub(crate) fn tells_a_voice(&self) -> bool {
        self.session_spec.driver == Driver::Typed
            && self.agent_id.as_deref() == Some(LEAD_AGENT_ID)
            && self.tools.builtins.delegation_depth() == 0
            && self.session_takes_a_talk
    }

    /// The names of the tools sent in full at an app's place where she has
    /// hers too; `None` anywhere else.
    pub(crate) fn offered_names_at_an_app(&self, allowed: Option<&HashSet<String>>) -> Option<HashSet<String>> {
        (self.place_tools() == PlaceTools::WithHers).then(|| self.in_hand_names(allowed))
    }

    /// The names of the tools in hand this turn, by the engine's own names —
    /// what the directory leaves out.
    pub(crate) fn in_hand_names(&self, allowed: Option<&HashSet<String>>) -> HashSet<String> {
        let name = |d: &serde_json::Value| d.pointer("/function/name").and_then(|n| n.as_str()).map(str::to_owned);
        self.in_hand_definitions(allowed).iter().filter_map(name).collect()
    }

    /// The grants a call of `tool` is judged under. Where she has her own
    /// tools beside the app's, the app's `permission:` block is the reach of
    /// what the app names and of its own tools; a tool of hers has of it only
    /// the app's folders — to edit with a tool that names its path, to stand
    /// in with one that acts elsewhere.
    pub(crate) fn grants_for(&self, tool: &str) -> Cow<'_, SessionPermissions> {
        let app = self.active_skill.as_ref();
        let folders = match self.place_tools() {
            PlaceTools::AppOnly => self.session_spec.beside_app.clone(),
            PlaceTools::WithHers if app.is_some_and(|app| self.is_the_apps(app, tool)) => None,
            PlaceTools::WithHers => Some(app.map(app_folders).unwrap_or_default()),
        };
        let Some(folders) = folders else {
            return Cow::Borrowed(&self.session_permissions);
        };
        let reach = match tool {
            "Read" | "Glob" | "Grep" | "Write" | "Edit" | "Bash" => PermissionMode::Edit,
            _ => PermissionMode::Read,
        };
        Cow::Owned(beside_the_apps_grants(
            &self.session_permissions,
            &folders,
            reach,
        ))
    }

    /// The folders of the app a subagent of this turn works beside with her
    /// tools: where the app names no set, the child holds hers
    /// ([`Self::tools_for_a_subagent`]) and is judged as she is. `None`: it
    /// is held to the app's set, and has the app's block with it.
    pub(crate) fn app_a_subagent_works_beside(&self) -> Option<Vec<PathBuf>> {
        match self.place_tools() {
            PlaceTools::AppOnly => self.session_spec.beside_app.clone(),
            PlaceTools::WithHers => self
                .active_skill
                .as_ref()
                .filter(|app| self.skill_tool_scope(app).is_none())
                .map(app_folders),
        }
    }

    /// Whether `tool` is `app`'s at its own place: one it declares, or one of
    /// the engine's its `allowed-tools` names. `AppTool` never is: it acts in
    /// another app.
    fn is_the_apps(&self, app: &Skill, tool: &str) -> bool {
        if let Some(def) = self.tools.skill_tools.get(tool) {
            return def.skill_name.as_deref() == Some(app.name.as_str());
        }
        tool != "AppTool"
            && app
                .allowed_tools
                .iter()
                .flatten()
                .any(|entry| crate::engine::tool_scope::entry_covers(entry, tool))
    }

    /// The set a subagent of this turn is held to: the turn's own (`held`),
    /// and at an app's place no more than the app names — hers do not go
    /// with it.
    pub(crate) fn tools_for_a_subagent(
        &self,
        held: &Option<HashSet<String>>,
    ) -> Option<HashSet<String>> {
        let skill = match self.place_tools() {
            PlaceTools::AppOnly => return held.clone(),
            PlaceTools::WithHers => self.active_skill.as_ref(),
        };
        let names_none = skill.is_none_or(|s| s.allowed_tools.as_ref().is_some_and(Vec::is_empty));
        if names_none {
            return Some(HashSet::new());
        }
        match (skill.and_then(|s| self.skill_tool_scope(s)), held) {
            (Some(named), Some(held)) => Some(named.intersection(held).cloned().collect()),
            (Some(set), None) => Some(set),
            (None, held) => held.clone(),
        }
    }
}

/// The app's folders: its own, and the one it works in — never one that
/// holds the person's whole home.
fn app_folders(app: &Skill) -> Vec<PathBuf> {
    let home = dirs::home_dir();
    let mut folders = vec![app.working_dir()];
    folders.extend(app.skill_dir.as_deref().map(crate::util::resolve_path));
    folders.retain(|folder| home.as_ref().is_none_or(|home| !home.starts_with(folder)));
    folders.dedup();
    folders
}

#[cfg(test)]
mod tests;
