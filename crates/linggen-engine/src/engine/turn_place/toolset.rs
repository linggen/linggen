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
use crate::engine::skill_tool::SkillToolDef;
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

/// An instant tool of an app the voice does not stand in, as she holds it.
pub(crate) struct InstantElsewhere<'a> {
    /// What she calls it: the tool's own name, or `<app>__<tool>` where that
    /// name alone would not say whose it is.
    pub(crate) name: String,
    pub(crate) app: &'a str,
    pub(crate) tool: &'a SkillToolDef,
}

impl InstantElsewhere<'_> {
    /// Its definition as a voice is sent it: the app's own, under her name.
    pub(crate) fn definition(&self) -> serde_json::Value {
        let mut def = self.tool.to_oai_schema();
        def["function"]["name"] = self.name.as_str().into();
        def
    }
}

/// The longest name a voice's service takes for a tool.
const LONGEST_NAME: usize = 64;

/// Which of her turns the companion is in (agent-spec § Two agents): the
/// person asked her (her whole set, as Ling's, less what an app keeps from
/// her), or the turn is her own (a herald, an app moment, a glance, a word
/// passed to her) and she holds a narrow set that changes nothing. Decided
/// in [`AgentEngine::companion_turn`] alone. Locked by
/// `lock_tests::what_the_companion_holds_is_decided_once`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CompanionTurn {
    /// A person's words to her, at the owner's own table.
    Asked,
    /// Every other turn of hers.
    Own,
}

/// What she has in hand when the person asked her: the few tools her talk
/// needs; the rest of her whole set is a line in the directory. Her memory,
/// her notes and the place's own tools come beside it ([`AgentEngine::in_hand`]).
const HER_HAND: &[&str] = &[
    "WebSearch",
    "WebFetch",
    "Express",
    "Voice",
    "agent_chat",
    "sense",
    "recent_activity",
    "past_talk",
    "answer_prompt",
    crate::leave_alone::TOOL,
];

/// What she holds on a turn of her own at home: she reads, remembers,
/// speaks and passes things on; a change to an app is only read
/// (`skill::judge`, `Asker::Companion`).
const HER_OWN_TURN: &[&str] = &[
    "mcp__memory",
    "WebSearch",
    "WebFetch",
    "Express",
    "Voice",
    "sense",
    "recent_activity",
    "note_write",
    "note_done",
    "answer_prompt",
    "agent_chat",
    "AppTool",
];

/// What she holds on a turn of her own at an app's place, beside the
/// app's own reads it does not withhold from her.
const HER_OWN_TURN_AT_AN_APP: &[&str] =
    &["AppTool", "WebSearch", "Voice", "note_write", "note_done", "agent_chat"];

/// Her memory's upkeep, kept out of her hand: she searches and saves as she
/// talks; mending rows is rare, and in her directory.
const HER_MEMORY_IN_THE_DIRECTORY: &[&str] = &[
    "mcp__memory__memory_upkeep",
    "mcp__memory__memory_update",
    "mcp__memory__memory_delete",
];

/// What is never hers, whoever asked: the question cards she has no screen
/// for, and handing work to a helper — a helper is another agent, and long
/// work is Ling's (her soul: "setting others to work is Ling's").
const NEVER_HERS: &[&str] = &["AskUser", "EnterPlanMode", "ExitPlanMode", "Task"];

/// The lists above, read only, by what each says: what the phone's session
/// spec is held to (`server::chat::session_cases`). A list written here is
/// added here.
#[cfg(any(test, feature = "test-support"))]
pub fn hands() -> [(&'static str, &'static [&'static str]); 6] {
    [
        ("voice", &VOICE_HAND),
        ("companion_asked", HER_HAND),
        ("companion_own_turn", HER_OWN_TURN),
        ("companion_own_turn_at_an_app", HER_OWN_TURN_AT_AN_APP),
        ("companion_memory_in_the_directory", HER_MEMORY_IN_THE_DIRECTORY),
        ("never_the_companions", NEVER_HERS),
    ]
}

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
    /// say in it), or the companion when a person asked her. Never a
    /// mission's run or a subagent.
    pub(crate) fn may_hold_whole_set(&self) -> bool {
        match self.companion_turn() {
            Some(turn) => turn == CompanionTurn::Asked,
            None => {
                self.takes_native_tools()
                    && self.role == AgentRole::Lead
                    && self.active_mission.is_none()
                    && self.session_spec.preset.is_open_talk()
            }
        }
    }

    /// Which of her turns this is, for the companion; `None` for any other
    /// agent. Asked: a person's words started it (`person_spoke`), at the
    /// owner's own table (no ceiling, no limits), on a model that takes
    /// native tools, in a talk of theirs (an open talk or her own thread),
    /// never a mission's run or a subagent. The one place that says so.
    pub(crate) fn companion_turn(&self) -> Option<CompanionTurn> {
        if self.agent_id.as_deref() != Some(COMPANION_AGENT_ID) {
            return None;
        }
        let preset = self.session_spec.preset;
        let asked = self.tools.builtins.person_spoke
            && self.takes_native_tools()
            && self.owners_own()
            && self.active_mission.is_none()
            && self.parent_agent_id.is_none()
            && self.tools.builtins.delegation_depth() == 0
            && (preset.is_open_talk() || preset == crate::engine::session_spec::Preset::Companion);
        Some(match asked {
            true => CompanionTurn::Asked,
            false => CompanionTurn::Own,
        })
    }

    /// Whether this turn's model takes native tools (a live voice's does).
    fn takes_native_tools(&self) -> bool {
        match self.session_spec.driver {
            Driver::Typed => self.model_manager.supports_tools(&self.model_id),
            Driver::LiveVoice => true,
        }
    }

    /// The owner's own table: no ceiling, no limits on what they use.
    fn owners_own(&self) -> bool {
        let spec = &self.session_spec;
        spec.ceiling.is_none() && spec.policy.as_ref().is_none_or(|p| p.is_unlimited())
    }

    /// The decision, for a turn entering `skill`'s place: Ling, leading the
    /// owner's own talk at an app that does not keep its talk to itself, has
    /// hers too, and so has the companion when the person asked her. Anyone
    /// and anything else is held to what the app names.
    pub(super) fn tools_at(&self, _skill: &Skill) -> PlaceTools {
        let ling_leads = self.may_hold_whole_set()
            && self.agent_id.as_deref() == Some(LEAD_AGENT_ID)
            && self.is_lead()
            && self.parent_agent_id.is_none()
            && self.owners_own();
        let her_whole = self.companion_turn() == Some(CompanionTurn::Asked);
        match ling_leads || her_whole {
            true => PlaceTools::WithHers,
            false => PlaceTools::AppOnly,
        }
    }

    /// Whether `name` is kept from the companion on this turn: what is never
    /// hers ([`NEVER_HERS`]), whoever asked. An app's own tools it withholds
    /// from her are never registered for her engine at all
    /// (`skill_activation::offered`), nor offered through `AppTool`
    /// (`Tools::app_action`). Read by `is_withheld`, the gate every call
    /// passes.
    pub(crate) fn kept_from_her(&self, name: &str) -> bool {
        self.companion_turn().is_some() && NEVER_HERS.contains(&name)
    }

    /// The tools she holds on a turn of her own: at home [`HER_OWN_TURN`];
    /// at `app`'s place [`HER_OWN_TURN_AT_AN_APP`] and the app's own reads
    /// registered for her (none it withholds). `None` for any other turn.
    pub(crate) fn her_own_turn_tools(&self, app: Option<&Skill>) -> Option<Vec<String>> {
        if self.companion_turn() != Some(CompanionTurn::Own) {
            return None;
        }
        let Some(app) = app else {
            return Some(HER_OWN_TURN.iter().map(|t| t.to_string()).collect());
        };
        let mut set: Vec<String> = HER_OWN_TURN_AT_AN_APP.iter().map(|t| t.to_string()).collect();
        set.extend(
            self.tools
                .skill_tools
                .values()
                .filter(|def| def.skill_name.as_deref() == Some(app.name.as_str()) && !def.class.changes_things())
                .map(|def| def.name.clone()),
        );
        Some(set)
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
    /// every tool she has. The companion, when the person asked her, carries
    /// [`HER_HAND`], her memory's search and save, her notes, and the place's
    /// own tools.
    ///
    /// A live voice: [`VOICE_HAND`] and the app's own tools it names
    /// instant ([`AgentEngine::is_instant`]), unless one would take a
    /// card's name. Beside them, by names of their own, the instant tools of
    /// the other apps ([`AgentEngine::instant_elsewhere`]). Nothing else: she
    /// asks her text side for the rest.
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
        if self.companion_turn() == Some(CompanionTurn::Asked) {
            return HER_HAND.contains(&name)
                || (memory && !HER_MEMORY_IN_THE_DIRECTORY.contains(&name))
                || self.tools.skill_tools.contains_key(name)
                || self.own_note_tools().any(|note| note == name);
        }
        let app = match self.place_tools() {
            PlaceTools::AppOnly => return true,
            PlaceTools::WithHers => self.active_skill.as_ref(),
        };
        app.is_none_or(|app| app.allowed_tools.is_none() || self.is_the_apps(app, name))
            || self.tools.skill_tools.contains_key(name)
            || memory
            || self.own_note_tools().any(|note| note == name)
            || matches!(name, "AskUser" | "Voice" | crate::leave_alone::TOOL | crate::engine::tools::TELL_VOICE)
    }

    /// Whether a live voice's call of `name` is answered at once, with no
    /// words around it: her `text_side` (answered at the talk's door), and
    /// what the app she stands in names instant (`live.instant`). The one
    /// place that says so; the voice's prompt names the app's.
    pub(crate) fn is_instant(&self, name: &str) -> bool {
        name == crate::engine::tools::TEXT_SIDE
            || self.active_skill.as_ref().is_some_and(|app| app.live.instant.iter().any(|n| n == name))
    }

    /// The instant tools a live voice has of the apps she does not stand in:
    /// what each names `live.instant`, of what it offers her from here
    /// (`Tools::offered_here`, the one rule of who is offered what). None
    /// where the turn reaches no app at all (`AppTool` withheld). The one
    /// place that says so: her tools, her prompt, what a call by such a name
    /// runs and the gate all read it. A call runs as `AppTool` runs it.
    pub(crate) fn instant_elsewhere(&self) -> Vec<InstantElsewhere<'_>> {
        if self.session_spec.driver != Driver::LiveVoice || self.withheld_from_any_hand("AppTool") {
            return Vec::new();
        }
        let mut taken = HashSet::new();
        self.skills_here()
            .flat_map(|(app, _)| self.tools.builtins.offered_here(app).into_iter().map(move |tool| (app, tool)))
            .filter(|(app, tool)| app.live.instant.contains(&tool.name))
            .map(|(app, tool)| InstantElsewhere { name: self.name_from_elsewhere(app, &tool.name), app: &app.name, tool })
            .filter(|held| a_service_takes(&held.name) && taken.insert(held.name.clone()))
            .collect()
    }

    /// What a voice calls `app`'s instant tool `tool` away from it: its own
    /// name, unless the engine, a card, the place she stands in or another
    /// installed app has that name too. Read from what is installed, not from
    /// what is reached now, so no name changes hands during a talk.
    fn name_from_elsewhere(&self, app: &Skill, tool: &str) -> String {
        let engines = crate::engine::tools::canonical_tool_name(tool).is_some()
            || VOICE_HAND.iter().any(|card| wire_name(card) == tool);
        let places = self.active_skill.as_ref().is_some_and(|here| {
            here.tool_defs.iter().any(|t| t.name == tool) || here.live.instant.iter().any(|n| n == tool)
        });
        let another = |other: &Skill| other.name != app.name && other.live.instant.iter().any(|n| n == tool);
        match engines || places || self.installed_skills.iter().any(another) {
            true => format!("{}__{tool}", app.name),
            false => tool.to_string(),
        }
    }

    /// Whether the call `name` with `args` is kept from this turn:
    /// [`AgentEngine::is_withheld`] by its name, and for `AppTool`, which is
    /// never in a voice's hand, by the action it names: an instant one she
    /// holds from elsewhere is hers. A call beyond the turn's level goes on
    /// to the permission gate, which refuses it and says why.
    pub(crate) fn is_withheld_call(&self, name: &str, args: &serde_json::Value) -> bool {
        let names = |held: &InstantElsewhere<'_>| args["app"] == held.app && args["tool"] == held.tool.name.as_str();
        self.is_kept(name) && !(name == "AppTool" && self.instant_elsewhere().iter().any(names))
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
        if self.off_host(name) {
            return "this Mac's own tools are its account's, not this turn's";
        }
        match self.session_spec.driver == Driver::LiveVoice && !self.in_hand(name) {
            true => "not in your hand: ask your text side (text_side, op ask)",
            false => "withheld: not available on this turn",
        }
    }

    /// A tool of this Mac's host in a turn whose data is not this Mac's
    /// account's (`session_policy::host_is_theirs`): never offered, and
    /// refused if named (`is_withheld`), at any level.
    pub(crate) fn off_host(&self, name: &str) -> bool {
        !self.tools.builtins.host_is_theirs() && self.tools.reaches_host(name)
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

    /// Whether this turn may keep that the person wants a matter left alone
    /// (`leave_it`): Ling's or Yinyue's, at the owner's own table, in a run
    /// the person's use claims. Never a mission, a subagent or a delegate, a
    /// guest, another person, or a turn held to an app's own tools. The one
    /// place that decides it; `is_withheld` withholds the tool from every
    /// other turn, and `Tools::their_lines` has none to keep one by on a turn
    /// that answers nobody.
    pub(crate) fn keeps_a_no(&self) -> bool {
        let one_of_them = matches!(self.agent_id.as_deref(), Some(LEAD_AGENT_ID | COMPANION_AGENT_ID));
        one_of_them
            && self.session_spec.driver == Driver::Typed
            && self.owners_own()
            && crate::engine::session_policy::person_under(self.session_spec.policy.as_ref()).is_some()
            && self.active_mission.is_none()
            && self.parent_agent_id.is_none()
            && self.tools.builtins.delegation_depth() == 0
            && !self.tools.builtins.delegated_session
            && (self.active_skill.is_none() || self.place_tools() == PlaceTools::WithHers)
    }

    /// The names of the tools sent in full where the turn holds a whole set
    /// beside a shorter hand: at an app's place where she has hers too, and
    /// on the companion's turn the person asked her, anywhere. `None`
    /// elsewhere. The prompt's voice goes by these, not by the directory: the
    /// companion talks, she does not code.
    pub(crate) fn offered_names_at_an_app(&self, allowed: Option<&HashSet<String>>) -> Option<HashSet<String>> {
        let short_hand = self.place_tools() == PlaceTools::WithHers
            || self.companion_turn() == Some(CompanionTurn::Asked);
        short_hand.then(|| self.in_hand_names(allowed))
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

/// Whether a voice's service takes `name` for a tool: one it does not take
/// would fail the whole talk, for an app she does not even stand in.
fn a_service_takes(name: &str) -> bool {
    name.len() <= LONGEST_NAME && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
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
