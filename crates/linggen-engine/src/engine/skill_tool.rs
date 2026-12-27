use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use tracing::info;

use super::skill::params::{self, SessionParamDef, SessionParams};
use super::tools::ToolResult;
use crate::account::data::AppReach;

/// Recursively detects no-op payloads. Returns true for `null`, empty
/// strings, empty objects/arrays, and — crucially — arrays whose entries
/// are all effectively empty (e.g. `[{}]`) and objects whose fields are
/// all effectively empty (e.g. `{"top_bar": null, "body": null}`).
///
/// Catches the gpt-5.5 pattern of satisfying "non-empty array" by
/// passing `[{}]` while emitting no real content.
fn is_effectively_empty(val: &Value) -> bool {
    match val {
        Value::Null => true,
        Value::String(s) => s.is_empty(),
        Value::Array(a) => a.iter().all(is_effectively_empty),
        Value::Object(m) => m.values().all(is_effectively_empty),
        _ => false, // numbers, bools — concrete content
    }
}

fn default_param_type() -> String {
    "string".to_string()
}

fn default_timeout() -> u64 {
    30000
}

fn default_max_output_bytes() -> usize {
    super::tools::DEFAULT_MAX_TOOL_OUTPUT_BYTES
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillParamDef {
    #[serde(rename = "type", default = "default_param_type")]
    pub param_type: String,
    #[serde(default)]
    pub required: bool,
    pub default: Option<Value>,
    #[serde(default)]
    pub description: String,
    /// For array types: schema of each item. If omitted, defaults to `{"type": "object"}`.
    #[serde(default)]
    pub items: Option<Value>,
}

/// How a skill-declared tool is dispatched. Determined by which frontmatter
/// fields are populated:
///
/// - `cmd: "..."`   → `Shell` (shell execution, the classic skill tool)
/// - `endpoint: ...` → `Http` (read so that it is told apart from a data
///   tool, and refused at the call: Linggen runs none)
/// - `press: ...`   → `Press` (a button of the app's open page, pressed
///   there: `engine::page_press`)
/// - none of them   → `Data` (no side effect; args surface as a
///   `content_block` event for app skill UIs)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkillToolKind {
    Shell,
    Http,
    Press,
    Data,
}

impl SkillToolKind {
    /// Whether a call from outside the app's own session (`AppTool`, a live
    /// voice) has something to run: a command, or a button to press.
    pub fn runs_from_elsewhere(self) -> bool {
        match self {
            Self::Shell | Self::Press => true,
            Self::Http | Self::Data => false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillToolDef {
    pub name: String,
    pub description: String,
    /// Shell command to execute. If empty *and* `endpoint` is also empty,
    /// the tool is a **data tool** — args surface as a `content_block`
    /// event for app skill UIs without running anything.
    #[serde(default)]
    pub cmd: String,
    /// Present makes this an **HTTP tool**, which Linggen does not run
    /// ([`SkillToolKind::Http`]).
    #[serde(default)]
    pub endpoint: Option<String>,
    /// `press: <button>` — the tool is a button of the app's open page, by
    /// the name the page gives it (`shared/page-press.js`): the page presses
    /// it and says what came of it (`engine::page_press`). Its `timeout_ms`
    /// is how long the page may take.
    #[serde(default)]
    pub press: Option<String>,
    /// What the tool does to the person's things, written as `tier:` in
    /// `SKILL.md` (`read` | `edit` | `admin`) and held as a class from the
    /// moment it is read (`permission::ActionClass`: the one place the
    /// word is read, and the one place that says what a tool with none
    /// is). Applies to shell tools and presses. Data tools ignore it (no side
    /// effect to gate).
    #[serde(default, rename = "tier")]
    pub class: crate::engine::permission::ActionClass,
    #[serde(default)]
    pub args: BTreeMap<String, SkillParamDef>,
    #[serde(default)]
    pub returns: Option<String>,
    #[serde(default = "default_timeout")]
    pub timeout_ms: u64,
    /// Byte budget for each output stream returned to the model. A skill
    /// whose tool legitimately reports more raises it; one whose script can
    /// spill (a raw page dump, a shape probe) lowers it. Past the budget the
    /// head and tail survive with a marker naming what was dropped.
    #[serde(default = "default_max_output_bytes")]
    pub max_output_bytes: usize,
    /// `page_only: true` — the skill's page calls it through
    /// `POST /api/skills/{skill}/tools/{tool}`; it is never offered to the
    /// model. A page's door to the same scripts the model's tools run.
    #[serde(default)]
    pub page_only: bool,
    /// `others_read: [scene.place, …]` — what another member at a shared
    /// table reads of this tool's JSON result (`doc/session.md`
    /// § The thread): the named fields, as dotted paths (through a list,
    /// each item's), instead of the head of the whole output. The rest —
    /// instructions to the caller, data for its own next move — stays the
    /// caller's. Absent: the head of the output.
    #[serde(default)]
    pub others_read: Vec<String>,
    /// `sound: <field>` — the call may make this Mac play sound. The field
    /// of its JSON result that is `true` once the sound has started
    /// ([`Self::started_sound`]): a page that listens is told, and waits.
    #[serde(default)]
    pub sound: Option<String>,
    /// `ends_later: <field>` — the command only starts work that goes on
    /// after it (a download's worker). The field of its JSON result that is
    /// `true`, or a number above 0, when it left work going on
    /// ([`Self::left_work_going`]): the agent that called is told the end
    /// (`engine::app_work`).
    #[serde(default)]
    pub ends_later: Option<String>,
    /// `card: figures` — its JSON answer holds a `card` object the chat draws
    /// beside her words, and no model is sent (`engine::tool_card`).
    #[serde(default)]
    pub card: Option<super::tool_card::CardKind>,
    /// `pet: true` — the companion may call it through `AppTool` to read the
    /// skill's state. Only a read-tier shell tool qualifies; the engine
    /// refuses anything else whatever the flag says.
    #[serde(default)]
    pub pet: bool,
    /// `remote: true` — another device's agent may call it: the Mac lists it
    /// on the retained `mac/tools` catalog and the caller runs it through the
    /// page's door. Only a model-facing shell tool qualifies (`remote_tools`).
    #[serde(default)]
    pub remote: bool,
    /// `reach: anywhere` — also offered from other sessions, through
    /// `AppTool`, and to Yinyue; absent: only in the app's own session
    /// (`skill::reach`). Never together with `page_only`.
    #[serde(default)]
    pub reach: crate::engine::skill::reach::Reach,
    /// Name of the skill that declared this tool, set at skill-load time.
    #[serde(skip)]
    pub skill_name: Option<String>,
    /// Directory containing the skill file; set at load time.
    #[serde(skip)]
    pub skill_dir: Option<PathBuf>,
    /// The owning skill's declared sync directory, stamped with its folder.
    #[serde(skip)]
    pub sync_dir: Option<String>,
    /// The senses the owning skill declares, stamped at load: each reaches
    /// the command as env (`crate::senses::tool_env`).
    #[serde(skip)]
    pub senses: Vec<String>,
    /// The session parameters the owning skill declares, stamped at load:
    /// `{{session.<name>}}` in `cmd` reads the calling session's value
    /// (`crate::engine::skill::params`).
    #[serde(skip)]
    pub session_params: BTreeMap<String, SessionParamDef>,
}

impl SkillToolDef {
    /// A tool that says only its name and what it is: every other field as a
    /// `SKILL.md` that leaves it out has it. What the engine makes itself
    /// starts here, so a new field is given its default in one place.
    pub(crate) fn named(name: &str, description: &str) -> Self {
        Self {
            name: name.to_string(),
            description: description.to_string(),
            cmd: String::new(),
            endpoint: None,
            press: None,
            class: Default::default(),
            args: BTreeMap::new(),
            returns: None,
            timeout_ms: default_timeout(),
            max_output_bytes: default_max_output_bytes(),
            page_only: false,
            others_read: Vec::new(),
            sound: None,
            ends_later: None,
            card: None,
            pet: false,
            remote: false,
            reach: Default::default(),
            skill_name: None,
            skill_dir: None,
            sync_dir: None,
            senses: Vec::new(),
            session_params: BTreeMap::new(),
        }
    }

    /// A command `skill` declares outside its tools (a stamp, a notice's
    /// facts, `sync.on-list`), as a tool of that skill no model is offered.
    pub(crate) fn command_of(skill: &super::skill::Skill, name: &str, description: &str, cmd: String) -> Self {
        Self {
            cmd,
            page_only: true,
            skill_name: Some(skill.name.clone()),
            skill_dir: skill.skill_dir.clone(),
            sync_dir: skill.sync.as_ref().map(|s| s.dir.clone()),
            senses: skill.senses.clone(),
            ..Self::named(name, description)
        }
    }

    /// Whether `reach` lets this tool run: an app's tool only with a reach
    /// of that app; a tool of no app only with none.
    fn reached_by(&self, reach: Option<&AppReach>) -> Result<()> {
        match (self.skill_name.as_deref(), reach) {
            (Some(app), Some(r)) if r.app() == app => Ok(()),
            (None, None) => Ok(()),
            (Some(app), _) => anyhow::bail!("{}", crate::account::data::not_your_app(app)),
            (None, Some(r)) => anyhow::bail!("'{}' is no tool of {}", self.name, r.app()),
        }
    }

    /// Whether `result` says the call has made this Mac play sound: the
    /// tool's own word, after the fact — never that it was only asked to.
    pub(crate) fn started_sound(&self, result: &ToolResult) -> bool {
        let (Some(field), ToolResult::CommandOutput { exit_code: Some(0), stdout, .. }) = (&self.sound, result) else {
            return false;
        };
        serde_json::from_str::<Value>(stdout.trim()).is_ok_and(|said| said[field.as_str()] == Value::Bool(true))
    }

    /// Whether `result` says the call left work going on whose end its
    /// command will report: the tool's own word, as [`Self::started_sound`].
    pub(crate) fn left_work_going(&self, result: &ToolResult) -> bool {
        let (Some(field), ToolResult::CommandOutput { exit_code: Some(0), stdout, .. }) = (&self.ends_later, result)
        else {
            return false;
        };
        let said: Value = serde_json::from_str(stdout.trim()).unwrap_or_default();
        said[field.as_str()] == Value::Bool(true) || said[field.as_str()].as_u64().is_some_and(|n| n > 0)
    }

    /// Its description as an agent in a session reads it: what the engine
    /// adds for a tool whose end is told is written here alone, so no app
    /// words it.
    pub(crate) fn described_to_agent(&self) -> String {
        match self.ends_later {
            Some(_) => format!("{} {}", self.description.trim_end(), super::app_work::TOLD_LATER),
            None => self.description.clone(),
        }
    }

    /// Classify how this tool should be dispatched based on which fields
    /// the skill author filled in.
    pub fn kind(&self) -> SkillToolKind {
        if self.press.is_some() {
            SkillToolKind::Press
        } else if self.endpoint.is_some() {
            SkillToolKind::Http
        } else if !self.cmd.is_empty() {
            SkillToolKind::Shell
        } else {
            SkillToolKind::Data
        }
    }
}

impl SkillToolDef {
    /// Why a `press:` tool cannot be one, `None` when it can (or is none).
    /// A press is Ling's, of a page, and never what must be asked of the
    /// person: what deletes, spends or sends is a command with its own class.
    pub(crate) fn press_fault(&self, has_a_web_app: bool) -> Option<&'static str> {
        let button = self.press.as_deref()?;
        let named = (1..=64).contains(&button.len())
            && button.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'));
        if !named {
            return Some("`press` names a button: letters, digits, _ and - only, 64 at most");
        }
        if !has_a_web_app {
            return Some("`press` needs a page: the skill has no `app` with `launcher: web`");
        }
        if !self.cmd.is_empty() || self.endpoint.is_some() {
            return Some("`press` stands alone, with no `cmd` or `endpoint`");
        }
        if self.page_only || self.pet || self.remote || self.reach.is_offered_anywhere() {
            return Some("`press` is Ling's alone: no `page_only`, `pet`, `remote` or `reach: anywhere`");
        }
        use crate::engine::permission::ActionClass;
        match self.class {
            ActionClass::Read | ActionClass::Edit => None,
            _ => Some("`press` is `tier: read` or `edit`: what must be asked of the person is no press"),
        }
    }
}

impl SkillToolDef {
    /// Why an `ends_later:` tool cannot be one, `None` when it can (or is
    /// none): there must be a command, and an agent to tell.
    pub(crate) fn ends_later_fault(&self) -> Option<&'static str> {
        self.ends_later.as_ref()?;
        if self.kind() != SkillToolKind::Shell {
            return Some("`ends_later` needs a `cmd`: nothing else starts work that goes on");
        }
        self.page_only.then_some("`ends_later` tells an agent, and no agent calls a `page_only` tool")
    }

    /// `env` is what the engine tells the command about where it runs — the
    /// session and how many turns the person has taken in it (see
    /// `Tools::tool_env`); a script reads it or ignores it. `reach`: whose
    /// use this is reaches the owning app ([`Self::execute_bound`]).
    pub fn execute(
        &self,
        args: &Value,
        workspace_root: &Path,
        env: &[(String, String)],
        reach: Option<&AppReach>,
    ) -> Result<ToolResult> {
        let kept = std::sync::atomic::AtomicBool::new(false);
        self.execute_bound(args, workspace_root, env, (&SessionParams::new(), &kept), reach)
    }

    /// [`Self::execute`] for a session bound to `session` values (the
    /// owning skill's session parameters): `{{session.<name>}}` takes the
    /// value, `''` when the session has none. A value its declaration now
    /// refuses fails the call — never rendered.
    ///
    /// The one place every command of an app runs — a model's call, the
    /// page's door, `AppTool`, a quest stamp, a notice, `sync.on-list`, a
    /// mission's `run-if` — so it runs only with `reach`, the app's data as
    /// the use's account reaches it (`account::data::reach_app`), and is
    /// told where that account's data is (`AppReach::apply_command_env`). A
    /// tool of no app (a mission's own check) takes none.
    ///
    /// `abandoned`: set once nobody waits for the call any more (a Stop, or
    /// a live talk that ended: `Tools::execute` runs it off the async
    /// threads and sets it when its call is dropped). Its command is then
    /// killed, as at its timeout.
    pub fn execute_bound(
        &self,
        args: &Value,
        workspace_root: &Path,
        env: &[(String, String)],
        (session, abandoned): (&SessionParams, &std::sync::atomic::AtomicBool),
        reach: Option<&AppReach>,
    ) -> Result<ToolResult> {
        self.reached_by(reach)?;
        let obj = args.as_object();

        // Validate required args.
        for (name, param) in &self.args {
            if param.required {
                let has_arg = obj.map(|o| o.contains_key(name)).unwrap_or(false);
                if !has_arg {
                    anyhow::bail!(
                        "{} call missing required argument '{}'. Description: {}. \
                         Retry with the argument populated.",
                        self.name,
                        name,
                        param.description.trim_end_matches('.'),
                    );
                }
                // For object/array types, also reject empty values — common
                // mistake where the model calls the tool as a "trigger" with
                // {} or []. Forcing a re-call with content is better than
                // silently emitting an empty update.
                if param.param_type == "object" || param.param_type == "array" {
                    if let Some(val) = obj.and_then(|o| o.get(name)) {
                        if is_effectively_empty(val) {
                            anyhow::bail!(
                                "{} call has empty '{}' (e.g. {} or {}). {}. Retry with the full payload.",
                                self.name,
                                name,
                                if param.param_type == "object" { "{}" } else { "[]" },
                                if param.param_type == "object" { "all-null fields" } else { "[{}]" },
                                param.description.trim_end_matches('.'),
                            );
                        }
                    }
                }
            }
        }

        // Data tool: no cmd → return args as JSON. The value is in the
        // content_block event (tool name + args), not the return value.
        if self.cmd.is_empty() {
            // Reject calls where every argument is missing or empty — the
            // tool is being used as a "trigger" with no payload, which the
            // consuming UI cannot render. Required-arg validation above
            // already covered this for required params; this covers
            // optional-only data tools like PageUpdate.
            let any_non_empty = self.args.keys().any(|name| {
                obj.and_then(|o| o.get(name))
                    .map(|v| !is_effectively_empty(v))
                    .unwrap_or(false)
            });
            if !any_non_empty {
                anyhow::bail!(
                    "{} call has no payload — provide at least one non-empty argument ({}). {}",
                    self.name,
                    self.args.keys().cloned().collect::<Vec<_>>().join(", "),
                    self.description.trim_end_matches('.'),
                );
            }
            info!("Skill data tool '{}': passthrough", self.name);
            return Ok(ToolResult::CommandOutput {
                exit_code: Some(0),
                stdout: "ok".to_string(),
                stderr: String::new(),
            });
        }

        let rendered = self.render_cmd(args, session)?;

        // A tool's arguments can be a person's own data (a phone's sync
        // payload: health samples, ledger rows). The log names the tool and
        // the command's size; at debug it shows the head of the command as
        // declared — the script and verb, never a value put into it.
        info!(
            "Skill tool '{}' runs ({} bytes of command)",
            self.name,
            rendered.len()
        );
        tracing::debug!("Skill tool '{}' command starts: {}", self.name, self.logged_head());

        // Execute via sh -c. Own the process group so a timeout kills the
        // whole pipeline, not just the shell.
        let timeout = Duration::from_millis(self.timeout_ms);
        let mut child = {
            let mut cmd = Command::new("sh");
            cmd.arg("-c")
                .arg(&rendered)
                .current_dir(workspace_root)
                .env("PATH", crate::util::shell_path())
                // Given for one call, never inherited (`app_work`).
                .env_remove(super::app_work::WORK_ENV)
                .envs(env.iter().map(|(k, v)| (k.as_str(), v.as_str())))
                .envs(crate::senses::tool_env(&self.senses))
                .env(crate::language::ENV_KEY, crate::language::effective())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            // Where the reach's account keeps the app's data
            // (`AppReach::apply_command_env`), and its save's facts.
            if let Some(reach) = reach {
                reach.apply_command_env(
                    &mut cmd,
                    self.skill_dir.as_deref(),
                    self.sync_dir.as_deref(),
                )?;
                cmd.envs(crate::account::cloud_save::state::tool_env(reach));
            }
            #[cfg(unix)]
            {
                use std::os::unix::process::CommandExt;
                cmd.process_group(0);
            }
            cmd.spawn()?
        };

        // Drain both pipes while we wait. The OS pipe buffer is ~64 KB: a
        // command that writes more than that blocks on the write until
        // someone reads, so a poll loop that only watches for exit would see
        // a working command as a timeout. What is read is kept up to the
        // cap as it comes, never the whole of a noisy command.
        let cap = self.max_output_bytes;
        let out = Kept::drain(child.stdout.take(), cap);
        let err = Kept::drain(child.stderr.take(), cap);

        // The timeout bounds the whole call: the shell's exit and the end of
        // both pipes, which a child left in the background can hold open.
        let start = Instant::now();
        let mut timed_out = false;
        let mut exited = false;
        loop {
            exited = exited || child.try_wait()?.is_some();
            if exited && Kept::ended(&out) && Kept::ended(&err) {
                break;
            }
            if abandoned.load(std::sync::atomic::Ordering::Relaxed) {
                crate::engine::tools::kill_process_group(&child);
                anyhow::bail!("{} was stopped before it finished", self.name);
            }
            if start.elapsed() >= timeout {
                timed_out = true;
                crate::engine::tools::kill_process_group(&child);
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }

        let status = child.wait()?;
        if timed_out {
            // The killed group closes the pipes; their readers end soon after.
            let settle = Instant::now();
            while !(Kept::ended(&out) && Kept::ended(&err))
                && settle.elapsed() < Duration::from_millis(500)
            {
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        let stdout = Kept::text(&out, cap);
        let mut stderr = Kept::text(&err, cap);
        if timed_out {
            if !stderr.is_empty() && !stderr.ends_with('\n') {
                stderr.push('\n');
            }
            stderr.push_str(&format!(
                "linggen: skill tool command timed out after {}ms\n",
                timeout.as_millis()
            ));
        }

        // A call the timeout ended has no exit of its own, whatever the
        // shell returned before its child was killed: it failed.
        Ok(ToolResult::CommandOutput {
            exit_code: if timed_out { None } else { status.code() },
            stdout,
            stderr,
        })
    }

    /// The head of the command as the debug log shows it: as declared, so
    /// the script and the verb, never a value an argument put into it.
    fn logged_head(&self) -> String {
        self.cmd.chars().take(160).collect()
    }

    /// The command as it runs: `$SKILL_DIR` expanded, then every `{{arg}}`
    /// and `{{session.<name>}}` in one pass — so a value that reads like a
    /// placeholder stays the value. A placeholder nothing declares stays
    /// literal.
    fn render_cmd(&self, args: &Value, session: &SessionParams) -> Result<String> {
        params::check(&self.session_params, &self.declared_session_values(session))
            .map_err(|e| anyhow::anyhow!("{} cannot run in this session: {e}", self.name))?;
        let mut template = self.cmd.clone();
        if let Some(skill_dir) = &self.skill_dir {
            template = template.replace("$SKILL_DIR", &skill_dir.to_string_lossy());
        }
        let obj = args.as_object();
        let mut failed = None;
        let rendered = params::render(&template, |token| {
            if let Some(name) = token.strip_prefix(params::PLACEHOLDER_PREFIX) {
                return self.fill_session(name, session);
            }
            let param = self.args.get(token)?;
            match fill_arg(param, obj.and_then(|o| o.get(token))) {
                Ok(text) => Some(text),
                Err(e) => {
                    failed.get_or_insert(e);
                    Some(String::new())
                }
            }
        });
        match failed {
            Some(e) => Err(e),
            None => Ok(rendered),
        }
    }

    /// The values this session holds that this tool's skill declares —
    /// only those are ever rendered, so only those are checked.
    fn declared_session_values(&self, session: &SessionParams) -> SessionParams {
        session
            .iter()
            .filter(|(k, _)| self.session_params.contains_key(*k))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    }

    /// One `{{session.<name>}}`: the session's value as one quoted word,
    /// `''` without one; `None` (left literal) for a name the skill doesn't
    /// declare.
    fn fill_session(&self, name: &str, session: &SessionParams) -> Option<String> {
        self.session_params.get(name)?;
        let value = session.get(name).map(String::as_str).unwrap_or("");
        Some(shell_escape_arg(value))
    }

    /// Convert this skill tool definition to an OpenAI-compatible tool schema.
    /// `{{name}}` placeholders in `cmd` that `args` doesn't declare. The
    /// engine never fills one — it reaches the script literally, and the
    /// model is never offered the arg — so the loader names each in the log.
    pub fn undeclared_placeholders(&self) -> Vec<String> {
        let mut found = Vec::new();
        let mut rest = self.cmd.as_str();
        while let Some(open) = rest.find("{{") {
            rest = &rest[open + 2..];
            let Some(close) = rest.find("}}") else { break };
            let name = &rest[..close];
            let ident =
                !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
            if ident && !self.args.contains_key(name) && !found.iter().any(|f| f == name) {
                found.push(name.to_string());
            }
            rest = &rest[close + 2..];
        }
        for name in params::names_in(&self.cmd) {
            if !self.session_params.contains_key(&name) {
                found.push(format!("{}{name}", params::PLACEHOLDER_PREFIX));
            }
        }
        found
    }

    pub fn to_oai_schema(&self) -> Value {
        let mut properties = serde_json::Map::new();
        let mut required = Vec::new();
        for (name, param) in &self.args {
            let mut prop = serde_json::Map::new();
            let argv = param.param_type == "argv";
            let json_type = if argv {
                "array"
            } else {
                param.param_type.as_str()
            };
            prop.insert("type".to_string(), Value::String(json_type.to_string()));
            if !param.description.is_empty() {
                prop.insert(
                    "description".to_string(),
                    Value::String(param.description.clone()),
                );
            }
            // OpenAI requires "items" for array types.
            if argv {
                prop.insert("items".to_string(), serde_json::json!({"type": "string"}));
            } else if param.param_type == "array" {
                let items = param
                    .items
                    .clone()
                    .unwrap_or_else(|| serde_json::json!({"type": "object"}));
                prop.insert("items".to_string(), items);
            }
            properties.insert(name.clone(), Value::Object(prop));
            if param.required {
                required.push(Value::String(name.clone()));
            }
        }
        serde_json::json!({
            "type": "function",
            "function": {
                "name": self.name,
                "description": self.described_to_agent(),
                "parameters": {
                    "type": "object",
                    "properties": properties,
                    "required": required
                }
            }
        })
    }

    pub fn to_schema_json(&self) -> Value {
        let mut args_map = serde_json::Map::new();
        for (name, param) in &self.args {
            let type_str = if param.required {
                param.param_type.clone()
            } else {
                format!("{}?", param.param_type)
            };
            args_map.insert(name.clone(), serde_json::json!(type_str));
        }

        let mut entry = serde_json::json!({
            "name": self.name,
            "args": args_map,
            "returns": self.returns.as_deref().unwrap_or("string"),
        });

        if !self.description.is_empty() {
            entry["notes"] = serde_json::json!(self.described_to_agent());
        }

        entry
    }
}

/// One of a child's pipes as it is read: its first `cap` bytes, the last
/// `cap` bytes after those, and how many came in all — enough for the
/// head-and-tail cap the model is shown (`tools::cap_stream`), and never
/// more, however much the command writes.
#[derive(Default)]
struct Kept {
    head: Vec<u8>,
    tail: std::collections::VecDeque<u8>,
    total: usize,
    ended: bool,
}

type Shared = std::sync::Arc<std::sync::Mutex<Kept>>;

impl Kept {
    /// Read `stream` to its end on a thread of its own, so the child is
    /// never blocked writing; what is kept is shared as it comes.
    fn drain<R: std::io::Read + Send + 'static>(stream: Option<R>, cap: usize) -> Shared {
        let kept = Shared::default();
        let filling = kept.clone();
        std::thread::spawn(move || {
            let mut buf = [0u8; 8192];
            if let Some(mut stream) = stream {
                loop {
                    match stream.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => lock(&filling).take_in(&buf[..n], cap),
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(_) => break,
                    }
                }
            }
            lock(&filling).ended = true;
        });
        kept
    }

    fn take_in(&mut self, bytes: &[u8], cap: usize) {
        self.total += bytes.len();
        let room = cap.saturating_sub(self.head.len()).min(bytes.len());
        self.head.extend_from_slice(&bytes[..room]);
        self.tail.extend(&bytes[room..]);
        let over = self.tail.len().saturating_sub(cap);
        self.tail.drain(..over);
    }

    fn ended(kept: &Shared) -> bool {
        lock(kept).ended
    }

    /// What was read, capped as `tools::cap_stream` caps it.
    fn text(kept: &Shared, cap: usize) -> String {
        let kept = lock(kept);
        let tail: Vec<u8> = kept.tail.iter().copied().collect();
        if kept.total == kept.head.len() + tail.len() {
            // Nothing was dropped: head and tail are the whole output.
            let whole = [kept.head.as_slice(), &tail].concat();
            return crate::engine::tools::cap_stream(&String::from_utf8_lossy(&whole), cap);
        }
        let head = String::from_utf8_lossy(&kept.head);
        crate::engine::tools::cap_parts(&head, &String::from_utf8_lossy(&tail), kept.total, cap)
    }
}

fn lock(kept: &Shared) -> std::sync::MutexGuard<'_, Kept> {
    kept.lock().unwrap_or_else(|e| e.into_inner())
}

/// What stands in for one `{{placeholder}}`: the given value, else the
/// declared `default`, else an empty quoted word (`''`) — so a missing or
/// null argument keeps its position and later positional args never shift.
/// An `argv` parameter with nothing to fill is zero words.
fn fill_arg(param: &SkillParamDef, given: Option<&Value>) -> Result<String> {
    let value = given
        .filter(|v| !v.is_null())
        .or(param.default.as_ref().filter(|v| !v.is_null()));
    if let Some(val) = value {
        return render_arg(param, val);
    }
    if param.param_type == "argv" {
        return Ok(String::new());
    }
    Ok(shell_escape_arg(""))
}

/// One argument as it stands in the command. An `argv` parameter is a list
/// of words, each its own shell word (`--id=x --n=2`); anything else is one.
fn render_arg(param: &SkillParamDef, val: &Value) -> Result<String> {
    if param.param_type != "argv" {
        return Ok(shell_escape_arg(&scalar_text(val)));
    }
    let words = match val {
        Value::Array(items) => items,
        Value::Null => return Ok(String::new()),
        _ => anyhow::bail!("an argv argument is a list of words"),
    };
    if words.iter().any(|w| w.is_array() || w.is_object()) {
        anyhow::bail!("an argv argument holds only words");
    }
    Ok(words
        .iter()
        .map(|w| shell_escape_arg(&scalar_text(w)))
        .collect::<Vec<_>>()
        .join(" "))
}

fn scalar_text(val: &Value) -> String {
    match val {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

pub(crate) fn shell_escape_arg(s: &str) -> String {
    if s.contains('\'') {
        format!("'{}'", s.replace('\'', "'\\''"))
    } else {
        format!("'{}'", s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_escape_simple() {
        assert_eq!(shell_escape_arg("hello"), "'hello'");
    }

    #[test]
    fn shell_escape_with_single_quote() {
        assert_eq!(shell_escape_arg("it's"), "'it'\\''s'");
    }

    #[test]
    fn effectively_empty_catches_gpt55_patterns() {
        use serde_json::json;
        // Trivially empty
        assert!(is_effectively_empty(&json!(null)));
        assert!(is_effectively_empty(&json!("")));
        assert!(is_effectively_empty(&json!({})));
        assert!(is_effectively_empty(&json!([])));
        // gpt-5.5 over-fill patterns
        assert!(is_effectively_empty(&json!([{}])));
        assert!(is_effectively_empty(&json!([{}, {}])));
        assert!(is_effectively_empty(
            &json!({"top_bar": null, "body": null})
        ));
        assert!(is_effectively_empty(&json!({"a": {"b": null}})));
        assert!(is_effectively_empty(&json!([{"a": null}, {}])));
        // Concrete content — not empty
        assert!(!is_effectively_empty(&json!("hello")));
        assert!(!is_effectively_empty(&json!(42)));
        assert!(!is_effectively_empty(&json!(true)));
        assert!(!is_effectively_empty(&json!({"key": "val"})));
        assert!(!is_effectively_empty(&json!([{"match": "x"}])));
        assert!(!is_effectively_empty(&json!([{}, {"real": 1}])));
    }

    fn shell_tool(cmd: &str, max_output_bytes: usize) -> SkillToolDef {
        SkillToolDef { cmd: cmd.to_string(), max_output_bytes, ..SkillToolDef::named("spill", "Spills a lot") }
    }

    /// An app's command runs only with a reach of that app (whose use it is,
    /// asked of `account::data::reach_app`); without one, or with another
    /// app's, it is refused `not_your_app` before anything runs. A command of
    /// no app takes none.
    #[test]
    fn an_apps_command_runs_only_with_a_reach_of_that_app() {
        let dir = tempfile::tempdir().unwrap();
        let mark = dir.path().join("ran");
        let mut tool = shell_tool(&format!("touch '{}'", mark.display()), 1024);
        tool.skill_name = Some("ledger".into());
        let other = AppReach::for_test("diary");
        for reach in [None, Some(&other)] {
            let err = tool.execute(&serde_json::json!({}), Path::new("."), &[], reach).unwrap_err();
            assert!(err.to_string().starts_with("not_your_app: ledger"), "{err}");
            assert!(!mark.exists(), "nothing ran");
        }
        let ledger = AppReach::for_test("ledger");
        tool.execute(&serde_json::json!({}), Path::new("."), &[], Some(&ledger)).unwrap();
        assert!(mark.exists());
        tool.skill_name = None;
        assert!(tool.execute(&serde_json::json!({}), Path::new("."), &[], Some(&ledger)).is_err());
    }

    /// An app's command is told where its account's data is: the home
    /// account's existing places, another account's own root; the sync
    /// folder only for an app that declares one.
    #[test]
    fn an_apps_command_is_told_its_accounts_folders() {
        use crate::account::data::{APP_DATA_ENV, QUESTS_DIR_ENV, SYNC_DIR_ENV};
        let dir = tempfile::tempdir().unwrap();
        let skill_dir = dir.path().join("skills/ledger");
        let root = dir.path().join("accounts/u-b/apps/ledger");
        let mut tool = shell_tool(
            &format!("printf '%s|%s|%s' \"${APP_DATA_ENV}\" \"${QUESTS_DIR_ENV}\" \"${{{SYNC_DIR_ENV}-none}}\""),
            4096,
        );
        tool.skill_name = Some("ledger".into());
        tool.skill_dir = Some(skill_dir.clone());
        let told = |tool: &SkillToolDef, reach: &AppReach| {
            let ToolResult::CommandOutput { stdout, .. } =
                tool.execute(&serde_json::json!({}), dir.path(), &[], Some(reach)).unwrap()
            else {
                panic!("expected CommandOutput");
            };
            stdout
        };
        let home = AppReach::for_test("ledger");
        let own = AppReach::for_test_own("ledger", root.clone());
        let quests = crate::account::data::existing_place(crate::account::data::Store::Quests)
            .dir()
            .to_path_buf();
        let shown = |p: &Path| p.to_string_lossy().to_string();
        assert_eq!(
            told(&tool, &home),
            format!("{}|{}|none", shown(&skill_dir.join("data")), shown(&quests))
        );
        let own_quests = dir.path().join("accounts/u-b/quests");
        assert_eq!(
            told(&tool, &own),
            format!("{}|{}|none", shown(&root.join("data")), shown(&own_quests))
        );
        let music = dir.path().join("Music");
        tool.sync_dir = Some(music.to_string_lossy().to_string());
        assert!(told(&tool, &home).ends_with(&format!("|{}", shown(&music))));
        assert!(told(&tool, &own).ends_with(&format!("|{}", shown(&root.join("sync")))));
        assert!(!skill_dir.exists(), "nothing is made in the home account's places");
    }

    #[test]
    fn a_spilling_shell_tool_comes_back_capped() {
        let tool = shell_tool("head -c 200000 /dev/zero | tr '\\0' 'x'", 64 * 1024);
        let result = tool
            .execute(&serde_json::json!({}), Path::new("."), &[], None)
            .expect("tool runs");
        let ToolResult::CommandOutput { stdout, .. } = result else {
            panic!("expected CommandOutput");
        };
        assert!(
            stdout.len() < 66 * 1024,
            "200 KB of stdout capped to {} bytes",
            stdout.len()
        );
        assert!(stdout.contains("bytes omitted"), "the model is told");
        assert!(stdout.contains("output was 200000 bytes"));
    }

    #[test]
    fn a_skill_can_declare_its_own_budget() {
        let tool = shell_tool("head -c 200000 /dev/zero | tr '\\0' 'x'", 4096);
        let result = tool
            .execute(&serde_json::json!({}), Path::new("."), &[], None)
            .expect("tool runs");
        let ToolResult::CommandOutput { stdout, .. } = result else {
            panic!("expected CommandOutput");
        };
        assert!(
            stdout.len() < 5 * 1024,
            "declared budget wins: {}",
            stdout.len()
        );
    }

    #[test]
    fn a_timeout_kills_the_pipeline_and_says_so() {
        let mut tool = shell_tool("sleep 30 | cat", 64 * 1024);
        tool.timeout_ms = 300;
        let start = Instant::now();
        let result = tool
            .execute(&serde_json::json!({}), Path::new("."), &[], None)
            .expect("tool returns");
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "returned in {:?}, not after the sleep",
            start.elapsed()
        );
        let ToolResult::CommandOutput { stderr, .. } = result else {
            panic!("expected CommandOutput");
        };
        assert!(
            stderr.contains("timed out after 300ms"),
            "stderr: {}",
            stderr
        );
    }

    /// A child left running in the background with the output pipe open
    /// does not hold the call past its timeout; what was written is kept.
    #[test]
    fn the_timeout_bounds_a_call_whose_child_keeps_the_pipe() {
        let mut tool = shell_tool("echo started; sleep 30 &", 64 * 1024);
        tool.timeout_ms = 300;
        let start = Instant::now();
        let result = tool
            .execute(&serde_json::json!({}), Path::new("."), &[], None)
            .expect("tool returns");
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "returned in {:?}, not after the background sleep",
            start.elapsed()
        );
        let ToolResult::CommandOutput { stdout, stderr, exit_code } = result else {
            unreachable!()
        };
        assert_eq!(stdout, "started\n");
        assert!(stderr.contains("timed out after 300ms"), "stderr: {stderr}");
        assert_eq!(exit_code, None, "a timed-out call has no clean exit");
    }

    /// A noisy command is kept only up to its cap while it is read: the
    /// head and the tail, and the size it came to.
    #[test]
    fn output_is_kept_up_to_the_cap_while_it_is_read() {
        let mut kept = Kept::default();
        let chunk = [b'x'; 8192];
        for _ in 0..128 {
            kept.take_in(&chunk, 1024);
        }
        assert_eq!((kept.head.len(), kept.tail.len(), kept.total), (1024, 1024, 128 * 8192));
        let text = Kept::text(&std::sync::Arc::new(std::sync::Mutex::new(kept)), 1024);
        assert!(text.contains("output was 1048576 bytes, capped at 1024"), "{text}");
        let mut small = Kept::default();
        small.take_in(b"all of it", 1024);
        assert_eq!(Kept::text(&std::sync::Arc::new(std::sync::Mutex::new(small)), 1024), "all of it");
    }

    #[test]
    fn an_argv_argument_is_one_shell_word_per_item() {
        let mut tool = shell_tool("printf '%s|' {{verb}} {{flags}}", 64 * 1024);
        for (name, kind) in [("verb", "string"), ("flags", "argv")] {
            tool.args.insert(
                name.to_string(),
                SkillParamDef {
                    param_type: kind.to_string(),
                    required: false,
                    default: None,
                    description: String::new(),
                    items: None,
                },
            );
        }
        let args =
            serde_json::json!({ "verb": "look", "flags": ["--said=it's; rm -rf /", "--n=2", 3] });
        let ToolResult::CommandOutput { stdout, .. } =
            tool.execute(&args, Path::new("."), &[], None).expect("tool runs")
        else {
            panic!("expected CommandOutput");
        };
        assert_eq!(stdout, "look|--said=it's; rm -rf /|--n=2|3|");
        let nested = serde_json::json!({ "verb": "look", "flags": [["x"]] });
        assert!(tool.execute(&nested, Path::new("."), &[], None).is_err());
    }

    #[test]
    fn every_skill_command_is_told_the_linggen_language() {
        // No session, no env passed — a mission's or a page's run alike.
        let tool = shell_tool("printf %s \"$LINGGEN_LANGUAGE\"", 1024);
        let before = crate::language::effective();
        let out = stdout_of(&tool, serde_json::json!({}));
        let after = crate::language::effective();
        assert!(!out.is_empty());
        assert!(out == before || out == after, "{out:?}");
    }

    fn positional_tool(defaults: &[(&str, Option<Value>)]) -> SkillToolDef {
        let mut tool = shell_tool("printf '<%s>' {{a}} {{b}} {{c}}", 64 * 1024);
        for (name, default) in defaults {
            tool.args.insert(
                name.to_string(),
                SkillParamDef {
                    param_type: "string".to_string(),
                    required: false,
                    default: default.clone(),
                    description: String::new(),
                    items: None,
                },
            );
        }
        tool
    }

    fn stdout_of(tool: &SkillToolDef, args: Value) -> String {
        let ToolResult::CommandOutput { stdout, .. } =
            tool.execute(&args, Path::new("."), &[], None).expect("tool runs")
        else {
            panic!("expected CommandOutput");
        };
        stdout
    }

    /// What the debug log says of a run: the command as declared, never the
    /// values put into it.
    #[test]
    fn the_debug_log_shows_the_command_as_declared() {
        let tool = positional_tool(&[("a", None), ("b", None), ("c", None)]);
        let args = serde_json::json!({ "a": "PRIVATE-HEART-RATE" });
        let rendered = tool.render_cmd(&args, &SessionParams::new()).unwrap();
        assert!(rendered.contains("PRIVATE-HEART-RATE"));
        assert_eq!(tool.logged_head(), "printf '<%s>' {{a}} {{b}} {{c}}");
    }

    #[test]
    fn a_missing_optional_arg_keeps_its_position() {
        let tool = positional_tool(&[("a", None), ("b", None), ("c", None)]);
        let out = stdout_of(&tool, serde_json::json!({ "b": 2 }));
        assert_eq!(out, "<><2><>");
        let out = stdout_of(&tool, serde_json::json!({ "a": null, "c": "z" }));
        assert_eq!(out, "<><><z>");
    }

    #[test]
    fn a_missing_arg_takes_its_declared_default() {
        let tool = positional_tool(&[
            ("a", None),
            ("b", Some(serde_json::json!(100))),
            ("c", Some(serde_json::json!("mac"))),
        ]);
        assert_eq!(stdout_of(&tool, serde_json::json!({})), "<><100><mac>");
        let given = serde_json::json!({ "b": 5, "c": "phone" });
        assert_eq!(stdout_of(&tool, given), "<><5><phone>");
    }

    #[test]
    fn an_empty_string_stays_one_arg() {
        let tool = positional_tool(&[("a", None), ("b", None), ("c", None)]);
        let out = stdout_of(&tool, serde_json::json!({ "a": "", "b": "", "c": 0 }));
        assert_eq!(out, "<><><0>");
    }

    #[test]
    fn values_with_spaces_and_quotes_stay_one_word() {
        let tool = positional_tool(&[("a", None), ("b", None), ("c", None)]);
        let args = serde_json::json!({ "a": "two words", "b": "it's \"q\" $HOME; ls", "c": 1 });
        assert_eq!(
            stdout_of(&tool, args),
            "<two words><it's \"q\" $HOME; ls><1>"
        );
    }

    #[test]
    fn an_undeclared_placeholder_is_named() {
        let tool = positional_tool(&[("a", None)]);
        assert_eq!(tool.undeclared_placeholders(), vec!["b", "c"]);
        let quiet = shell_tool("jq '{{ .x }}' {{}}", 1024);
        assert!(quiet.undeclared_placeholders().is_empty());
    }

    fn save_tool() -> SkillToolDef {
        let mut tool = shell_tool("printf '<%s>' --save={{session.save}} {{a}}", 64 * 1024);
        tool.args.insert(
            "a".to_string(),
            SkillParamDef {
                param_type: "string".to_string(),
                required: false,
                default: None,
                description: String::new(),
                items: None,
            },
        );
        tool.session_params.insert(
            "save".to_string(),
            SessionParamDef {
                pattern: Some("[a-z0-9][a-z0-9_-]{0,31}".to_string()),
                description: String::new(),
            },
        );
        tool
    }

    fn bound_stdout(tool: &SkillToolDef, args: Value, session: &SessionParams) -> Result<String> {
        match tool.execute_bound(&args, Path::new("."), &[], (session, &std::sync::atomic::AtomicBool::new(false)), None)? {
            ToolResult::CommandOutput { stdout, .. } => Ok(stdout),
            _ => panic!("expected CommandOutput"),
        }
    }

    fn bound(save: &str) -> SessionParams {
        SessionParams::from([("save".to_string(), save.to_string())])
    }

    #[test]
    fn a_session_param_fills_its_placeholder_as_one_word() {
        let tool = save_tool();
        let out = bound_stdout(&tool, serde_json::json!({ "a": "x" }), &bound("lx-gu3")).unwrap();
        assert_eq!(out, "<--save=lx-gu3><x>");
    }

    #[test]
    fn no_session_value_renders_as_before() {
        let tool = save_tool();
        let none = SessionParams::new();
        let out = bound_stdout(&tool, serde_json::json!({ "a": "x" }), &none).unwrap();
        assert_eq!(
            out, "<--save=><x>",
            "an empty quoted word, like a missing arg"
        );
        assert_eq!(stdout_of(&tool, serde_json::json!({ "a": "x" })), out);
        // A plain tool with no session param is untouched by a bound session.
        let plain = positional_tool(&[("a", None), ("b", None), ("c", None)]);
        let out = bound_stdout(&plain, serde_json::json!({ "b": 2 }), &bound("lx")).unwrap();
        assert_eq!(out, "<><2><>");
    }

    #[test]
    fn a_refused_session_value_never_runs() {
        let tool = save_tool();
        for bad in ["x'; touch /tmp/pwned; '", "-rf", "../main", ""] {
            let err = bound_stdout(&tool, serde_json::json!({}), &bound(bad)).unwrap_err();
            assert!(
                err.to_string().contains("session param 'save'"),
                "{bad:?}: {err}"
            );
        }
    }

    #[test]
    fn an_arg_that_reads_like_a_placeholder_stays_the_arg() {
        let tool = save_tool();
        let args = serde_json::json!({ "a": "{{session.save}}" });
        let out = bound_stdout(&tool, args, &bound("lx")).unwrap();
        assert_eq!(out, "<--save=lx><{{session.save}}>");
    }

    #[test]
    fn a_session_placeholder_the_skill_does_not_declare_is_named() {
        let mut tool = save_tool();
        tool.cmd.push_str(" {{session.world}}");
        assert_eq!(tool.undeclared_placeholders(), vec!["session.world"]);
        // Left literal, and a value for it is ignored — only declared names render.
        let session = SessionParams::from([("world".to_string(), "w".to_string())]);
        let out = bound_stdout(&tool, serde_json::json!({}), &session).unwrap();
        assert!(out.contains("{{session.world}}"), "{out}");
    }

    #[test]
    fn to_schema_json_includes_all_fields() {
        let tool = SkillToolDef {
            cmd: "echo {{query}}".to_string(),
            args: BTreeMap::from([(
                "query".to_string(),
                SkillParamDef {
                    param_type: "string".to_string(),
                    required: true,
                    default: None,
                    description: "Search query".to_string(),
                    items: None,
                },
            )]),
            returns: Some("stdout text".to_string()),
            ..SkillToolDef::named("test_tool", "A test tool")
        };

        let schema = tool.to_schema_json();
        assert_eq!(schema["name"], "test_tool");
        assert_eq!(schema["args"]["query"], "string");
        assert_eq!(schema["returns"], "stdout text");
        assert_eq!(schema["notes"], "A test tool");
    }
}
