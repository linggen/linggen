pub use crate::extensions::marketplace;

pub mod assets_link;

use crate::engine::skill_tool::{SkillParamDef, SkillToolDef};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use tokio::sync::Mutex;

/// Built-in data tool auto-registered for every skill with `app`.
/// The agent calls it to refresh the skill's dashboard UI; the engine emits
/// a `ContentBlockUpdate` carrying the `page` payload, which the skill's
/// iframe picks up via `onContentBlock`. No shell command — `cmd` empty
/// makes this a data tool (see SkillToolDef::execute).
fn page_update_tool_def() -> SkillToolDef {
    let mut args = BTreeMap::new();
    args.insert(
        "body".to_string(),
        SkillParamDef {
            param_type: "array".to_string(),
            required: false,
            default: None,
            description: "Array of body widgets stacked vertically (main content). \
                 Widget shapes are defined in the skill's SKILL.md (e.g. `info`, \
                 `table`, `action-cards`, `progress`)."
                .to_string(),
            items: None,
        },
    );
    args.insert(
        "top_bar".to_string(),
        SkillParamDef {
            // Shape varies per skill — keep param_type permissive so the LLM
            // can pick whichever the active skill teaches.
            param_type: "array".to_string(),
            required: false,
            default: None,
            description: "Optional top-of-dashboard section. Shape is defined by the active \
                 skill's SKILL.md."
                .to_string(),
            items: None,
        },
    );
    args.insert(
        "footer".to_string(),
        SkillParamDef {
            param_type: "object".to_string(),
            required: false,
            default: None,
            description: "Optional footer section. Shape is defined by the active skill's \
                 SKILL.md."
                .to_string(),
            items: None,
        },
    );
    args.insert(
        "body_patch".to_string(),
        SkillParamDef {
            // Some skills use an array of selector patches (`[{match, widget}]`),
            // others use a single object keyed by section (`{section, cards}`).
            // Leave param_type as `array` for back-compat with existing
            // selector-style skills; the renderer normalizes either shape.
            param_type: "array".to_string(),
            required: false,
            default: None,
            description: "Partial body update — preserves widgets the patch doesn't touch. \
                 Shape is defined by the active skill's SKILL.md (some skills use \
                 selector patches, others key by section)."
                .to_string(),
            items: None,
        },
    );
    SkillToolDef {
        name: "PageUpdate".to_string(),
        description: "Refresh the skill's dashboard UI. Pass `top_bar`, `body`, `footer`, \
             and/or `body_patch` as top-level arguments — omit any section you \
             don't want to change (previous values persist). At least one must be \
             provided and non-empty. **All payload shapes (widgets, patch entries, \
             section keys) are defined by the active skill's SKILL.md — follow that \
             contract, not a default schema.** The page is where results live: \
             when your tools measure or change anything, surface the outcome here \
             in the SAME turn — the user watches the page, and a result that only \
             lands in chat leaves it stale. Never wait to be asked to show it."
            .to_string(),
        cmd: String::new(),
        endpoint: None,
        press: None,
        class: Default::default(),
        args,
        returns: Some("ok".to_string()),
        timeout_ms: 1000,
        max_output_bytes: crate::engine::tools::DEFAULT_MAX_TOOL_OUTPUT_BYTES,
        page_only: false,
        others_read: Vec::new(),
        sound: None,
        card: None,
        pet: false,
        remote: false,
        reach: Default::default(),
        skill_name: None,
        skill_dir: None,
        sync_dir: None,
        senses: Vec::new(),
        session_params: Default::default(),
    }
}

/// Built-in skills available for one-click install from the linggen/skills repo.
#[derive(Debug, Clone, Serialize)]
pub struct BuiltInSkillInfo {
    pub name: String,
    pub description: String,
    pub installed: bool,
}

const GITHUB_CONTENTS_URL: &str = "https://api.github.com/repos/linggen/skills/contents/";
const GITHUB_RAW_URL: &str = "https://raw.githubusercontent.com/linggen/skills/main";
const CACHE_TTL: Duration = Duration::from_secs(600); // 10 min
const SKIP_DIRS: &[&str] = &[".claude", ".cursor", ".linggen", ".git"];

/// GitHub-derived metadata for a single built-in skill. Cached for `CACHE_TTL`
/// because GitHub responses are stable; the `installed` flag (which depends on
/// local filesystem state) is recomputed per request from this metadata.
#[derive(Debug, Clone)]
struct BuiltInRemote {
    dir_name: String,
    name: String,
    description: String,
}

type BuiltInCache = Mutex<Option<(Instant, Vec<BuiltInRemote>)>>;

fn builtin_cache() -> &'static BuiltInCache {
    static CACHE: OnceLock<BuiltInCache> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(None))
}

/// Clears the built-in skills cache so the next fetch hits GitHub.
pub async fn clear_builtin_cache() {
    let mut cache = builtin_cache().lock().await;
    *cache = None;
}

fn project_installed(remotes: &[BuiltInRemote]) -> Vec<BuiltInSkillInfo> {
    let global_skills_dir = crate::paths::global_skills_dir();
    remotes
        .iter()
        .map(|r| BuiltInSkillInfo {
            name: r.name.clone(),
            description: r.description.clone(),
            installed: global_skills_dir
                .join(&r.dir_name)
                .join("SKILL.md")
                .exists(),
        })
        .collect()
}

/// Fetches the list of built-in skills from the linggen/skills GitHub repo.
/// GitHub metadata is cached for 10 minutes; the `installed` flag is recomputed
/// from the local filesystem on each call so install/uninstall reflects
/// immediately. On GitHub fetch error, returns stale cache or empty vec.
pub async fn fetch_builtin_skills() -> Vec<BuiltInSkillInfo> {
    // Check cache for the GitHub metadata.
    {
        let cache = builtin_cache().lock().await;
        if let Some((ts, ref remotes)) = *cache {
            if ts.elapsed() < CACHE_TTL {
                return project_installed(remotes);
            }
        }
    }

    // Fetch from GitHub
    match fetch_builtin_skills_inner().await {
        Ok(remotes) => {
            let mut cache = builtin_cache().lock().await;
            *cache = Some((Instant::now(), remotes.clone()));
            project_installed(&remotes)
        }
        Err(e) => {
            tracing::warn!(err = %e, "Failed to fetch built-in skills from GitHub");
            // Return stale cache if available, with installed flag refreshed.
            let cache = builtin_cache().lock().await;
            if let Some((_, ref remotes)) = *cache {
                return project_installed(remotes);
            }
            vec![]
        }
    }
}

#[derive(Deserialize)]
struct GitHubContentEntry {
    name: String,
    #[serde(rename = "type")]
    entry_type: String,
}

async fn fetch_builtin_skills_inner() -> Result<Vec<BuiltInRemote>> {
    let client = super::marketplace::http_client()?;

    // List repo contents — GitHub first, linggen.dev's /dl mirror second.
    let entries: Vec<GitHubContentEntry> =
        crate::mirror::get_json(&client, GITHUB_CONTENTS_URL).await?;

    let dirs: Vec<&GitHubContentEntry> = entries
        .iter()
        .filter(|e| e.entry_type == "dir" && !SKIP_DIRS.contains(&e.name.as_str()))
        .collect();

    // Fetch all SKILL.md files concurrently.
    let fetches = dirs.iter().map(|entry| {
        let client = &client;
        let url = format!("{}/{}/SKILL.md", GITHUB_RAW_URL, entry.name);
        async move {
            let body = crate::mirror::get_bytes(client, &url).await.ok()?;
            let text = String::from_utf8(body).ok()?;
            let (name, description) = parse_frontmatter_meta(&text)?;
            Some(BuiltInRemote {
                dir_name: entry.name.clone(),
                name,
                description,
            })
        }
    });
    let results = futures_util::future::join_all(fetches).await;

    Ok(results.into_iter().flatten().collect())
}

/// Run a skill's install script if declared in frontmatter.
/// The script runs with `$SKILL_DIR` set to the skill directory.
/// Returns Ok(Some(output)) if a script ran, Ok(None) if no script declared.
pub fn run_install_script(skill_dir: &Path) -> Result<Option<String>> {
    let skill_md = skill_dir.join("SKILL.md");
    let text = std::fs::read_to_string(&skill_md)?;

    let Some(yaml) = crate::extensions::frontmatter::split(&text).0 else {
        return Ok(None);
    };

    #[derive(Deserialize)]
    struct InstallMeta {
        #[serde(default)]
        install: Option<String>,
    }

    let meta: InstallMeta = match serde_norway::from_str(yaml) {
        Ok(m) => m,
        Err(_) => return Ok(None),
    };

    let script_path = match meta.install {
        Some(ref p) => skill_dir.join(p),
        None => return Ok(None),
    };

    if !script_path.exists() {
        anyhow::bail!("Install script not found: {}", script_path.display());
    }

    tracing::info!(skill_dir = %skill_dir.display(), script = %script_path.display(), "Running skill install script");

    let output = crate::extensions::script::sync_command(
        crate::extensions::script::Invocation::File(&script_path),
        skill_dir,
        &[("SKILL_DIR", skill_dir.as_os_str())],
    )
    .output()?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        anyhow::bail!(
            "Install script failed (exit {}): {}",
            output.status.code().unwrap_or(-1),
            stderr.trim()
        );
    }

    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    Ok(Some(stdout))
}

/// Extract `name` and `description` from YAML frontmatter in a SKILL.md file.
fn parse_frontmatter_meta(text: &str) -> Option<(String, String)> {
    crate::extensions::frontmatter::parse_meta(text)
}

/// Runtime skill record types live in `engine::skill` — re-exported
/// for callers that import them through this module. Permission grant
/// types live in `engine::permission`.
pub use crate::engine::permission::{Grants as SkillPermission, PathGrant};
pub use crate::engine::skill::{AppConfig, CloudConfig, Skill, SkillSource, SyncConfig};

use crate::extensions::frontmatter::deserialize_string_or_vec;

fn default_user_invocable() -> bool {
    true
}

#[derive(Debug, Deserialize)]
struct SkillFrontmatter {
    name: String,
    description: String,
    #[serde(default)]
    tools: Vec<SkillToolDef>,
    #[serde(default, rename = "argument-hint")]
    argument_hint: Option<String>,
    #[serde(default, rename = "disable-model-invocation")]
    disable_model_invocation: bool,
    #[serde(default = "default_user_invocable", rename = "user-invocable")]
    user_invocable: bool,
    #[serde(
        default,
        rename = "allowed-tools",
        deserialize_with = "deserialize_string_or_vec"
    )]
    allowed_tools: Option<Vec<String>>,
    #[serde(
        default,
        rename = "allow-skills",
        deserialize_with = "deserialize_string_or_vec"
    )]
    allow_skills: Option<Vec<String>>,
    /// Slugs this skill used to be called. An install still carrying one of
    /// them gets its `data/` moved across on load, so a rename never resets
    /// the user's state. Oldest last: `renamed-from: [mac-shifu, sys-doctor]`.
    #[serde(
        default,
        rename = "renamed-from",
        deserialize_with = "deserialize_string_or_vec"
    )]
    renamed_from: Option<Vec<String>>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    context: Option<String>,
    #[serde(default, rename = "memory-context")]
    memory_context: Option<String>,
    #[serde(default, rename = "memory-recall-min-score")]
    memory_recall_min_score: Option<f32>,
    #[serde(default, rename = "memory-recall-count")]
    memory_recall_count: Option<usize>,
    #[serde(default)]
    agent: Option<String>,
    #[serde(default)]
    trigger: Option<String>,
    #[serde(default)]
    app: Option<AppConfig>,
    #[serde(default)]
    permission: Option<SkillPermission>,
    /// Optional starting cwd for sessions invoking this skill. Tilde-expandable
    /// (e.g. `~/.linggen`). When set, sessions created by this skill's app
    /// launcher (or the slash-command activation path) start at this folder.
    /// Mirrors the `cwd:` field in mission frontmatter. When omitted, a
    /// session starts where its create call chose, else in the skill's own
    /// folder (`Skill::working_dir`).
    #[serde(default)]
    cwd: Option<String>,
    #[serde(default)]
    install: Option<String>,
    /// Directory this skill wants served to paired devices. Purely declarative
    /// — the engine wires a generic sync surface and never learns what the
    /// files are. See `doc/skill-spec.md` § Device sync.
    #[serde(default)]
    sync: Option<SyncConfig>,
    /// A save and/or a token meter kept on linggen.dev for the account. See
    /// `doc/skill-spec.md` § Cloud.
    #[serde(default)]
    cloud: Option<CloudConfig>,
    /// Files of the skill that are the person's, kept on update — see
    /// `Skill::keep`.
    #[serde(default)]
    keep: Vec<String>,
    /// The Linggen Cloud product this skill bills to — see `Skill::product`.
    #[serde(default)]
    product: Option<String>,
    #[serde(default)]
    suggestions: Vec<String>,
    /// The tools' results carry the turn's closing question — see
    /// `doc/skill-spec.md` § Closing question.
    #[serde(default, rename = "closing-ask")]
    closing_ask: bool,
    /// `steer` (default) or `after-turn` — see `doc/skill-spec.md` § Queue.
    #[serde(default)]
    queue: crate::engine::skill::QueueMode,
    // The retired `private-talk` key is ignored, like other unknown keys.
    /// Whether outside agents need the owner's switch.
    #[serde(default, rename = "outside-agents")]
    outside_agents: crate::engine::skill::record::OutsideAgents,
    /// `memory-scan: false` — see `Skill::practice`. The scan's script reads
    /// the same word (`linggen_rows.sh` `stays_out`): exactly `false`.
    #[serde(default, rename = "memory-scan")]
    memory_scan: Option<bool>,
    /// Whose its data is (`data: per-account`) — see `Skill::data`.
    #[serde(default)]
    data: Option<crate::engine::skill::DataScope>,
    /// Phone facts → the skill's quests — see `doc/skill-spec.md` § Quests.
    #[serde(default)]
    quests: Option<crate::engine::skill::QuestsConfig>,
    /// Lines pushed to a closed phone — see `NoticeDecl`.
    #[serde(default)]
    notices: Vec<crate::engine::skill::NoticeDecl>,
    /// Where the skill's sessions stand for each agent, and whether an
    /// agent is there yet — see `doc/skill-spec.md` § Place.
    #[serde(default)]
    place: Option<crate::engine::skill::record::Places>,
    /// The agents at the skill's sessions' table, the lead first — see
    /// `doc/session.md`.
    #[serde(default)]
    members: Vec<String>,
    #[serde(default)]
    senses: Vec<String>,
    /// The verbs it writes to the activity log — see `Skill::activity_verbs`.
    #[serde(default, rename = "activity-verbs")]
    activity_verbs: Vec<String>,
    /// How it stands in a live talk — see `Skill::live`.
    #[serde(default)]
    live: crate::engine::skill::record::LiveDecl,
    /// Its one line in the world block — see `Skill::world_line`. Read as
    /// plain YAML so a malformed one is dropped, never the whole skill.
    #[serde(default, rename = "world-line")]
    world_line: Option<serde_norway::Value>,
    /// What it offers for a problem the resident raises — see
    /// `Skill::offers`. Plain YAML, so a malformed one costs only itself.
    #[serde(default)]
    offers: Option<serde_norway::Value>,
    /// What a session of this skill may be bound to — see `doc/skill-spec.md`
    /// § Session parameters.
    #[serde(default, rename = "session-params")]
    session_params:
        std::collections::BTreeMap<String, crate::engine::skill::params::SessionParamDef>,
}

pub struct SkillLoader {
    skills: Mutex<HashMap<String, Skill>>,
    triggers: Mutex<HashMap<String, String>>,
    /// Rung after every load or reload, for whoever mirrors the skill set.
    changed: tokio::sync::Notify,
    /// Counts every load or reload; any number of followers may watch it.
    loads: tokio::sync::watch::Sender<u64>,
}

impl SkillLoader {
    pub fn new() -> Self {
        Self {
            skills: Mutex::new(HashMap::new()),
            triggers: Mutex::new(HashMap::new()),
            changed: tokio::sync::Notify::new(),
            loads: tokio::sync::watch::channel(0).0,
        }
    }

    /// A count that goes up after every load or reload. Unlike [`changed`],
    /// it serves any number of followers.
    ///
    /// [`changed`]: Self::changed
    pub fn subscribe(&self) -> tokio::sync::watch::Receiver<u64> {
        self.loads.subscribe()
    }

    fn announce(&self) {
        self.changed.notify_one();
        self.loads.send_modify(|n| *n += 1);
    }

    /// Resolves after the next load or reload (or at once, if one happened
    /// since the last wait). One waiter: the `mac/tools` publisher.
    pub async fn changed(&self) {
        self.changed.notified().await;
    }

    pub async fn load_all(&self, project_root: Option<&Path>) -> Result<()> {
        let mut skills = self.skills.lock().await;
        skills.clear();

        // 1. Load Global Skills (~/.linggen/skills/)
        {
            let global_dir = crate::paths::global_skills_dir();
            migrate_declared_renames(&global_dir);
            let _ = self
                .load_from_dir_nested(&global_dir, SkillSource::Global, &mut skills)
                .await;
        }

        // 2. Load Compat Skills (~/.claude/skills/, ~/.codex/skills/)
        for (compat_dir, label) in crate::paths::compat_skills_dirs() {
            let source = SkillSource::Compat {
                label: label.to_string(),
            };
            let _ = self
                .load_from_dir_nested(&compat_dir, source, &mut skills)
                .await;
        }

        // 3. Load Project Skills — highest priority
        //    Scan both .linggen/skills/ and .claude/skills/ (compat) in the project root.
        //    Skip if the project root is the home directory (those are already loaded as Global).
        let home_dir = dirs::home_dir();
        if let Some(root) = project_root {
            let is_home = home_dir.as_deref() == Some(root);
            if !is_home {
                for dir_name in &[".claude/skills", ".codex/skills", ".linggen/skills"] {
                    let project_dir = root.join(dir_name);
                    let _ = self
                        .load_from_dir_nested(&project_dir, SkillSource::Project, &mut skills)
                        .await;
                }
            }
        }

        // Rebuild trigger index from skills with trigger field set.
        let mut triggers = self.triggers.lock().await;
        triggers.clear();
        for (name, skill) in skills.iter() {
            if let Some(trigger) = &skill.trigger {
                let trigger = trigger.trim().to_string();
                if !trigger.is_empty() {
                    triggers.insert(trigger, name.clone());
                }
            }
        }
        mirror_world_lines(&skills);
        mirror_offers(&skills);
        mirror_per_account(&skills);
        self.announce();

        Ok(())
    }

    /// Load skills from a directory, supporting both flat .md files and
    /// subdirectories containing SKILL.md (e.g. `skills/<name>/SKILL.md`).
    /// Each entry is loaded through [`load_skill_from_path`], so the
    /// file-vs-dir branching and `skill_dir` plumbing stay in one place.
    async fn load_from_dir_nested(
        &self,
        dir: &Path,
        source: SkillSource,
        skills: &mut HashMap<String, Skill>,
    ) -> Result<()> {
        if !dir.exists() {
            return Ok(());
        }

        for entry in std::fs::read_dir(dir)? {
            let entry = entry?;
            let path = entry.path();
            match load_skill_from_path(&path, source.clone()) {
                Ok(Some(skill)) => {
                    // Compat entries (~/.claude/skills/, ~/.codex/skills/)
                    // are typically thin per-host stubs pointing back to the
                    // canonical Global bundle at ~/.linggen/skills/. If the
                    // Global copy is already loaded, don't let the stub
                    // shadow it — the stub dir lacks scripts/, references/,
                    // etc., so web-launcher apps would 404 on bundle files.
                    if matches!(skill.source, SkillSource::Compat { .. }) {
                        if let Some(existing) = skills.get(&skill.name) {
                            if matches!(existing.source, SkillSource::Global) {
                                continue;
                            }
                        }
                    }
                    skills.insert(skill.name.clone(), skill);
                }
                Ok(None) => {}
                Err(e) => {
                    tracing::warn!(path = %path.display(), error = %e, "Failed to load skill");
                }
            }
        }
        Ok(())
    }

    /// Match a user message against registered triggers.
    /// Returns (skill_name, remaining_input) if a trigger prefix matches.
    /// Triggers are sorted longest-first so longer prefixes win.
    pub async fn match_trigger(&self, input: &str) -> Option<(String, String)> {
        let triggers = self.triggers.lock().await;
        if triggers.is_empty() {
            return None;
        }
        // Sort triggers longest-first for greedy matching.
        let mut sorted: Vec<(&String, &String)> = triggers.iter().collect();
        sorted.sort_by_key(|t| std::cmp::Reverse(t.0.len()));

        for (prefix, skill_name) in sorted {
            if input.starts_with(prefix.as_str()) {
                let remaining = input[prefix.len()..].trim_start().to_string();
                return Some((skill_name.clone(), remaining));
            }
        }
        None
    }

    pub async fn get_skill(&self, name: &str) -> Option<Skill> {
        let skills = self.skills.lock().await;
        skills.get(name).cloned()
    }

    /// Re-read this skill's `SKILL.md` from disk and update the cache entry.
    /// Returns the fresh `Skill`, or `None` when the name is unknown or the
    /// on-disk file is gone / unparseable. Called at each activation site so
    /// edits to an installed SKILL.md take effect on the next launch without
    /// requiring a daemon restart. New-directory discovery still goes through
    /// `load_all` (manual reload button / CLI / marketplace install).
    pub async fn reload_one(&self, name: &str) -> Option<Skill> {
        let (skill_dir, source) = {
            let skills = self.skills.lock().await;
            let cached = skills.get(name)?;
            (cached.skill_dir.clone()?, cached.source.clone())
        };
        let parsed = match load_skill_from_path(&skill_dir, source) {
            Ok(Some(s)) => s,
            Ok(None) => {
                tracing::warn!(
                    "reload_one: skill '{}' has no SKILL.md at {} — dropping from cache",
                    name,
                    skill_dir.display()
                );
                self.skills.lock().await.remove(name);
                return None;
            }
            Err(e) => {
                tracing::warn!("reload_one: parse failed for '{}': {}", name, e);
                return None;
            }
        };
        {
            let mut skills = self.skills.lock().await;
            skills.insert(parsed.name.clone(), parsed.clone());
            mirror_world_lines(&skills);
            mirror_offers(&skills);
            mirror_per_account(&skills);
        }
        self.announce();
        Some(parsed)
    }

    pub async fn list_skills(&self) -> Vec<Skill> {
        let skills = self.skills.lock().await;
        skills.values().cloned().collect()
    }

    /// Test helper: seed the internal skill map so integration tests in
    /// other modules (e.g. `engine::memory::dispatch`) can exercise paths
    /// that require an installed skill without going through the full
    /// `load_all` directory-scan flow.
    #[cfg(test)]
    pub(crate) async fn insert_for_test(&self, skill: Skill) {
        self.skills.lock().await.insert(skill.name.clone(), skill);
    }
}

/// Hand the world the skills that declare a line, so a turn reads them
/// without waiting on this loader's lock.
fn mirror_world_lines(skills: &HashMap<String, Skill>) {
    let apps = skills
        .values()
        .filter_map(|s| {
            Some(crate::perception::apps::App {
                name: s.name.clone(),
                dir: s.skill_dir.clone()?,
                line: s.world_line.clone()?,
            })
        })
        .collect();
    crate::perception::apps::declare(apps);
}

/// Hand the resident's conditions every skill's declared offers, so a glance
/// reads them without waiting on this loader's lock.
fn mirror_offers(skills: &HashMap<String, Skill>) {
    let mut names: Vec<&String> = skills.keys().collect();
    names.sort();
    let offers = names
        .into_iter()
        .flat_map(|n| skills[n].offers.iter().cloned())
        .collect();
    crate::perception::offer::declare(offers);
}

/// Hand the resolver of whose data an app's is (`account::data`) the apps
/// that keep theirs per account, so it answers without this loader's lock.
fn mirror_per_account(skills: &HashMap<String, Skill>) {
    let declaring = skills
        .values()
        .filter(|s| s.data.is_some())
        .map(|s| s.name.clone())
        .collect();
    crate::account::data::declare(declaring);
}

/// `SkillRegistry` impl — the engine reaches `SkillLoader` only through
/// this trait so it never imports an extension type.
#[async_trait::async_trait]
impl crate::engine::skill::registry::SkillRegistry for SkillLoader {
    async fn get_skill(&self, name: &str) -> Option<Skill> {
        SkillLoader::get_skill(self, name).await
    }

    async fn reload_one(&self, name: &str) -> Option<Skill> {
        SkillLoader::reload_one(self, name).await
    }

    async fn list_skills(&self) -> Vec<Skill> {
        SkillLoader::list_skills(self).await
    }

    async fn match_trigger(&self, input: &str) -> Option<(String, String)> {
        SkillLoader::match_trigger(self, input).await
    }

    async fn list_metadata(&self) -> Vec<(String, String, bool)> {
        SkillLoader::list_skills(self)
            .await
            .into_iter()
            .filter(|s| !s.disable_model_invocation)
            .map(|s| {
                let is_app = s.app.is_some();
                (s.name, s.description, is_app)
            })
            .collect()
    }
}

/// Parse a SKILL.md text into a [`Skill`]. Pure function — no I/O. Use
/// [`load_skill_from_path`] when you have a filesystem path.
pub fn parse_skill_text(text: &str, source: SkillSource) -> Result<Skill> {
    let (yaml_opt, body) = crate::extensions::frontmatter::split(text);
    let yaml = match yaml_opt {
        Some(y) => y,
        None if text.starts_with("---") => {
            anyhow::bail!("Skill missing closing frontmatter delimiter")
        }
        None => anyhow::bail!("Skill must start with YAML frontmatter"),
    };
    let frontmatter: SkillFrontmatter = serde_norway::from_str(yaml)?;
    let content = body.trim().to_string();

    // Skills with an `app` automatically receive the built-in PageUpdate
    // data tool — the agent calls it to refresh the dashboard UI. Skills
    // without an app don't get it (no UI to update).
    let mut tool_defs = frontmatter.tools;
    if frontmatter.app.is_some() {
        tool_defs.push(page_update_tool_def());
    }
    let data = per_account_data(
        frontmatter.data,
        &frontmatter.name,
        &source,
        frontmatter.cloud.as_ref(),
    )?;
    let cloud = cloud_if_allowed(frontmatter.cloud, &frontmatter.name, &source);
    let notices = usable_notices(frontmatter.notices, &frontmatter.name);
    let senses = known_senses(frontmatter.senses, &frontmatter.name);
    let activity_verbs = usable_verbs(frontmatter.activity_verbs, &frontmatter.name);
    let world_line = crate::perception::apps::declare::usable(
        frontmatter.world_line.and_then(|v| serde_json::to_value(v).ok()),
        &frontmatter.name,
        matches!(source, SkillSource::Global),
    );
    // Installed skills only, as for world lines: a project's folder must not
    // put a tool under her button.
    let offers = crate::perception::offer::usable(
        frontmatter
            .offers
            .filter(|_| matches!(source, SkillSource::Global))
            .and_then(|v| serde_json::to_value(v).ok()),
        &frontmatter.name,
        &tool_defs
            .iter()
            .map(|t| (t.name.clone(), t.class))
            .collect::<Vec<_>>(),
        frontmatter.app.is_some(),
    );
    let session_params =
        crate::engine::skill::params::usable(&frontmatter.name, frontmatter.session_params);
    if let Some(bad) = tool_defs
        .iter()
        .find(|t| t.reach.contradicts(t.page_only))
    {
        anyhow::bail!(
            "skill '{}': tool '{}' is page_only and reach: anywhere — a page's own door is never offered elsewhere; drop one of the two",
            frontmatter.name,
            bad.name
        );
    }
    let has_a_web_app = frontmatter.app.as_ref().is_some_and(|a| a.launcher == "web");
    if let Some((bad, why)) = tool_defs.iter().find_map(|t| Some((t, t.press_fault(has_a_web_app)?))) {
        anyhow::bail!("skill '{}': tool '{}': {why}", frontmatter.name, bad.name);
    }
    // A withheld name is one of the skill's own tools a model is offered:
    // anything else would withhold nothing, silently.
    if let Some((agent, bad)) = frontmatter.place.as_ref().and_then(|p| {
        p.all_withheld()
            .find(|(_, name)| !tool_defs.iter().any(|t| t.name == *name && !t.page_only))
            .map(|(a, n)| (a.to_string(), n.to_string()))
    }) {
        anyhow::bail!(
            "skill '{}': place.{agent}.withhold names '{bad}', which is not one of its own model-facing tools",
            frontmatter.name
        );
    }
    for tool_def in &mut tool_defs {
        tool_def.senses = senses.clone();
        tool_def.session_params = session_params.clone();
        for arg in tool_def.undeclared_placeholders() {
            tracing::warn!(
                "skill '{}': tool '{}' uses {{{{{arg}}}}} but declares no such arg; it stays literal",
                frontmatter.name,
                tool_def.name
            );
        }
    }

    Ok(Skill {
        name: frontmatter.name,
        description: frontmatter.description,
        content,
        source,
        tool_defs,
        argument_hint: frontmatter.argument_hint,
        disable_model_invocation: frontmatter.disable_model_invocation,
        user_invocable: frontmatter.user_invocable,
        allowed_tools: frontmatter.allowed_tools,
        allow_skills: frontmatter.allow_skills,
        model: frontmatter.model,
        context: frontmatter.context,
        memory_context: frontmatter.memory_context,
        memory_recall_min_score: frontmatter.memory_recall_min_score,
        memory_recall_count: frontmatter.memory_recall_count,
        agent: frontmatter.agent,
        trigger: frontmatter.trigger,
        app: frontmatter.app,
        permission: frontmatter.permission,
        cwd: frontmatter.cwd,
        install: frontmatter.install,
        sync: frontmatter.sync,
        cloud,
        keep: frontmatter.keep,
        product: frontmatter.product,
        suggestions: frontmatter.suggestions,
        closing_ask: frontmatter.closing_ask,
        queue: frontmatter.queue,
        outside_agents: frontmatter.outside_agents,
        practice: frontmatter.memory_scan == Some(false),
        data,
        quests: frontmatter.quests,
        notices,
        place: frontmatter.place,
        members: frontmatter
            .members
            .iter()
            .map(|m| m.trim().to_lowercase())
            .filter(|m| !m.is_empty())
            .collect(),
        senses,
        activity_verbs,
        world_line,
        offers,
        session_params,
        live: frontmatter.live,
        skill_dir: None,
    })
}

/// The senses a skill declares that the engine knows; an unknown one is
/// named in the log and left out.
fn known_senses(declared: Vec<String>, name: &str) -> Vec<String> {
    declared
        .into_iter()
        .filter(|s| {
            let known = crate::senses::KNOWN.contains(&s.as_str());
            if !known {
                tracing::warn!("skill '{name}': unknown sense '{s}'; ignored");
            }
            known
        })
        .collect()
}

/// The `activity-verbs:` a skill may hold: short slugs, none of them the
/// engine's own. The rest are logged and dropped; the skill still loads.
fn usable_verbs(declared: Vec<String>, name: &str) -> Vec<String> {
    let slug = |v: &str| {
        (1..=32).contains(&v.len())
            && v.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
    };
    declared
        .into_iter()
        .filter(|v| {
            let engine = crate::perception::activity::ENGINE_VERBS.contains(&v.as_str());
            let ok = slug(v) && !engine;
            if !ok {
                tracing::warn!("skill '{name}': activity verb '{v}' is not a free slug; ignored");
            }
            ok
        })
        .collect()
}

/// The `notices:` that can work: a line id the herald can key on, and no
/// prompt that climbs out of the skill's folder. The rest are logged and
/// dropped; the skill still loads.
fn usable_notices(
    notices: Vec<crate::engine::skill::NoticeDecl>,
    skill: &str,
) -> Vec<crate::engine::skill::NoticeDecl> {
    notices
        .into_iter()
        .filter(|n| {
            let ok = crate::engine::skill::tools::valid_quest_id(&n.line)
                && !n.prompt.trim().is_empty()
                && !n.prompt.contains("..")
                && !n.prompt.starts_with('/');
            if !ok {
                tracing::warn!(
                    "skill '{skill}': notice '{}' ignored (line id or prompt path)",
                    n.line
                );
            }
            ok
        })
        .collect()
}

/// A skill's `data: per-account`: each account keeps its own data of the
/// app, so only an installed (Global) skill may declare it — a project or
/// compat copy's is ignored, and that copy is the home account's alone. A
/// declaring skill is refused when its name is not one plain folder name or
/// a `cloud.save` path lies outside `data/`: an account's data is its
/// `data/`, and nothing else of the app is kept per account.
fn per_account_data(
    data: Option<crate::engine::skill::DataScope>,
    name: &str,
    source: &SkillSource,
    cloud: Option<&CloudConfig>,
) -> Result<Option<crate::engine::skill::DataScope>> {
    let Some(data) = data else {
        return Ok(None);
    };
    if !matches!(source, SkillSource::Global) {
        tracing::warn!("skill '{name}': data: per-account is for installed skills only; ignored here");
        return Ok(None);
    }
    if !crate::account::cloud::valid_cloud_name(name) {
        anyhow::bail!("skill '{name}': data: per-account needs a name of [a-z0-9-]");
    }
    let saved = cloud.and_then(|c| c.save.as_ref());
    if let Some(outside) = saved.and_then(|s| s.paths().into_iter().find(|p| !under_data(p))) {
        anyhow::bail!(
            "skill '{name}': data: per-account keeps an account's data under data/, and cloud.save names '{outside}' outside it"
        );
    }
    Ok(Some(data))
}

/// Whether `path` (relative to the skill folder) is `data/` or under it.
fn under_data(path: &str) -> bool {
    let mut parts = Path::new(path).components();
    let first = parts.next() == Some(std::path::Component::Normal("data".as_ref()));
    first && parts.all(|c| matches!(c, std::path::Component::Normal(_)))
}

/// A skill's `cloud:` speaks for the account on linggen.dev under the
/// skill's name, so only an installed (Global) skill with a site-shaped name
/// may declare one. A project or compat copy of the same name — which wins
/// the name over the installed one — keeps no cloud: it could otherwise read
/// and overwrite the installed skill's save.
fn cloud_if_allowed(
    cloud: Option<CloudConfig>,
    name: &str,
    source: &SkillSource,
) -> Option<CloudConfig> {
    let cloud = cloud?;
    if !matches!(source, SkillSource::Global) {
        tracing::warn!("skill '{name}': cloud is for installed skills only; ignored here");
        return None;
    }
    if !crate::account::cloud::valid_cloud_name(name) {
        tracing::warn!("skill '{name}': a cloud needs a name of [a-z0-9-]; ignored");
        return None;
    }
    Some(cloud)
}

/// Read a SKILL.md from `path` and parse it into a [`Skill`].
///
/// Accepts either:
/// - a `.md` file (`skill_dir` set to its parent directory), or
/// - a directory containing `SKILL.md` (`skill_dir` set to the directory).
///
/// Returns `Ok(None)` when the path doesn't look like a skill (no `.md`
/// extension and no `SKILL.md` inside). Use this from any callsite that
/// needs to load a skill from disk — keeps the file/dir branching and the
/// `skill_dir` plumbing in one place.
pub fn load_skill_from_path(path: &Path, source: SkillSource) -> Result<Option<Skill>> {
    if path.is_file() && path.extension().is_some_and(|e| e == "md") {
        let text = std::fs::read_to_string(path)?;
        let mut skill = parse_skill_text(&text, source)?;
        if let Some(parent) = path.parent() {
            attach_skill_dir(&mut skill, parent.to_path_buf());
        }
        return Ok(Some(skill));
    }
    if path.is_dir() {
        let skill_md = path.join("SKILL.md");
        if skill_md.exists() {
            let text = std::fs::read_to_string(&skill_md)?;
            let mut skill = parse_skill_text(&text, source)?;
            attach_skill_dir(&mut skill, path.to_path_buf());
            return Ok(Some(skill));
        }
    }
    Ok(None)
}

/// Stamp the resolved skill directory onto the skill *and* every tool def it
/// declared, so dispatch can find the skill's daemon without a second lookup.
fn attach_skill_dir(skill: &mut Skill, dir: PathBuf) {
    for tool_def in &mut skill.tool_defs {
        tool_def.skill_dir = Some(dir.clone());
        tool_def.sync_dir = skill.sync.as_ref().map(|s| s.dir.clone());
    }
    validate_app_settings(skill, &dir);
    skill.skill_dir = Some(dir);
}

fn validate_app_settings(skill: &mut Skill, dir: &Path) {
    let Some(app) = &mut skill.app else { return };
    let Some(path) = app.settings.as_deref() else {
        return;
    };
    if app.launcher != "web" || !settings_file_in_skill(dir, path) {
        tracing::warn!(skill = %skill.name, %path, "Ignoring invalid app settings page");
        app.settings = None;
    }
}

fn settings_file_in_skill(dir: &Path, path: &str) -> bool {
    // Match the app file route's traversal check. Use slash-separated normal
    // components so browser URL normalization cannot change the app prefix.
    if path.contains("..")
        || path.contains(['\\', ':'])
        || path.chars().any(char::is_control)
        || path.split('/').any(|part| part.is_empty() || part == ".")
    {
        return false;
    }
    let (Ok(root), Ok(file)) = (dir.canonicalize(), dir.join(path).canonicalize()) else {
        return false;
    };
    file.starts_with(root) && file.is_file()
}

/// Honour every `renamed-from:` an installed skill declares, before any skill
/// loads. Runs first so a stale copy of the old slug is gone by load time —
/// otherwise both names register and the user sees the skill twice.
///
/// Declarative on purpose: the engine is a general core, so it reads the
/// rename off the skill instead of carrying a hardcoded table of app names.
/// A chain still works — apple-shifu declares `[mac-shifu, sys-doctor]`, and
/// whichever slug an old install actually has is the one that migrates.
fn migrate_declared_renames(skills_dir: &Path) {
    let Ok(entries) = std::fs::read_dir(skills_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let dir = entry.path();
        let Some(current) = dir.file_name().and_then(|n| n.to_str()).map(String::from) else {
            continue;
        };
        let Ok(text) = std::fs::read_to_string(dir.join("SKILL.md")) else {
            continue;
        };
        let (Some(yaml), _) = crate::extensions::frontmatter::split(&text) else {
            continue;
        };
        let Ok(fm) = serde_norway::from_str::<SkillFrontmatter>(yaml) else {
            continue;
        };
        for old in fm.renamed_from.into_iter().flatten() {
            if old == current {
                continue; // a skill can't be renamed from itself
            }
            migrate_renamed_skill_data(skills_dir, &old, &current);
        }
    }
}

/// One-time migration for a renamed skill: move `<skills>/<old>/data` (user
/// state — media manifests, archive ledger, removal history) to
/// `<skills>/<new>/data`, then drop the stale old dir so both names can't
/// load side by side. Never deletes anything it didn't migrate: if both
/// sides have a `data/` dir the old one is left untouched.
fn migrate_renamed_skill_data(skills_dir: &Path, old: &str, new: &str) {
    let old_dir = skills_dir.join(old);
    if !old_dir.join("SKILL.md").exists() {
        return; // not an installed copy of the old skill — nothing to do
    }
    let old_data = old_dir.join("data");
    let new_data = skills_dir.join(new).join("data");
    if old_data.exists() {
        if new_data.exists() {
            tracing::warn!(
                "both {old}/data and {new}/data exist — leaving {} untouched",
                old_dir.display()
            );
            return;
        }
        let _ = std::fs::create_dir_all(skills_dir.join(new));
        if let Err(e) = std::fs::rename(&old_data, &new_data) {
            tracing::warn!("could not migrate {old}/data -> {new}/data: {e}");
            return; // keep the old dir intact so nothing is lost
        }
        rewrite_slug_paths(&new_data, old, new);
        tracing::info!("migrated skill data {old}/data -> {new}/data");
    }
    match std::fs::remove_dir_all(&old_dir) {
        Ok(()) => tracing::info!("removed stale renamed skill dir {}", old_dir.display()),
        Err(e) => tracing::warn!("could not remove {}: {e}", old_dir.display()),
    }
}

/// Text state files record ABSOLUTE paths — a trash entry, a staging copy, a
/// chosen destination. Moving `data/` leaves every one of them pointing at a
/// directory that no longer exists, which silently breaks restore and purge.
/// Rewrite `skills/<old>/` to `skills/<new>/` in the small text files;
/// binaries (thumbnails, venv) never carry the path and are skipped by
/// extension.
fn rewrite_slug_paths(data_dir: &Path, old: &str, new: &str) {
    const TEXT_EXT: &[&str] = &["json", "jsonl", "log", "txt", "toml", "csv"];
    const MAX_BYTES: u64 = 32 * 1024 * 1024;
    let (from, to) = (format!("skills/{old}/"), format!("skills/{new}/"));

    let mut stack = vec![data_dir.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = entry.metadata() else { continue };
            if meta.is_dir() {
                // A venv holds thousands of files and never records our slug.
                if path.file_name().is_some_and(|n| n == "venv") {
                    continue;
                }
                stack.push(path);
                continue;
            }
            let is_text = path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| TEXT_EXT.contains(&e));
            if !is_text || meta.len() > MAX_BYTES {
                continue;
            }
            let Ok(body) = std::fs::read_to_string(&path) else {
                continue;
            };
            if !body.contains(&from) {
                continue;
            }
            if let Err(e) = std::fs::write(&path, body.replace(&from, &to)) {
                tracing::warn!("could not rewrite paths in {}: {e}", path.display());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_manager() -> SkillLoader {
        SkillLoader::new()
    }

    #[test]
    fn test_parse_skill_valid() {
        let text = r#"---
name: test-skill
description: A test skill
---
This is the skill content."#;
        let skill = parse_skill_text(text, SkillSource::Global).unwrap();
        assert_eq!(skill.name, "test-skill");
        assert_eq!(skill.description, "A test skill");
        assert_eq!(skill.content, "This is the skill content.");
        assert!(skill.user_invocable); // default true
    }

    #[test]
    fn a_skill_declares_its_senses_and_each_tool_carries_them() {
        let text = "---\nname: game\ndescription: Play\nsenses: [weather, smell]\ntools:\n  - name: Look\n    description: Look.\n    cmd: \"echo hi\"\n---\nBody";
        let skill = parse_skill_text(text, SkillSource::Global).unwrap();
        assert_eq!(
            skill.senses,
            vec!["weather".to_string()],
            "an unknown sense is left out"
        );
        assert_eq!(skill.tool_defs[0].senses, vec!["weather".to_string()]);
        let words = "---\nname: diary\ndescription: Keep\nsenses: [user_words]\n---\nBody";
        let words = parse_skill_text(words, SkillSource::Global).unwrap();
        assert_eq!(words.senses, vec!["user_words".to_string()]);
        let bare = parse_skill_text("---\nname: x\ndescription: y\n---\n", SkillSource::Global);
        assert!(bare.unwrap().senses.is_empty());
    }

    #[test]
    fn a_skill_declares_the_verbs_it_logs_and_the_engines_are_not_its_to_take() {
        let text = "---\nname: notes\ndescription: Keep\nactivity-verbs: [archive, import_csv, used, Bad Verb, connect]\n---\nBody";
        let skill = parse_skill_text(text, SkillSource::Project).unwrap();
        assert_eq!(skill.activity_verbs, vec!["archive".to_string(), "import_csv".to_string()]);
        let bare = parse_skill_text("---\nname: x\ndescription: y\n---\nBody", SkillSource::Project);
        assert!(bare.unwrap().activity_verbs.is_empty());
    }

    #[test]
    fn a_skill_declares_its_world_line_and_a_bad_one_never_costs_the_skill() {
        let text = "---\nname: notes\ndescription: Keep\nworld-line:\n  file: data/world.json\n  fields: [notes, pinned]\n---\nBody";
        let skill = parse_skill_text(text, SkillSource::Global).unwrap();
        let line = skill.world_line.unwrap();
        assert_eq!(line.file, "data/world.json");
        assert_eq!(line.fields, vec!["notes".to_string(), "pinned".to_string()]);

        let bad = "---\nname: notes\ndescription: Keep\nworld-line:\n  file: ../x.json\n  fields: notes\n---\nBody";
        let skill = parse_skill_text(bad, SkillSource::Global).unwrap();
        assert!(skill.world_line.is_none(), "dropped, and the skill still loads");

        let project = parse_skill_text(text, SkillSource::Project).unwrap();
        assert!(project.world_line.is_none(), "installed skills only");
    }

    #[test]
    fn a_skill_declares_offers_for_a_problem_with_its_tools_tier() {
        let text = "---\nname: shifu\ndescription: Tidy\napp:\n  launcher: web\n  entry: index.html\ntools:\n  - name: Scan\n    description: Scan.\n    cmd: \"echo hi\"\n    tier: read\noffers:\n  storage-filling:\n    - { open: files }\n    - { tool: Scan }\n    - { tool: Gone }\n---\nBody";
        let skill = parse_skill_text(text, SkillSource::Global).unwrap();
        use crate::perception::offer::Offer;
        let offers: Vec<&Offer> = skill.offers.iter().map(|d| &d.offer).collect();
        assert_eq!(
            offers,
            vec![
                &Offer::Open { skill: "shifu".into(), view: Some("files".into()) },
                &Offer::Tool {
                    skill: "shifu".into(),
                    tool: "Scan".into(),
                    args: serde_json::Value::Null,
                    tier: crate::engine::permission::ActionClass::Read
                },
            ],
            "a tool it does not declare is left out; the skill still loads"
        );
        let project = parse_skill_text(text, SkillSource::Project).unwrap();
        assert!(project.offers.is_empty(), "installed skills only");
    }

    /// What a tap on an offer says of its tool, whatever way its tier was
    /// written: only a read runs without asking first; the words a tap
    /// carries for the read, edit and admin tools and for one with no tier.
    #[test]
    fn a_tap_asks_first_unless_its_tool_only_reads() {
        use crate::perception::offer::{Offer, Remedy};
        let words = [
            ("TRead", Some("read")),
            ("TEdit", Some("edit")),
            ("TWrite", Some("write")),
            ("TDestroy", Some("destructive")),
            ("TAdmin", Some("admin")),
            ("TAbsent", None),
            ("TChat", Some("chat")),
            ("TNonsense", Some("nonsense")),
        ];
        let mut tools = String::new();
        let mut offers = String::new();
        for (name, word) in words {
            let tier = word.map(|w| format!("    tier: {w}\n")).unwrap_or_default();
            tools.push_str(&format!("  - name: {name}\n    description: d\n    cmd: \"echo hi\"\n{tier}"));
            offers.push_str(&format!("  p-{}:\n    - {{ tool: {name} }}\n", name.to_lowercase()));
        }
        let text = format!("---\nname: zz\ndescription: d\ntools:\n{tools}offers:\n{offers}---\nBody");
        let skill = parse_skill_text(&text, SkillSource::Global).unwrap();
        assert_eq!(skill.offers.len(), words.len());
        for (declared, (name, word)) in skill.offers.iter().zip(words) {
            let facts = Remedy::of(vec![declared.offer.clone()], "none").facts();
            let reads = word == Some("read");
            let said = if reads { "(only reads)" } else { "(changes things, asks the person first)" };
            assert!(facts.contains(said), "{name}: {facts}");
            let Offer::Tool { tier, .. } = &declared.offer else { panic!("{name}") };
            if let Some(expect) = match word {
                Some("read" | "edit" | "destructive" | "admin") => word,
                None => Some("admin"),
                _ => None,
            } {
                assert_eq!(tier.word(), expect, "{name}");
            }
        }
    }

    #[test]
    fn a_tool_declares_what_others_read_of_its_result() {
        let text = "---\nname: game\ndescription: Play\ntools:\n  - name: Look\n    description: Look.\n    cmd: \"echo hi\"\n    others_read: [scene.place, page_did]\n  - name: Bag\n    description: Bag.\n    cmd: \"echo hi\"\n---\nBody";
        let skill = parse_skill_text(text, SkillSource::Global).unwrap();
        assert_eq!(skill.tool_defs[0].others_read, ["scene.place", "page_did"]);
        assert!(skill.tool_defs[1].others_read.is_empty());
    }

    #[test]
    fn a_skill_declares_its_closing_question() {
        let text = "---\nname: game\ndescription: Play\nclosing-ask: true\n---\nBody";
        assert!(
            parse_skill_text(text, SkillSource::Global)
                .unwrap()
                .closing_ask
        );
        let bare = parse_skill_text("---\nname: x\ndescription: y\n---\n", SkillSource::Global);
        assert!(!bare.unwrap().closing_ask);
    }

    /// `keep:` lists the skill's own files the person edits; absent, none.
    #[test]
    fn a_skill_declares_files_of_the_persons_to_keep() {
        let text = "---\nname: pulse\ndescription: d\nkeep: [references/brief.md]\n---\nBody";
        let skill = parse_skill_text(text, SkillSource::Global).unwrap();
        assert_eq!(skill.keep, vec!["references/brief.md"]);
        let bare = parse_skill_text("---\nname: x\ndescription: y\n---\n", SkillSource::Global);
        assert!(bare.unwrap().keep.is_empty());
    }

    /// `reach: anywhere` is kept on the tool; absent, it is `here`; a tool
    /// that is the page's own door (`page_only`) cannot also be `anywhere`.
    #[test]
    fn a_tool_declares_where_it_is_offered() {
        use crate::engine::skill::reach::Reach;
        let tools = |extra: &str| {
            format!(
                "---\nname: jb\ndescription: d\ntools:\n  - name: Play\n    description: d\n    cmd: \"echo\"\n    tier: edit\n{extra}  - name: Look\n    description: d\n    cmd: \"echo\"\n    tier: read\n---\nBody"
            )
        };
        let skill = parse_skill_text(&tools("    reach: anywhere\n"), SkillSource::Global).unwrap();
        assert_eq!(skill.tool_defs[0].reach, Reach::Anywhere);
        assert_eq!(skill.tool_defs[1].reach, Reach::Ling, "absent is Ling's");
        let both = parse_skill_text(&tools("    reach: anywhere\n    page_only: true\n"), SkillSource::Global);
        let why = both.err().expect("refused").to_string();
        assert!(why.contains("'Play'") && why.contains("page_only") && why.contains("anywhere"), "{why}");
        let page = parse_skill_text(&tools("    page_only: true\n"), SkillSource::Global);
        assert!(page.is_ok(), "page_only alone is as it was");
    }

    /// `press:` is a button of the skill's own page, Ling's alone, and never
    /// what must be asked of the person.
    #[test]
    fn a_press_is_a_button_of_a_page_and_never_a_costly_one() {
        use crate::engine::skill_tool::SkillToolKind;
        let skill = |app: &str, tool: &str| {
            let text = format!(
                "---\nname: jb\ndescription: d\n{app}tools:\n  - name: Begin\n    description: d\n    press: begin\n{tool}---\nBody"
            );
            parse_skill_text(&text, SkillSource::Global)
        };
        let web = "app:\n  launcher: web\n  entry: index.html\n";
        let good = skill(web, "    tier: edit\n").unwrap();
        assert_eq!(good.tool_defs[0].kind(), SkillToolKind::Press);
        for (app, tool, says) in [
            ("", "    tier: edit\n", "needs a page"),
            (web, "", "asked of the person"),
            (web, "    tier: destructive\n", "asked of the person"),
            (web, "    tier: admin\n", "asked of the person"),
            (web, "    tier: edit\n    cmd: \"echo\"\n", "stands alone"),
            (web, "    tier: read\n    pet: true\n", "Ling's alone"),
            (web, "    tier: edit\n    remote: true\n", "Ling's alone"),
            (web, "    tier: edit\n    page_only: true\n", "Ling's alone"),
            (web, "    tier: edit\n    reach: anywhere\n", "Ling's alone"),
        ] {
            let why = skill(app, tool).err().unwrap_or_else(|| panic!("{app}{tool}: taken")).to_string();
            assert!(why.contains("'Begin'") && why.contains(says), "{why}");
        }
    }

    /// `memory-scan: false` makes the app a practice place; absent or
    /// `true`, it is not.
    #[test]
    fn a_skill_declares_a_practice_place() {
        let parse = |extra: &str| {
            parse_skill_text(
                &format!("---\nname: school\ndescription: d\n{extra}---\nBody"),
                SkillSource::Global,
            )
            .unwrap()
            .practice
        };
        assert!(parse("memory-scan: false\n"));
        assert!(!parse("memory-scan: true\n"));
        assert!(!parse(""));
    }

    #[test]
    fn outside_agents_defaults_open_and_accepts_only_known_values() {
        use crate::engine::skill::record::OutsideAgents;
        let parse = |extra: &str| parse_skill_text(
            &format!("---\nname: vault\ndescription: d\n{extra}---\nBody"),
            SkillSource::Global,
        );
        assert_eq!(parse("").unwrap().outside_agents, OutsideAgents::Open);
        assert_eq!(parse("outside-agents: closed\n").unwrap().outside_agents, OutsideAgents::Closed);
        assert_eq!(parse("outside-agents: open\n").unwrap().outside_agents, OutsideAgents::Open);
        assert!(parse("outside-agents: unknown\n").is_err());
    }

    /// `data: per-account` is read; an installed skill that declares it with
    /// a save outside `data/` is refused, saying why; a project copy's is
    /// ignored; a word that is not `per-account` is refused.
    #[test]
    fn a_skill_declares_its_data_per_account() {
        use crate::engine::skill::DataScope;
        let skill = |extra: &str, source| {
            parse_skill_text(&format!("---\nname: dj\ndescription: d\n{extra}---\nb\n"), source)
        };
        let declared = skill("data: per-account\n", SkillSource::Global).unwrap();
        assert_eq!(declared.data, Some(DataScope::PerAccount));
        assert_eq!(skill("", SkillSource::Global).unwrap().data, None);
        for ok in ["data/state.json", "[data, data/worlds]"] {
            let text = format!("data: per-account\ncloud:\n  save: {ok}\n");
            assert!(skill(&text, SkillSource::Global).is_ok(), "{ok}");
        }
        for bad in ["state.json", "[data/a.json, b.json]", "data/../x.json", "database/x.json", "/data/x", "./data/x"] {
            let text = format!("data: per-account\ncloud:\n  save: {bad}\n");
            let err = skill(&text, SkillSource::Global).unwrap_err().to_string();
            assert!(err.contains("outside it"), "{bad}: {err}");
        }
        let project = skill("data: per-account\ncloud:\n  save: x.json\n", SkillSource::Project).unwrap();
        assert_eq!(project.data, None, "installed skills only");
        assert!(skill("data: shared\n", SkillSource::Global).is_err());
        let odd = parse_skill_text("---\nname: My App\ndescription: d\ndata: per-account\n---\nb\n", SkillSource::Global);
        assert!(odd.unwrap_err().to_string().contains("[a-z0-9-]"));
    }

    #[test]
    fn a_skill_declares_how_busy_messages_wait() {
        use crate::engine::skill::QueueMode;
        let text = "---\nname: game\ndescription: Play\nqueue: after-turn\n---\nBody";
        assert_eq!(
            parse_skill_text(text, SkillSource::Global).unwrap().queue,
            QueueMode::AfterTurn
        );
        let bare = parse_skill_text("---\nname: x\ndescription: y\n---\n", SkillSource::Global);
        assert_eq!(bare.unwrap().queue, QueueMode::Steer);
    }

    #[test]
    fn a_skill_lists_its_starter_buttons() {
        let text = "---\nname: cfo\ndescription: Money\nsuggestions:\n  - Review my portfolio\n  - How are my investments?\n---\nBody";
        let skill = parse_skill_text(text, SkillSource::Global).unwrap();
        assert_eq!(
            skill.suggestions,
            vec!["Review my portfolio", "How are my investments?"]
        );
        let bare = parse_skill_text("---\nname: x\ndescription: y\n---\n", SkillSource::Global);
        assert!(bare.unwrap().suggestions.is_empty());
    }

    #[test]
    fn test_parse_skill_no_frontmatter() {
        let err = parse_skill_text("no frontmatter here", SkillSource::Global).unwrap_err();
        assert!(err.to_string().contains("YAML frontmatter"));
    }

    #[test]
    fn test_parse_skill_missing_closing() {
        let err =
            parse_skill_text("---\nname: x\ndescription: y\n", SkillSource::Global).unwrap_err();
        assert!(err.to_string().contains("closing frontmatter"));
    }

    #[test]
    fn test_parse_skill_with_trigger() {
        let text = r#"---
name: commit
description: Commit helper
trigger: "/commit"
---
Help commit."#;
        let skill = parse_skill_text(text, SkillSource::Project).unwrap();
        assert_eq!(skill.trigger.as_deref(), Some("/commit"));
    }

    /// The billing product is the skill's own declaration — the engine keeps
    /// no list of apps — and a skill that declares none bills the shared bucket.
    #[test]
    fn a_skill_declares_its_own_product() {
        let text = "---\nname: cfo\ndescription: Money\nproduct: cfo\n---\nBody.";
        let skill = parse_skill_text(text, SkillSource::Global).unwrap();
        assert_eq!(skill.product.as_deref(), Some("cfo"));
        assert!(
            skill.cloud.is_none(),
            "a product needs no cloud, so no sign-in gate"
        );

        let plain = parse_skill_text(
            "---\nname: dj\ndescription: Music\n---\nBody.",
            SkillSource::Global,
        )
        .unwrap();
        assert!(plain.product.is_none());
    }

    /// A skill declares which phone facts stamp which of its quests, and its
    /// own writer — the engine names neither.
    #[test]
    fn a_skill_declares_its_quest_facts() {
        let text = "---\nname: zz\ndescription: d\nquests:\n  stamp: bash scripts/quest.sh {id} {at}\n  facts:\n    photos-clean: shifu-clear\n---\nBody.";
        let skill = parse_skill_text(text, SkillSource::Global).unwrap();
        let q = skill.quests.expect("quests parsed");
        assert_eq!(q.stamp, "bash scripts/quest.sh {id} {at}");
        assert_eq!(
            q.facts.get("photos-clean").map(String::as_str),
            Some("shifu-clear")
        );
        let plain =
            parse_skill_text("---\nname: zz\ndescription: d\n---\nB", SkillSource::Global).unwrap();
        assert!(plain.quests.is_none());
    }

    /// A synced folder may name the command a device's listing starts.
    #[test]
    fn a_sync_declares_its_on_list_command() {
        let text = "---\nname: zz\ndescription: d\nsync:\n  dir: ~/X\n  items: [mp3]\n  on-list: bash $SKILL_DIR/scripts/chase.sh\n---\nBody.";
        let skill = parse_skill_text(text, SkillSource::Global).unwrap();
        let sync = skill.sync.expect("sync parsed");
        assert_eq!(
            sync.on_list.as_deref(),
            Some("bash $SKILL_DIR/scripts/chase.sh")
        );
        let plain = "---\nname: zz\ndescription: d\nsync:\n  dir: ~/X\n  items: [mp3]\n---\nB";
        let plain = parse_skill_text(plain, SkillSource::Global).unwrap();
        assert!(plain.sync.unwrap().on_list.is_none());
    }

    /// A skill declares the lines it may push to a closed phone; a line id
    /// the herald can't key on, or a prompt outside its folder, is dropped.
    #[test]
    fn a_skill_declares_its_push_lines() {
        let text = "---\nname: zz\ndescription: d\nnotices:\n  - line: watch\n    tier: record\n    prompt: notices/watch.md\n    after: watch\n    facts: perl scripts/x.pl notice\n  - line: Bad Id\n    tier: hand\n    prompt: p.md\n  - line: sneaky\n    tier: hand\n    prompt: ../../etc/passwd\n---\nBody.";
        let skill = parse_skill_text(text, SkillSource::Global).unwrap();
        assert_eq!(skill.notices.len(), 1);
        let n = &skill.notices[0];
        assert_eq!(n.line, "watch");
        assert_eq!(n.tier, crate::engine::skill::NoticeTier::Record);
        assert_eq!(n.after.as_deref(), Some("watch"));
        assert_eq!(n.facts.as_deref(), Some("perl scripts/x.pl notice"));
    }

    /// A skill says where its sessions stand for each agent, and may keep one
    /// away until its own state says otherwise; none of it is required.
    #[test]
    fn a_skill_declares_its_place_per_agent() {
        let text = "---\nname: zz\ndescription: d\nplace:\n  ling: The world and its storyteller.\n  yinyue:\n    text: At the player's side.\n    absent_until: {file: data/state.json, path: companion.joined}\n---\nBody.";
        let skill = parse_skill_text(text, SkillSource::Global).unwrap();
        let place = skill.place.expect("place parsed");
        assert_eq!(
            place.text_for("ling"),
            Some("The world and its storyteller.")
        );
        assert_eq!(place.text_for("yinyue"), Some("At the player's side."));
        let plain =
            parse_skill_text("---\nname: zz\ndescription: d\n---\nB", SkillSource::Global).unwrap();
        assert!(plain.place.is_none());
    }

    #[test]
    fn test_parse_skill_with_all_optional_fields() {
        let text = r#"---
name: advanced
description: Advanced skill
user-invocable: false
disable-model-invocation: true
argument-hint: "project name"
allowed-tools: [Read, Write]
model: gpt-4
context: my-context
agent: coder
---
Content."#;
        let skill = parse_skill_text(text, SkillSource::Global).unwrap();
        assert!(!skill.user_invocable);
        assert!(skill.disable_model_invocation);
        assert_eq!(skill.argument_hint.as_deref(), Some("project name"));
        assert_eq!(
            skill.allowed_tools,
            Some(vec!["Read".to_string(), "Write".to_string()])
        );
        assert_eq!(skill.model.as_deref(), Some("gpt-4"));
        assert_eq!(skill.context.as_deref(), Some("my-context"));
        assert_eq!(skill.agent.as_deref(), Some("coder"));
    }

    #[tokio::test]
    async fn test_match_trigger_empty() {
        let mgr = make_manager();
        assert!(mgr.match_trigger("hello").await.is_none());
    }

    #[tokio::test]
    async fn test_match_trigger_basic() {
        let mgr = make_manager();
        {
            let mut triggers = mgr.triggers.lock().await;
            triggers.insert("/commit".to_string(), "commit-skill".to_string());
        }
        let result = mgr.match_trigger("/commit fix bug").await;
        assert!(result.is_some());
        let (name, remaining) = result.unwrap();
        assert_eq!(name, "commit-skill");
        assert_eq!(remaining, "fix bug");
    }

    #[tokio::test]
    async fn test_match_trigger_longest_wins() {
        let mgr = make_manager();
        {
            let mut triggers = mgr.triggers.lock().await;
            triggers.insert("/c".to_string(), "short".to_string());
            triggers.insert("/commit".to_string(), "long".to_string());
        }
        let result = mgr.match_trigger("/commit message").await;
        assert!(result.is_some());
        let (name, _) = result.unwrap();
        assert_eq!(name, "long");
    }

    #[tokio::test]
    async fn test_match_trigger_no_match() {
        let mgr = make_manager();
        {
            let mut triggers = mgr.triggers.lock().await;
            triggers.insert("/commit".to_string(), "commit-skill".to_string());
        }
        assert!(mgr.match_trigger("hello world").await.is_none());
    }

    #[tokio::test]
    async fn test_load_from_dir_nested() {
        let mgr = make_manager();
        let dir = tempfile::tempdir().unwrap();

        // Create a flat .md skill
        let flat_skill = r#"---
name: flat-skill
description: Flat skill
---
Flat content."#;
        std::fs::write(dir.path().join("flat.md"), flat_skill).unwrap();

        // Create a nested skill
        let nested_dir = dir.path().join("nested-skill");
        std::fs::create_dir(&nested_dir).unwrap();
        let nested_skill = r#"---
name: nested-skill
description: Nested skill
---
Nested content."#;
        std::fs::write(nested_dir.join("SKILL.md"), nested_skill).unwrap();

        let mut skills = std::collections::HashMap::new();
        mgr.load_from_dir_nested(dir.path(), SkillSource::Global, &mut skills)
            .await
            .unwrap();

        assert_eq!(skills.len(), 2);
        assert!(skills.contains_key("flat-skill"));
        assert!(skills.contains_key("nested-skill"));
    }

    #[test]
    fn test_parse_skill_with_app_config() {
        let text = r#"---
name: arcade-game
description: Retro arcade games
app:
  launcher: web
  entry: index.html
  width: 800
  height: 600
---
Play games."#;
        let skill = parse_skill_text(text, SkillSource::Global).unwrap();
        assert_eq!(skill.name, "arcade-game");
        let app = skill.app.unwrap();
        assert_eq!(app.launcher, "web");
        assert_eq!(app.entry, "index.html");
        assert_eq!(app.width, Some(800));
        assert_eq!(app.height, Some(600));
    }

    #[test]
    fn app_allow_gates_device_features() {
        let declared = r#"---
name: hand-signs
description: A camera game
app:
  launcher: web
  entry: index.html
  allow: [camera, teleport]
---
Play."#;
        let app = parse_skill_text(declared, SkillSource::Global)
            .unwrap()
            .app
            .unwrap();
        assert!(app.allows("camera"));
        // Declaring camera is not declaring the microphone.
        assert!(!app.allows("microphone"));
        // Unknown names never count, even when declared.
        assert!(!app.allows("teleport"));
        assert_eq!(app.permissions_policy(), "camera=(self), microphone=()");

        let undeclared = r#"---
name: board-game
description: No camera
app:
  launcher: web
  entry: index.html
---
Play."#;
        let app = parse_skill_text(undeclared, SkillSource::Global)
            .unwrap()
            .app
            .unwrap();
        assert!(app.allow.is_empty());
        assert!(!app.allows("camera"));
        assert_eq!(app.permissions_policy(), "camera=(), microphone=()");

        let mic = r#"---
name: karaoke
description: Sings along
app:
  launcher: web
  entry: index.html
  allow: [microphone]
---
Sing."#;
        let app = parse_skill_text(mic, SkillSource::Global)
            .unwrap()
            .app
            .unwrap();
        assert!(app.allows("microphone"));
        assert!(!app.allows("camera"));
        assert_eq!(app.permissions_policy(), "camera=(), microphone=(self)");
    }

    #[test]
    fn app_frontmatter_ignores_unknown_keys() {
        let text = "---\nname: fixture\ndescription: App fixture\napp:\n  launcher: web\n  entry: index.html\n  settings: pages/options.html\n  future-field: { nested: true }\n---\nBody";
        let skill = parse_skill_text(text, SkillSource::Global).unwrap();
        let app = skill.app.unwrap();
        assert_eq!(app.launcher, "web");
        assert_eq!(app.entry, "index.html");
        assert_eq!(app.settings.as_deref(), Some("pages/options.html"));
        assert!(app.list);
    }

    #[test]
    fn invalid_settings_paths_leave_the_skill_runnable_without_a_settings_page() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("fixture");
        std::fs::create_dir_all(dir.join("pages")).unwrap();
        std::fs::write(dir.join("pages/options.html"), "settings").unwrap();
        std::fs::write(tmp.path().join("outside.html"), "outside").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(tmp.path().join("outside.html"), dir.join("link.html")).unwrap();

        let load = |launcher: &str, settings: &str| {
            let text = format!("---\nname: fixture\ndescription: App fixture\napp:\n  launcher: {launcher}\n  entry: index.html\n{settings}---\nBody");
            std::fs::write(dir.join("SKILL.md"), text).unwrap();
            let app = load_skill_from_path(&dir, SkillSource::Global)
                .unwrap()
                .unwrap()
                .app
                .unwrap();
            assert_eq!(app.entry, "index.html");
            app
        };
        let app = load("web", "  settings: pages/options.html\n");
        assert_eq!(
            serde_json::to_value(app).unwrap()["settings"],
            "pages/options.html"
        );
        for path in [
            "../outside.html",
            "/outside.html",
            "pages",
            "missing.html",
            "pages/./options.html",
        ] {
            assert!(
                load("web", &format!("  settings: '{path}'\n"))
                    .settings
                    .is_none(),
                "{path}"
            );
        }
        #[cfg(unix)]
        assert!(load("web", "  settings: link.html\n").settings.is_none());
        assert!(load("bash", "  settings: pages/options.html\n")
            .settings
            .is_none());
        assert!(serde_json::to_value(load("web", ""))
            .unwrap()
            .get("settings")
            .is_none());
    }

    #[test]
    fn test_parse_skill_without_app_config() {
        let text = r#"---
name: normal-skill
description: A normal skill
---
No app."#;
        let skill = parse_skill_text(text, SkillSource::Global).unwrap();
        assert!(skill.app.is_none());
    }

    #[test]
    fn test_parse_frontmatter_meta() {
        let text = "---\nname: my-skill\ndescription: A sample skill\n---\nContent here.";
        let (name, desc) = parse_frontmatter_meta(text).unwrap();
        assert_eq!(name, "my-skill");
        assert_eq!(desc, "A sample skill");
    }

    #[test]
    fn test_parse_frontmatter_meta_no_frontmatter() {
        assert!(parse_frontmatter_meta("no frontmatter").is_none());
    }

    #[test]
    fn test_parse_frontmatter_meta_missing_closing() {
        assert!(parse_frontmatter_meta("---\nname: x\ndescription: y\n").is_none());
    }

    fn seed(dir: &Path, files: &[(&str, &str)]) {
        for (rel, content) in files {
            let p = dir.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, content).unwrap();
        }
    }

    #[test]
    fn test_migrate_renamed_skill_moves_data_and_removes_old() {
        let tmp = tempfile::tempdir().unwrap();
        seed(
            tmp.path(),
            &[
                ("sys-doctor/SKILL.md", "---\nname: sys-doctor\n---\n"),
                ("sys-doctor/data/media/removals.jsonl", "{}\n"),
            ],
        );
        migrate_renamed_skill_data(tmp.path(), "sys-doctor", "apple-shifu");
        assert!(!tmp.path().join("sys-doctor").exists());
        assert!(tmp
            .path()
            .join("apple-shifu/data/media/removals.jsonl")
            .exists());
    }

    #[test]
    fn test_migrate_renamed_skill_no_data_still_removes_old() {
        let tmp = tempfile::tempdir().unwrap();
        seed(tmp.path(), &[("sys-doctor/SKILL.md", "x")]);
        migrate_renamed_skill_data(tmp.path(), "sys-doctor", "apple-shifu");
        assert!(!tmp.path().join("sys-doctor").exists());
    }

    #[test]
    fn test_migrate_renamed_skill_keeps_old_when_both_have_data() {
        let tmp = tempfile::tempdir().unwrap();
        seed(
            tmp.path(),
            &[
                ("sys-doctor/SKILL.md", "x"),
                ("sys-doctor/data/a.txt", "old"),
                ("apple-shifu/data/b.txt", "new"),
            ],
        );
        migrate_renamed_skill_data(tmp.path(), "sys-doctor", "apple-shifu");
        assert!(tmp.path().join("sys-doctor/data/a.txt").exists());
        assert!(tmp.path().join("apple-shifu/data/b.txt").exists());
    }

    #[test]
    fn test_migrate_renamed_skill_ignores_foreign_dir() {
        let tmp = tempfile::tempdir().unwrap();
        seed(tmp.path(), &[("sys-doctor/data/a.txt", "no SKILL.md here")]);
        migrate_renamed_skill_data(tmp.path(), "sys-doctor", "apple-shifu");
        assert!(tmp.path().join("sys-doctor/data/a.txt").exists());
    }

    /// State files record absolute paths; a move that leaves them pointing at
    /// the old slug silently breaks restore and purge (which is exactly what
    /// the sys-doctor rename shipped in 2026-07).
    #[test]
    fn test_migrate_rewrites_absolute_paths_in_state_files() {
        let tmp = tempfile::tempdir().unwrap();
        seed(
            tmp.path(),
            &[
                ("old/SKILL.md", "x"),
                (
                    "old/data/media/removals.jsonl",
                    "{\"trash\":\"/home/u/.linggen/skills/old/data/media/trash/a.HEIC\"}\n",
                ),
                (
                    "old/data/media/notes.bin",
                    "/home/u/.linggen/skills/old/keep",
                ),
            ],
        );
        migrate_renamed_skill_data(tmp.path(), "old", "new");

        let moved =
            std::fs::read_to_string(tmp.path().join("new/data/media/removals.jsonl")).unwrap();
        assert!(moved.contains("skills/new/data/media/trash/a.HEIC"));
        assert!(!moved.contains("skills/old/"));

        // Non-text extensions are left byte-identical — thumbnails and venv
        // binaries must never be rewritten.
        let untouched =
            std::fs::read_to_string(tmp.path().join("new/data/media/notes.bin")).unwrap();
        assert!(untouched.contains("skills/old/keep"));
    }

    #[test]
    fn test_declared_rename_migrates_without_a_hardcoded_table() {
        let tmp = tempfile::tempdir().unwrap();
        seed(tmp.path(), &[
            ("mac-shifu/SKILL.md", "---\nname: mac-shifu\ndescription: d\n---\n"),
            ("mac-shifu/data/media/archive.jsonl", "{}\n"),
            (
                "apple-shifu/SKILL.md",
                "---\nname: apple-shifu\ndescription: d\nrenamed-from: [mac-shifu, sys-doctor]\n---\n",
            ),
        ]);
        migrate_declared_renames(tmp.path());
        assert!(
            !tmp.path().join("mac-shifu").exists(),
            "old slug should be gone"
        );
        assert!(tmp
            .path()
            .join("apple-shifu/data/media/archive.jsonl")
            .exists());
    }

    #[test]
    fn test_declared_rename_leaves_unrelated_skills_alone() {
        let tmp = tempfile::tempdir().unwrap();
        seed(
            tmp.path(),
            &[
                ("cfo/SKILL.md", "---\nname: cfo\ndescription: d\n---\n"),
                ("cfo/data/ledger.json", "{}\n"),
                (
                    "apple-shifu/SKILL.md",
                    "---\nname: apple-shifu\ndescription: d\nrenamed-from: mac-shifu\n---\n",
                ),
            ],
        );
        migrate_declared_renames(tmp.path());
        assert!(tmp.path().join("cfo/data/ledger.json").exists());
    }
}
