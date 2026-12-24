//! In-memory representation of a skill — the engine's runtime record
//! for an extension bundle. Parsed by `extensions::skills` from
//! `SKILL.md` on disk; consumed by the engine for session activation,
//! permission grants, tool registration, and capability dispatch.
//!
//! The struct lives in `engine/` because every field is something the
//! engine reads or routes against. Disk-level concerns (frontmatter
//! splitter, file discovery, marketplace fetch) stay in `extensions/`.

use super::params::SessionParams;
use crate::engine::permission::Grants as SkillPermission;
use crate::engine::skill_tool::SkillToolDef;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Whether outside agents need the owner's per-app switch.
#[derive(Debug, Default, Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum OutsideAgents {
    #[default]
    Open,
    Closed,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct AppConfig {
    /// How to launch: "web" (serve static files), "bash" (run script), "url" (open URL).
    pub launcher: String,
    /// Entry point: filename (web/bash) or URL (url launcher).
    pub entry: String,
    /// Optional settings page, a relative file path inside a web skill.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings: Option<String>,
    /// The name the launcher shows for the app ("CFO", "Apple Shifu"). Absent →
    /// the skill's own name. The app declares it; the engine names no app.
    #[serde(default)]
    pub title: Option<String>,
    /// Suggested panel width in pixels.
    #[serde(default)]
    pub width: Option<u32>,
    /// Suggested panel height in pixels.
    #[serde(default)]
    pub height: Option<u32>,
    /// Whether the launcher offers this app as a tab. Default true — declaring
    /// `list: false` keeps a skill that is installed but not finished out of
    /// the way without uninstalling it, so it still runs when opened directly.
    #[serde(default = "listed_by_default")]
    pub list: bool,
    /// Device features the app's page may ask the browser for, e.g. `[camera]`,
    /// `[microphone]`.
    /// Drives the frame's `allow` attribute and the page's `Permissions-Policy`;
    /// anything not declared here is denied. Only names in [`DEVICE_FEATURES`]
    /// count — each one needs the Mac shell to carry its usage text.
    #[serde(default)]
    pub allow: Vec<String>,
    /// The skill's manifest of heavy files that are fetched after install, a
    /// path inside the skill (`assets.json`). Absent → every file ships with
    /// the skill. See `doc/asset-pack-spec.md`.
    #[serde(default)]
    pub assets: Option<String>,
}

fn listed_by_default() -> bool {
    true
}

/// The device features an app page can declare in `app.allow`. Adding one here
/// means the Mac shell must also carry its Info.plist usage description and
/// hardened-runtime entitlement, or macOS stops the app on first use.
pub const DEVICE_FEATURES: &[&str] = &["camera", "microphone"];

impl AppConfig {
    /// Whether the page declared `feature` — and the engine knows it.
    pub fn allows(&self, feature: &str) -> bool {
        DEVICE_FEATURES.contains(&feature) && self.allow.iter().any(|f| f == feature)
    }

    /// The `Permissions-Policy` header for this app's pages: each known device
    /// feature is `(self)` when declared, `()` (nobody) otherwise.
    pub fn permissions_policy(&self) -> String {
        DEVICE_FEATURES
            .iter()
            .map(|f| {
                let who = if self.allows(f) { "(self)" } else { "()" };
                format!("{f}={who}")
            })
            .collect::<Vec<_>>()
            .join(", ")
    }
}

/// One sidecar file resolved from a primary item's stem — a lyric file next to
/// a song, a cover next to a photo. `subdir` names an entry in
/// [`SyncConfig::subdirs`]; `suffix` is inserted between the stem and the
/// extension (`"聽海"` + `" (Karaoke)"` + `.mp3`).
#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct SyncCompanion {
    pub name: String,
    pub exts: Vec<String>,
    #[serde(default)]
    pub subdir: Option<String>,
    #[serde(default)]
    pub suffix: Option<String>,
}

/// What an app lets its owner share of its sync folder with the household.
/// Declaring it only offers the switch: nothing is shared until the owner
/// turns it on (`server::people::share`).
#[derive(Debug, Serialize, Deserialize, Clone, Default)]
pub struct SyncShare {
    /// The app's named lists of items, shown with them.
    #[serde(default)]
    pub lists: Option<ShareLists>,
}

/// Where an app keeps its lists of items: a JSON object holding, under
/// `key`, an array of objects with a `name` and, under `items`, the file
/// names of its items in order. Nothing else of the file is shared.
#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct ShareLists {
    /// In the app's data folder, or for the home account beside the app's
    /// own files.
    pub file: String,
    pub key: String,
    pub items: String,
}

/// A directory the skill asks the engine to serve to paired devices.
///
/// The engine reads this and does something entirely generic with it — it
/// never learns what the files mean. See `doc/skill-spec.md` § Device sync for
/// why this is declarative rather than a module per app.
#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct SyncConfig {
    /// Directory to serve. Tilde-expandable (`~/Music/DJ`).
    pub dir: String,
    /// Extensions that count as a primary item. Everything else in `dir` is
    /// only reachable as a companion.
    pub items: Vec<String>,
    /// Named subdirectories the skill may serve from, e.g. `karaoke: .karaoke`.
    /// A request may only name a key here — never a path.
    #[serde(default)]
    pub subdirs: std::collections::HashMap<String, String>,
    #[serde(default)]
    pub companions: Vec<SyncCompanion>,
    /// When set, changes under `dir` are announced as `<topic>/library-changed`
    /// so devices sync on push instead of polling.
    #[serde(default)]
    pub topic: Option<String>,
    /// A command the engine runs in the background each time a device lists
    /// the items (`GET …/items`), at most one run per skill at a time — the
    /// skill's chance to bring its folder up to date while no page of it is
    /// open. Never delays the listing; a run already going means no new one.
    #[serde(rename = "on-list", alias = "on_list", default)]
    pub on_list: Option<String>,
    /// When set, the owner may share the folder, read only (`SyncShare`).
    #[serde(default)]
    pub share: Option<SyncShare>,
}

/// What a skill keeps on linggen.dev for the signed-in account. Declaring it
/// makes the skill need an account: a session bound to it refuses a turn when
/// signed out. The engine does all the talking — a skill never calls out.
/// See `doc/skill-spec.md` § Cloud.
#[derive(Debug, Serialize, Deserialize, Clone, Default)]
pub struct CloudConfig {
    /// What under the skill directory is kept in step across the account's
    /// devices: pulled at a turn's edges, pushed after a call that changed
    /// it. One file (`save: data/state.json`, stored as its text), or a list
    /// of files and folders stored together as one bundle.
    #[serde(default)]
    pub save: Option<SavePaths>,
    /// Names under the save never kept in the cloud — a file or folder with
    /// one of these names, at any depth, is neither pushed, pulled nor
    /// removed by a pull (`skip: [art]`: pictures stay on the device).
    #[serde(default)]
    pub skip: Vec<String>,
    /// Which of two copies of the save is further on, when both moved: an
    /// ordered list of comparisons over one JSON file of the save
    /// (`account/cloud_save/further.rs`). Read at use, so a shape the engine
    /// cannot read only warns, and the other copy wins as without it.
    #[serde(default)]
    pub further: Option<serde_json::Value>,
    /// Top-level keys of `further.file` that are not progress — stamped by
    /// reading or by the clock, not by play. They are left out when the
    /// engine asks whether this machine's save moved or whether two copies
    /// agree, so a stamp alone is no change and makes no conflict copy
    /// (`account/cloud_save/files.rs`). Needs a readable `further`.
    #[serde(default)]
    pub ignore: Vec<String>,
    /// A rolling token window on linggen.dev, named by the site. Each turn's
    /// tokens are reported to it; a spent window refuses the next turn.
    #[serde(default)]
    pub meter: Option<String>,
}

/// `cloud.save`: one path, or several kept as one bundle.
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(untagged)]
pub enum SavePaths {
    One(String),
    Many(Vec<String>),
}

impl SavePaths {
    pub fn paths(&self) -> Vec<&str> {
        match self {
            SavePaths::One(p) => vec![p.as_str()],
            SavePaths::Many(ps) => ps.iter().map(String::as_str).collect(),
        }
    }

    /// The single-file form, whose cloud copy is the file's own text.
    pub fn is_one(&self) -> bool {
        matches!(self, SavePaths::One(_))
    }
}

impl From<&str> for SavePaths {
    fn from(p: &str) -> Self {
        SavePaths::One(p.to_string())
    }
}

/// How a skill's quests take facts the engine hears about — a paired phone
/// saying "this kind of thing happened, at this time". The engine never
/// learns what a kind means: it looks the kind up here and runs the skill's
/// own quest writer. See `doc/skill-spec.md` § Quests.
#[derive(Debug, Serialize, Deserialize, Clone, Default, PartialEq, Eq)]
pub struct QuestsConfig {
    /// The skill's one writer of its quest file, run in the skill's working
    /// folder: `{id}` and `{at}` are filled with a validated quest id and a
    /// UTC time (`2026-09-24T14:03:11Z`). It must never move `done_at` back,
    /// and exits 0 once the file holds the stamp (or a later one).
    pub stamp: String,
    /// Fact kind → the quest id it stamps (`photos-clean: shifu-clear`).
    #[serde(default)]
    pub facts: std::collections::BTreeMap<String, String>,
}

/// A line the skill may have Yinyue tell a closed phone (`notices:`), pushed
/// by the Mac — see `doc/phone-push-spec.md`. The engine names no app: it
/// carries the declaration, runs `facts` when the skill's `after` mission
/// ends, and hands her the skill's `prompt` with what `facts` printed.
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
pub struct NoticeDecl {
    /// The line's id; the herald knows it as `<skill>.<line>`.
    pub line: String,
    pub tier: NoticeTier,
    /// Her job for this line, a file in the skill's folder.
    pub prompt: String,
    /// The skill's mission whose finishing raises the line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
    /// Prints the notice (`{key, facts, route?, until?}`), or nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub facts: Option<String>,
}

/// Whose an app's data is (`data:`): `per-account` — every account that may
/// use the app keeps its own (`account::data::app_root`). An app that
/// declares nothing is the Mac's home account's alone. See
/// `doc/skill-spec.md` § Data per account.
#[derive(Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum DataScope {
    PerAccount,
}

/// How much a line may interrupt: the herald's three tiers.
#[derive(Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum NoticeTier {
    Warning,
    Hand,
    Record,
}

/// Where the skill's sessions stand for each agent: the text the engine puts
/// under `## Where you are` when that agent speaks there, and whether the
/// agent is there at all yet. Keyed by agent id. The engine names no app and
/// no agent here: it reads whatever the skill declares for whoever speaks.
/// See `doc/skill-spec.md` § Place.
/// An entry that doesn't read (an unknown key, a wrong type) is logged and
/// kept as [`PlaceEntry::Broken`]: that agent stays away, never let in
/// ungated; the rest of the skill still loads.
#[derive(Debug, Serialize, Clone, Default, PartialEq, Eq)]
#[serde(transparent)]
pub struct Places(pub std::collections::BTreeMap<String, PlaceEntry>);

impl<'de> Deserialize<'de> for Places {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let raw = std::collections::BTreeMap::<String, serde_json::Value>::deserialize(d)?;
        Ok(Places(
            raw.into_iter()
                .filter_map(|(agent, value)| place_entry(agent, value))
                .collect(),
        ))
    }
}

/// One `place.<agent>` entry; [`PlaceEntry::Broken`] when it doesn't read.
fn place_entry(agent: String, value: serde_json::Value) -> Option<(String, PlaceEntry)> {
    let entry = serde_json::from_value(value).unwrap_or_else(|e| {
        tracing::warn!("skill place.{agent}: {e}; that agent stays away");
        PlaceEntry::Broken
    });
    Some((agent, entry))
}

/// One agent's place in a skill: plain text, or text with a presence gate.
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(untagged)]
pub enum PlaceEntry {
    Text(String),
    Gated(GatedPlace),
    /// An entry that didn't read. A gate written wrong keeps its agent
    /// away rather than letting it in early.
    #[serde(skip_deserializing)]
    Broken,
}

/// A place with a presence gate. Only these keys: a misspelt one is an
/// error, never a gate silently missing.
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct GatedPlace {
    #[serde(default)]
    pub text: Option<String>,
    /// The agent is absent from the skill's sessions until this state
    /// the skill keeps is set.
    #[serde(default)]
    pub absent_until: Option<StateFlag>,
    /// The skill's own tools this agent never calls, wherever it stands
    /// and however it reaches them (a game's story moves are its
    /// storyteller's). Absent: nothing is withheld. Only the skill's own,
    /// model-facing tools may be named: the skill is refused at load
    /// otherwise (`extensions::skills`).
    #[serde(default)]
    pub withhold: Vec<String>,
}

/// A value the skill keeps in one of its own JSON files: `path` is a
/// dot-separated key path inside `file` (relative to the skill folder).
/// Set = present and not `null`, `false`, `0`, `""`, `[]` or `{}`.
///
/// `session_file` is the file a session bound to session params reads
/// instead (`data/saves/{{session.save}}/state.json`): used when the session
/// holds every `{{session.<name>}}` it names, `file` otherwise.
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
pub struct StateFlag {
    pub file: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_file: Option<String>,
}

impl Places {
    /// The place text the skill declares for `agent`, if any.
    pub fn text_for(&self, agent: &str) -> Option<&str> {
        let text = match self.0.get(agent)? {
            PlaceEntry::Text(t) => Some(t.as_str()),
            PlaceEntry::Gated(g) => g.text.as_deref(),
            PlaceEntry::Broken => None,
        }?;
        Some(text.trim()).filter(|t| !t.is_empty())
    }

    /// The skill's own tools it withholds from `agent` (`withhold`).
    pub fn withheld_from(&self, agent: &str) -> &[String] {
        match self.0.get(agent) {
            Some(PlaceEntry::Gated(g)) => &g.withhold,
            _ => &[],
        }
    }

    /// Every name any agent's entry withholds, with the agent: what the
    /// load checks against the skill's own tools.
    pub fn all_withheld(&self) -> impl Iterator<Item = (&str, &str)> {
        self.0.iter().flat_map(|(agent, entry)| {
            let names: &[String] = match entry {
                PlaceEntry::Gated(g) => &g.withhold,
                _ => &[],
            };
            names.iter().map(move |n| (agent.as_str(), n.as_str()))
        })
    }

    /// Whether `agent` is absent from this skill's sessions right now: its
    /// entry is broken, or it declares `absent_until` and the flag in
    /// `folder` (the app's folder as the account has it) is not set. A file
    /// that can't be read or parsed leaves the flag unset.
    pub fn is_absent(&self, agent: &str, folder: &std::path::Path) -> bool {
        self.is_absent_in(agent, folder, &SessionParams::new())
    }

    /// [`Self::is_absent`] for a session bound to `params`: the flag is read
    /// from the file those values name (`StateFlag::session_file`).
    pub fn is_absent_in(
        &self,
        agent: &str,
        folder: &std::path::Path,
        params: &SessionParams,
    ) -> bool {
        match self.0.get(agent) {
            Some(PlaceEntry::Broken) => true,
            Some(PlaceEntry::Gated(g)) => g
                .absent_until
                .as_ref()
                .is_some_and(|f| !f.is_set_in(folder, params)),
            _ => false,
        }
    }

    /// Whether the skill gates `agent` at all: a declared `absent_until`,
    /// or an entry too broken to read one from.
    pub fn is_gated(&self, agent: &str) -> bool {
        match self.0.get(agent) {
            Some(PlaceEntry::Broken) => true,
            Some(PlaceEntry::Gated(g)) => g.absent_until.is_some(),
            _ => false,
        }
    }
}

impl StateFlag {
    /// Read the flag from `folder`, the app's folder as the account it is
    /// read for has it. A file path that is absolute or climbs out of the
    /// folder is never read.
    pub fn is_set(&self, folder: &std::path::Path) -> bool {
        self.is_set_in(folder, &SessionParams::new())
    }

    /// [`Self::is_set`], read from the file a session bound to `params`
    /// reads ([`Self::file_for`]).
    pub fn is_set_in(&self, folder: &std::path::Path, params: &SessionParams) -> bool {
        let file = self.file_for(params);
        let rel = std::path::Path::new(&file);
        let inside = rel
            .components()
            .all(|c| matches!(c, std::path::Component::Normal(_)));
        if !inside {
            return false;
        }
        std::fs::read_to_string(folder.join(rel))
            .ok()
            .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
            .is_some_and(|json| value_is_set(value_at(&json, &self.path)))
    }
}

impl StateFlag {
    /// The file to read for a session bound to `params`: `session_file` with
    /// its values filled in when the session holds every one it names, else
    /// `file`. The path is checked to stay inside the skill folder after.
    pub fn file_for(&self, params: &SessionParams) -> String {
        let Some(template) = &self.session_file else {
            return self.file.clone();
        };
        let names = super::params::names_in(template);
        if names.is_empty() || !names.iter().all(|n| params.contains_key(n)) {
            return self.file.clone();
        }
        super::params::render(template, |token| {
            let name = token.strip_prefix(super::params::PLACEHOLDER_PREFIX)?;
            params.get(name).cloned()
        })
    }
}

/// The value at a dot-separated key path.
fn value_at<'a>(json: &'a serde_json::Value, path: &str) -> Option<&'a serde_json::Value> {
    path.split('.')
        .filter(|k| !k.is_empty())
        .try_fold(json, |v, key| v.get(key))
}

fn value_is_set(value: Option<&serde_json::Value>) -> bool {
    use serde_json::Value;
    match value {
        None | Some(Value::Null) | Some(Value::Bool(false)) => false,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|f| f != 0.0),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
        Some(Value::Bool(true)) => true,
    }
}

/// How a message sent while the skill's session is mid-turn meets that turn.
/// See `doc/skill-spec.md` § Queue.
#[derive(Debug, Serialize, Deserialize, Clone, Copy, Default, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum QueueMode {
    /// The message steers: the running turn stops at its next step and the
    /// message is taken up (ordinary chat).
    #[default]
    Steer,
    /// The message waits for the whole turn — tools, words, an open question —
    /// and runs once the turn is over (a game whose turn must play out).
    AfterTurn,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(tag = "type")]
pub enum SkillSource {
    Global,
    Project,
    Compat { label: String },
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct Skill {
    pub name: String,
    pub description: String,
    pub content: String,
    pub source: SkillSource,
    #[serde(default)]
    pub tool_defs: Vec<SkillToolDef>,
    #[serde(default)]
    pub argument_hint: Option<String>,
    #[serde(default)]
    pub disable_model_invocation: bool,
    #[serde(default = "default_user_invocable")]
    pub user_invocable: bool,
    #[serde(default)]
    pub allowed_tools: Option<Vec<String>>,
    /// Skills that the agent may invoke via the `Skill` tool while this skill
    /// is active in a session. Mirrors the mission-frontmatter field of the
    /// same name. Semantics:
    /// - omitted → default to `[<this skill's name>]` (only the skill itself)
    /// - `["*"]` → no whitelist (any installed skill reachable)
    /// - `["a", "b", …]` → exactly those skills (the active skill is
    ///   automatically included)
    #[serde(default)]
    pub allow_skills: Option<Vec<String>>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub context: Option<String>,
    /// The skill uses memory. When set, a session bound to this skill stands
    /// in its own dir (`~/.linggen/skills/<name>`) for every memory call
    /// (`engine/tools/memory_mcp.rs::memory_place`): its writes are filed
    /// there and its recall sees only rows under it — so a focused app (e.g.
    /// CFO) only ever sees/writes its own memory, never the shared store.
    /// The value itself is no longer a namespace (the store dropped
    /// `contexts`, 2026-10-04); any non-empty value opts in.
    /// Omitted → the skill's memory (if it has the tools) stands at its
    /// session cwd like any other session.
    #[serde(default)]
    pub memory_context: Option<String>,
    /// When `memory_context` is set, the engine also auto-recalls the
    /// skill's dir into each turn. These tune that scoped recall (per-app):
    /// cosine floor and how many rows to inject. Omitted → engine defaults
    /// (0.6 floor, 3 rows). Ignored when `memory_context` is absent.
    #[serde(default)]
    pub memory_recall_min_score: Option<f32>,
    #[serde(default)]
    pub memory_recall_count: Option<usize>,
    #[serde(default)]
    pub agent: Option<String>,
    #[serde(default)]
    pub trigger: Option<String>,
    #[serde(default)]
    pub app: Option<AppConfig>,
    /// Permission request — if set, user is prompted to approve before skill runs.
    #[serde(default)]
    pub permission: Option<SkillPermission>,
    /// Optional starting cwd for sessions invoking this skill. Tilde-expandable
    /// (`~/.linggen`). When omitted, its sessions start in the skill's own
    /// folder ([`Skill::working_dir`]).
    /// Mirrors the `cwd:` field in mission frontmatter.
    #[serde(default)]
    pub cwd: Option<String>,
    /// Install script path relative to skill directory. Run once on install.
    #[serde(default)]
    pub install: Option<String>,
    /// Directory this skill wants served to paired devices. The engine wires a
    /// generic file-sync surface from it — see `SyncConfig`.
    #[serde(default)]
    pub sync: Option<SyncConfig>,
    /// What this skill keeps on linggen.dev for the signed-in account — see
    /// `CloudConfig`.
    #[serde(default)]
    pub cloud: Option<CloudConfig>,
    /// Paths under the skill folder (files or folders) that are the person's
    /// own — edited or written by them — and come through an update
    /// unchanged, beside the fixed roots, `cloud.save`/`cloud.skip` and
    /// `*.local.*` files. See `doc/skill-spec.md` § What an update keeps.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keep: Vec<String>,
    /// The Linggen Cloud product this skill's turns bill to (sent as
    /// X-Linggen-App). Absent: the shared 'linggen' bucket. Declared by the
    /// skill so the engine never names an app — see `doc/skill-spec.md`
    /// § Product.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub product: Option<String>,
    /// Starter prompts shown as buttons above the skill's chat — see
    /// `doc/session.md` § Suggestions.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub suggestions: Vec<String>,
    /// The skill's tools hand each turn its closing question (`ask` in their
    /// result); when the model ends a turn without asking it, the engine asks
    /// it. See `doc/skill-spec.md` § Closing question.
    #[serde(default)]
    pub closing_ask: bool,
    /// Whether a busy-time message steers the running turn or waits for it.
    #[serde(default)]
    pub queue: QueueMode,
    /// Whether outside agents require the owner's switch to use this app.
    #[serde(default)]
    pub outside_agents: OutsideAgents,
    /// `memory-scan: false`: what is said in the app's turns is practice or
    /// play, not fact. A look beside a live talk there writes memory only
    /// under her own `remember` ask (`tools::memory_mcp`, the one place that
    /// decides); the nightly scan reads the same word in its own script
    /// (`linggen-memory/scan/linggen_rows.sh` `stays_out`). See
    /// `doc/skill-spec.md` § Memory scan.
    #[serde(default)]
    pub practice: bool,
    /// Whose its data is — see [`DataScope`]. Installed skills only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<DataScope>,
    /// Which phone facts stamp which of the skill's quests, and how.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quests: Option<QuestsConfig>,
    /// Lines it may push to a closed phone — see [`NoticeDecl`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notices: Vec<NoticeDecl>,
    /// Where the skill's sessions stand for each agent — see [`Places`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<Places>,
    /// The agents at the skill's sessions' table, the lead first
    /// (`members: [ling, yinyue]`). Empty: the lead agent alone.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub members: Vec<String>,
    /// The real-world facts the engine reads for this skill (`senses:
    /// [weather]`) — see `crate::senses` and `doc/skill-spec.md` § Senses.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub senses: Vec<String>,
    /// The verbs the skill may write to the activity log under its own name
    /// (`activity-verbs: [archive, import]`) — `POST /api/activity` refuses
    /// any other. See `doc/perception-spec.md` §3.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub activity_verbs: Vec<String>,
    /// The small file in its own folder, and the fields of it, that make the
    /// app's one line in the world block (`world-line:`). Installed skills
    /// only. See `doc/perception-spec.md` §2.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub world_line: Option<crate::perception::apps::WorldLine>,
    /// What it offers, by problem key, when the resident raises one
    /// (`offers:`) — a tool of its own or a view of its page, tapped by the
    /// person. See `doc/perception-spec.md` §5.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub offers: Vec<crate::perception::offer::Declared>,
    /// The values a session of this skill may be bound to (`session-params:`)
    /// — see [`super::params`] and `doc/skill-spec.md` § Session parameters.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub session_params: std::collections::BTreeMap<String, super::params::SessionParamDef>,
    /// How it stands in a live talk (`live:`) — see [`LiveDecl`].
    #[serde(default, skip_serializing_if = "LiveDecl::is_empty")]
    pub live: LiveDecl,
    /// Filesystem path to the skill directory (set at load time, not serialized to clients).
    #[serde(skip)]
    pub skill_dir: Option<PathBuf>,
}

/// How an app stands in a live talk (`live:` in its frontmatter;
/// design-one-agent-many-models § 5.1).
#[derive(Debug, Serialize, Deserialize, Clone, Default, PartialEq, Eq)]
pub struct LiveDecl {
    /// Its tools a live voice calls herself, answered at once with no words
    /// around them (`instant: [write_board, next_unit]`). Any other of its
    /// tools is her text side's work. Its page's own tools are named here
    /// too: the voice's prompt names them all.
    #[serde(default)]
    pub instant: Vec<String>,
    /// The modes of a talk it takes (`modes: [realtime]`): `realtime` (a live
    /// voice model, her text side beside it) and `cascade` (speech written
    /// down, the session's own model, its reply read aloud). Absent: both.
    /// Kept as the words the app wrote; the server reads them
    /// (`server::live_talk::mode`), the one place that knows the modes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub modes: Vec<String>,
}

impl LiveDecl {
    pub fn is_empty(&self) -> bool {
        self.instant.is_empty() && self.modes.is_empty()
    }
}

impl Skill {
    /// Where a session of this skill works when nobody chose a folder: its
    /// declared `cwd:`, else its own folder.
    pub fn working_dir(&self) -> PathBuf {
        if let Some(cwd) = self.cwd.as_deref().filter(|c| !c.trim().is_empty()) {
            return crate::util::resolve_path(std::path::Path::new(cwd));
        }
        let dir = self
            .skill_dir
            .clone()
            .unwrap_or_else(|| crate::paths::global_skills_dir().join(&self.name));
        crate::util::resolve_path(&dir)
    }

    /// Whether this skill keeps `agent` away right now (`place.<agent>.
    /// absent_until`), in a session bound to `params`: the gate's state is
    /// read from the file those values name (`StateFlag::session_file`), in
    /// the app's folder as `reach`'s account has it (`AppReach::folder`) — a
    /// flag is an account's own. A gate whose state can't be read, or that
    /// no reach reaches (`None`), keeps the agent away; an agent the skill
    /// declares no gate for is always there.
    pub fn keeps_away_in(
        &self,
        agent: &str,
        params: &SessionParams,
        reach: Option<&crate::account::data::AppReach>,
    ) -> bool {
        let Some(places) = &self.place else {
            return false;
        };
        match (&self.skill_dir, reach) {
            (Some(dir), Some(reach)) => places.is_absent_in(agent, &reach.folder(dir), params),
            _ => places.is_gated(agent),
        }
    }

    /// Whether this skill keeps its tool `tool` from `agent`
    /// (`place.<agent>.withhold`): asked by every way an agent reaches a
    /// skill's tool (`turn_place::toolset` § kept from a member).
    pub fn withholds(&self, agent: &str, tool: &str) -> bool {
        self.place
            .as_ref()
            .is_some_and(|p| p.withheld_from(agent).iter().any(|n| n == tool))
    }
}

fn default_user_invocable() -> bool {
    true
}

#[cfg(test)]
mod place_tests {
    use super::*;

    fn places(yaml: &str) -> Places {
        serde_norway::from_str(yaml).unwrap()
    }

    #[test]
    fn a_place_is_plain_text_or_text_with_a_gate() {
        let p = places(
            "ling: \"You run the world here.\"\n\
             yinyue:\n  text: \"Beside the player.\"\n  absent_until: {file: data/state.json, path: companion.joined}\n",
        );
        assert_eq!(p.text_for("ling"), Some("You run the world here."));
        assert_eq!(p.text_for("yinyue"), Some("Beside the player."));
        assert_eq!(p.text_for("memory"), None);
    }

    #[test]
    fn a_bad_place_entry_is_dropped_and_the_rest_reads() {
        let p = places(
            "ling: \"Here.\"\n\
             yinyue:\n  absent_untl: {file: data/state.json, path: companion.joined}\n\
             memory:\n  text: [1, 2]\n",
        );
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(p.text_for("ling"), Some("Here."));
        assert!(
            p.is_absent("yinyue", dir.path()),
            "a misspelt gate keeps its agent away, never lets it in"
        );
        assert!(
            p.is_absent("memory", dir.path()),
            "a wrong type keeps only its agent away"
        );
        assert!(!p.is_absent("ling", dir.path()));
        assert_eq!(p.text_for("yinyue"), None);
        let skill = "---\nname: x\ndescription: y\nplace:\n  ling: {text: 5}\n---\nbody";
        let parsed =
            crate::extensions::skills::parse_skill_text(skill, super::SkillSource::Project);
        let place = parsed.expect("the skill still loads").place.unwrap();
        assert_eq!(place.0.get("ling"), Some(&PlaceEntry::Broken));
    }

    #[test]
    fn absent_until_the_skill_sets_its_flag() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("data")).unwrap();
        let p =
            places("yinyue:\n  absent_until: {file: data/state.json, path: companion.joined}\n");
        let write = |json: &str| std::fs::write(dir.path().join("data/state.json"), json).unwrap();

        assert!(p.is_absent("yinyue", dir.path()), "no file yet: absent");
        write(r#"{"companion": null}"#);
        assert!(p.is_absent("yinyue", dir.path()));
        write(r#"{"companion": {"joined": "2026-09-18"}}"#);
        assert!(!p.is_absent("yinyue", dir.path()));
        assert!(!p.is_absent("ling", dir.path()), "no gate: always present");
        assert_eq!(p.text_for("yinyue"), None, "a gate alone carries no text");
    }

    #[test]
    fn a_flag_never_reads_outside_the_skill_folder() {
        let dir = tempfile::tempdir().unwrap();
        for file in ["../state.json", "/etc/hosts"] {
            let flag = StateFlag {
                file: file.into(),
                path: "x".into(),
                session_file: None,
            };
            assert!(!flag.is_set(dir.path()), "{file}");
        }
    }

    /// The bound file is read only when the session holds every value it
    /// names; a value that would climb out of the folder reads nothing.
    #[test]
    fn a_bound_session_reads_its_own_file() {
        let flag = StateFlag {
            file: "data/state.json".into(),
            path: "x".into(),
            session_file: Some("data/saves/{{session.save}}/state.json".into()),
        };
        let bound = |v: &str| SessionParams::from([("save".to_string(), v.to_string())]);
        assert_eq!(flag.file_for(&SessionParams::new()), "data/state.json");
        assert_eq!(flag.file_for(&bound("lx")), "data/saves/lx/state.json");
        let other = SessionParams::from([("world".to_string(), "w".to_string())]);
        assert_eq!(flag.file_for(&other), "data/state.json");

        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("state.json"), r#"{"x":1}"#).unwrap();
        let climbing = StateFlag {
            file: "nothing.json".into(),
            path: "x".into(),
            session_file: Some("data/{{session.save}}/state.json".into()),
        };
        assert!(!climbing.is_set_in(dir.path(), &bound("../..")));
    }
}
