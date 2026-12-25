use super::{AskUserBridge, ToolResult, Tools};
use crate::engine::agent::AgentManager;
use crate::engine::skill::launch::{launched, page_url, Shown};
use crate::engine::skill::{AppConfig, Skill};
use anyhow::Result;
use serde::Deserialize;
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Debug, Deserialize)]
pub(crate) struct TaskArgs {
    pub(crate) target_agent_id: String,
    pub(crate) task: String,
    /// Run it beside the chat: the call returns at once, the end comes as a
    /// turn of its own (doc/background-tasks-spec.md).
    #[serde(default)]
    pub(crate) run_in_background: bool,
    /// The model the helper runs on; none: its agent's own, else the
    /// parent's (`AgentEngine::run_as_child`).
    #[serde(default)]
    pub(crate) model: Option<String>,
}

#[cfg(test)]
mod task_tests {
    use super::*;

    #[test]
    fn inherited_snapshot_replaces_defaults_preserves_overrides_and_cannot_escalate() {
        use crate::engine::permission::{check_permission, PathMode, PermissionCheckResult, PermissionMode, SessionPermissions};
        use std::path::Path;

        let cwd = Path::new(env!("CARGO_MANIFEST_DIR"));
        let private = cwd.join("private");
        for modes in [
            vec![
                PathMode { path: "*".into(), mode: PermissionMode::Admin, declared: false },
                PathMode { path: private.to_string_lossy().into_owned(), mode: PermissionMode::Read, declared: false },
            ],
            vec![
                PathMode { path: private.to_string_lossy().into_owned(), mode: PermissionMode::Read, declared: false },
                PathMode { path: "*".into(), mode: PermissionMode::Admin, declared: false },
            ],
        ] {
            let mut child = SessionPermissions::default();
            child.set_path_mode(&private.to_string_lossy(), PermissionMode::Admin);
            inherit_permissions(&mut child, &modes, false);
            assert!(!child.interactive);
            assert!(matches!(check_permission("Write", None, Some(private.join("x").to_str().unwrap()), cwd, &child, None), PermissionCheckResult::NeedsPrompt(_)));
            assert!(matches!(check_permission("Read", None, Some(private.join("x").to_str().unwrap()), cwd, &child, None), PermissionCheckResult::Allowed));
            let mut grandchild = SessionPermissions::default();
            inherit_permissions(&mut grandchild, &child.path_modes, child.interactive);
            assert!(!grandchild.interactive);
            assert!(matches!(check_permission("Write", None, Some(private.join("x").to_str().unwrap()), cwd, &grandchild, None), PermissionCheckResult::NeedsPrompt(_)));
        }
        let mut child = SessionPermissions::default();
        child.set_path_mode("*", PermissionMode::Admin);
        inherit_permissions(&mut child, &[], true);
        assert!(child.path_modes.is_empty());
        assert!(child.interactive, "a subagent of a person's session may ask");
        assert!(matches!(check_permission("Read", None, Some(cwd.join("x").to_str().unwrap()), cwd, &child, None), PermissionCheckResult::NeedsPrompt(_)));
    }

    #[tokio::test]
    async fn background_without_session_fails_before_spawning() {
        let tools = Tools::new(std::env::temp_dir()).unwrap();
        let args = TaskArgs {
            target_agent_id: "ling".into(),
            task: "test".into(),
            run_in_background: true,
            model: None,
        };
        let error = tools.validate_delegation(&args).err().unwrap().to_string();
        assert!(error.contains("run_in_background needs a session"), "{error}");
    }
}

#[derive(Debug, Deserialize)]
pub(super) struct WebSearchArgs {
    #[serde(alias = "q")]
    pub(super) query: String,
    pub(super) max_results: Option<usize>,
}

#[derive(Debug, Deserialize)]
pub(super) struct WebFetchArgs {
    pub(super) url: String,
    pub(super) max_bytes: Option<usize>,
}

#[derive(Debug, Deserialize)]
pub(super) struct SkillArgs {
    #[serde(alias = "name")]
    pub(super) skill: String,
    pub(super) args: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(super) struct RunAppArgs {
    #[serde(alias = "name")]
    pub(super) skill: String,
    pub(super) args: Option<String>,
}

impl Tools {
    /// Validate delegation policy/depth/target without executing.
    /// Returns the manager and caller agent id on success.
    pub(crate) fn validate_delegation(
        &self,
        args: &TaskArgs,
    ) -> Result<(Arc<AgentManager>, String)> {
        if args.run_in_background && self.session_id.as_deref().is_none_or(str::is_empty) {
            anyhow::bail!("run_in_background needs a session; run it in the foreground instead");
        }
        let manager = self
            .manager
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("Delegation requires AgentManager context"))?;
        let caller_id = self
            .agent_id
            .clone()
            .ok_or_else(|| anyhow::anyhow!("Delegation requires caller agent id"))?;

        if self.delegation_depth >= self.max_delegation_depth {
            anyhow::bail!(
                "Delegation denied: max delegation depth ({}) reached",
                self.max_delegation_depth
            );
        }

        Ok((manager.clone(), caller_id))
    }

    /// Bring `skill`'s app up on this Mac's surfaces, for this session.
    /// False when no surface can be told: a run with no page above it.
    pub(super) fn send_launch(&self, skill: &Skill, app: &AppConfig, url: String, shown: Option<&Shown>) -> bool {
        self.ask_user_bridge.as_ref().is_some_and(|bridge| {
            bridge.events_tx.send(launched(skill, app, url, bridge.session_id.clone(), shown)).is_ok()
        })
    }

    /// Open the page of `skill`'s app and tell Ling what came of it: open
    /// only when a window said so, never because it was asked for.
    async fn open_page(&self, skill: &Skill, app: &AppConfig, url: String) -> ToolResult {
        let shown = Shown::new();
        let sent = self.send_launch(skill, app, url.clone(), Some(&shown));
        ToolResult::Success(match sent && shown.came_up().await {
            true => format!("The page of '{}' is open in front of them ({url}).", skill.name),
            false => format!(
                "not done: no Linggen window has shown the page of '{}'. Do not say it is open: \
                 tell them it did not come up, and that they can open it themselves from its tab or its card.",
                skill.name
            ),
        })
    }

    pub(super) async fn run_app(&self, args: RunAppArgs) -> Result<ToolResult> {
        let manager = self
            .manager
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("RunApp requires AgentManager context"))?;

        let skill = manager.skills.get_skill(&args.skill).await;

        match skill {
            Some(skill) => {
                let reach = self.model_may_start(&skill).await?;
                let app = skill.app.as_ref().ok_or_else(|| {
                    anyhow::anyhow!(
                        "Skill '{}' does not have an app configuration. Only skills with 'app.launcher' can be run as apps.",
                        args.skill
                    )
                })?;

                match app.launcher.as_str() {
                    "web" => Ok(self.open_page(&skill, app, page_url(&skill, app)).await),
                    "url" => Ok(self.open_page(&skill, app, app.entry.clone()).await),
                    "bash" => {
                        // Execute the entry script in the skill directory.
                        let skill_dir = skill.skill_dir.as_ref().ok_or_else(|| {
                            anyhow::anyhow!("Skill '{}' has no directory path", args.skill)
                        })?;
                        let script = skill_dir.join(&app.entry);
                        if !script.exists() {
                            anyhow::bail!("App script not found: {}", script.display());
                        }
                        // It runs as Bash does (`run_command`): off the
                        // runtime's workers, in the session's folder, under
                        // the foreground limit, killed when the call is
                        // dropped.
                        let quote = crate::engine::skill_tool::shell_escape_arg;
                        let mut cmd = format!("sh {}", quote(&script.to_string_lossy()));
                        for arg in args.args.iter().flat_map(|a| a.split_whitespace()) {
                            cmd.push(' ');
                            cmd.push_str(&quote(arg));
                        }
                        self.run_command(super::search_exec::RunCommandArgs {
                            cmd,
                            timeout_ms: None,
                            run_in_background: false,
                            cancel_flag: None,
                            app: Some(super::search_exec::AppCommand {
                                reach,
                                skill_dir: skill.skill_dir.clone(),
                                sync: skill.sync.as_ref().map(|s| s.dir.clone()),
                            }),
                        })
                        .await
                    }
                    other => {
                        anyhow::bail!(
                            "Unknown app launcher type '{}'. Supported: web, bash, url.",
                            other
                        )
                    }
                }
            }
            None => {
                anyhow::bail!("Skill '{}' not found.", args.skill)
            }
        }
    }

    /// Whether the model may start `skill` — by Skill or by RunApp alike:
    /// never a skill this run's account does not reach (`Tools::reach_app`),
    /// a user-only skill, nor one that keeps a session of its own out of the
    /// day's. Its answer is the reach a `bash` app's entry runs with.
    async fn model_may_start(
        &self,
        skill: &crate::engine::skill::Skill,
    ) -> Result<crate::account::data::AppReach> {
        let Some(reach) = self.reach_app(&skill.name) else {
            anyhow::bail!("{}", crate::account::data::not_your_app(&skill.name));
        };
        if skill.disable_model_invocation {
            anyhow::bail!(
                "Skill '{}' is user-only (disable_model_invocation). It can only be invoked by the user via /{}.",
                skill.name, skill.name
            );
        }
        Ok(reach)
    }

    pub(super) async fn invoke_skill(&self, args: SkillArgs) -> Result<ToolResult> {
        let manager = self
            .manager
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("Skill tool requires AgentManager context"))?;

        let skill = manager.skills.get_skill(&args.skill).await;

        match skill {
            Some(skill) => {
                self.model_may_start(&skill).await?;
                // Replace $SKILL_DIR in content so the model sees the actual path.
                let resolved_content = if let Some(ref dir) = skill.skill_dir {
                    skill.content.replace("$SKILL_DIR", &dir.to_string_lossy())
                } else {
                    skill.content.clone()
                };
                let mut content = format!(
                    "<skill-name>{}</skill-name>\n\n{}\n\n{}",
                    skill.name, skill.description, resolved_content
                );
                if let Some(ref extra_args) = args.args {
                    content.push_str(&format!("\n\nSkill arguments: {}", extra_args));
                }
                // NOTE: tool registration + active_skill mutation happens
                // at the engine's tool-dispatch layer, AFTER this result
                // is returned. See `engine/tool_exec.rs` post-`Skill`
                // hook: it calls `engine.activate_skill(_,
                // ActivationMode::ToolInvocation)` so the skill's tool
                // defs land in `engine.tools.skill_tools` for the next
                // turn. This method runs inside the `Tools` struct,
                // which has no engine back-reference — the dispatch
                // layer is the right home for engine state mutation.
                Ok(ToolResult::Success(content))
            }
            None => {
                let available = manager.skills.list_skills().await;
                let names: Vec<String> = available
                    .iter()
                    .filter(|s| !s.disable_model_invocation)
                    .map(|s| s.name.clone())
                    .collect();
                anyhow::bail!(
                    "Skill '{}' not found. Available skills: [{}]",
                    args.skill,
                    names.join(", ")
                );
            }
        }
    }
}

/// A delegated run starts with exactly the parent's path grants at dispatch
/// time. Beyond them it asks the person, as a Claude Code subagent's
/// permission prompt reaches the main view — only when the parent could ask:
/// with no one attached (a mission, a proxy consumer) a prompt would hang.
fn inherit_permissions(
    permissions: &mut crate::engine::permission::SessionPermissions,
    parent_path_modes: &[crate::engine::permission::PathMode],
    parent_interactive: bool,
) {
    permissions.path_modes = parent_path_modes.to_vec();
    permissions.interactive = parent_interactive;
}

#[derive(Debug)]
pub(crate) struct DelegationCancelled;

impl std::fmt::Display for DelegationCancelled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Subagent cancelled")
    }
}

impl std::error::Error for DelegationCancelled {}

/// One checked `Task` call: what the child is asked, and what it takes over
/// from the turn that asks.
pub(crate) struct Delegation {
    pub manager: Arc<AgentManager>,
    pub ws_root: PathBuf,
    pub caller_id: String,
    /// The model the parent's turn runs on now, and the one the call named.
    pub model: crate::engine::model_choice::ChildModel,
    pub target_agent_id: String,
    pub task: String,
    pub parent_run_id: Option<String>,
    /// How deep the parent stands, and how deep a run may.
    pub depth: usize,
    pub max_depth: usize,
    pub ask_user_bridge: Option<Arc<AskUserBridge>>,
    pub session_id: Option<String>,
    pub place: Option<crate::engine::turn_place::TurnPlace>,
    pub policy: Option<crate::engine::session_policy::SessionPolicy>,
    pub allowed_tools: Option<std::collections::HashSet<String>>,
    pub path_modes: Vec<crate::engine::permission::PathMode>,
    pub interactive: bool,
    pub work: Option<crate::engine::session_spec::Work>,
    pub ceiling: Option<crate::engine::permission::PermissionMode>,
    pub read_origin: crate::engine::permission::ReadOrigin,
    pub beside_app: Option<Vec<PathBuf>>,
    pub live_authority: Option<crate::engine::session_policy::AuthorityCheck>,
    /// It runs beside the chat; the call returns at once.
    pub background: bool,
}

/// Execute a single delegation on a fresh, ephemeral engine, which is dropped
/// when the run ends. `started` is told the run's id once it has one.
pub(crate) async fn run_delegation(
    delegation: Delegation,
    started: tokio::sync::oneshot::Sender<String>,
) -> Result<ToolResult> {
    let Delegation {
        manager,
        ws_root,
        caller_id,
        model,
        target_agent_id,
        task,
        parent_run_id,
        depth,
        max_depth,
        ask_user_bridge,
        session_id,
        place,
        policy,
        allowed_tools,
        path_modes,
        interactive,
        work,
        ceiling,
        read_origin,
        beside_app,
        live_authority,
        background,
    } = delegation;
    let run_id = manager
        .begin_delegated_run(
            &ws_root,
            session_id.as_deref(),
            &target_agent_id,
            parent_run_id.clone(),
            Some(format!("delegated by {}", caller_id)),
            background,
        )
        .await?;
    let _life = manager.run_life(&run_id);
    let _ = started.send(run_id.clone());

    manager
        .send_event(
            crate::engine::agent::AgentEvent::Message {
                from: caller_id.clone(),
                to: target_agent_id.clone(),
                content: format!("Delegated task: {}", task),
                // This synthetic "delegated" message comes from the caller
                // (depth-0 in the typical path), so it routes to main chat
                // as before. Subagent-originated terminal messages are the
                // ones that needed routing — they come from context.rs.
                run_id: None,
                parent_id: None,
            },
            session_id.clone(),
        )
        .await;

    manager
        .send_event(
            crate::engine::agent::AgentEvent::SubagentSpawned {
                parent_id: caller_id.clone(),
                subagent_id: target_agent_id.clone(),
                task: task.clone(),
                subagent_run_id: Some(run_id.clone()),
                parent_run_id: parent_run_id.clone(),
            },
            session_id.clone(),
        )
        .await;

    let engine_result = manager
        .spawn_delegation_engine(&ws_root, &target_agent_id)
        .await;
    let mut engine = match engine_result {
        Ok(e) => e,
        Err(err) => {
            let status = manager
                .finish_agent_run(
                    &run_id,
                    crate::engine::agent::AgentRunStatus::Failed,
                    Some(err.to_string()),
                )
                .await?;
            if status == crate::engine::agent::AgentRunStatus::Cancelled {
                return Err(DelegationCancelled.into());
            }
            return Err(err);
        }
    };

    engine.set_parent_agent(Some(caller_id.clone()));
    engine.set_parent_run_id(parent_run_id.clone());
    engine.set_delegation_depth(depth + 1, max_depth);
    engine.set_run_id(Some(run_id.clone()));
    engine.set_task(task);
    engine.tools.builtins.set_session_id(session_id.clone());
    // It stands where its parent's turn stands.
    engine.tools.builtins.stand_with_parent(place);
    engine.withhold_session_tools(&manager.global_sessions, session_id.as_deref());

    // Inherit consumer restrictions from parent — subagents can only tighten,
    // never widen. A delegated run is a task whatever the parent's session
    // was: the bootstrap message is the subagent's only delivery of its task.
    let mut spec = crate::engine::session_spec::SessionSpec::delegated_child(
        policy,
        interactive,
        work,
        ceiling,
    );
    spec.read_origin = read_origin;
    spec.beside_app = beside_app;
    spec.apply(&mut engine);
    engine.set_live_authority(live_authority);
    // The model the call named; else the parent's unless the agent declares
    // its own; under a guest's policy a model the room shares.
    engine
        .run_as_child(&model, &format!("subagent '{target_agent_id}'"))
        .await;
    // A separate ceiling survives policy and skill changes in the child.
    engine.cfg.delegated_allowed_tools = allowed_tools;

    // Replace, rather than merge, the fresh engine's grants. Preserve the
    // snapshot verbatim: set_path_mode prunes more-specific entries and can
    // turn a wildcard or parent grant into an unintended elevation.
    inherit_permissions(&mut engine.session_permissions, &path_modes, interactive);
    // One chat, one permission set: a subagent of a session uses the chat's
    // own grants, read live — the snapshot above stands only for a run with
    // no session to share.
    if let Some(ref sid) = session_id {
        engine.join_session_permissions(sid);
    }
    engine.tools.builtins.parent_path_modes = path_modes;
    engine.tools.builtins.parent_interactive = interactive;

    // Wire AskUser bridge so the subagent can ask for permissions and questions.
    if let Some(bridge) = ask_user_bridge {
        engine.tools.set_ask_user_bridge(bridge);
    }

    let run_result = engine.run_agent_loop(session_id.as_deref()).await;
    // A run ends only once its own background work has. The loop waited
    // for it; a run that ends early anyway (Stop, a failure) stops it here.
    crate::engine::background::end_owned(&manager, &run_id).await;
    // Capture sub-agent's last response before engine is dropped.
    let last_text = engine.last_assistant_text.take();

    let (outcome, status, detail) = match run_result {
        Ok(outcome) => (
            outcome,
            crate::engine::agent::AgentRunStatus::Completed,
            None,
        ),
        Err(err) => {
            // A failure is a failure: whether the run was cancelled is what
            // its own status says (`finish_agent_run` reads the cancel set
            // a Stop fills), never a word in the error.
            let final_status = manager
                .finish_agent_run(
                    &run_id,
                    crate::engine::agent::AgentRunStatus::Failed,
                    Some(err.to_string()),
                )
                .await?;
            if final_status == crate::engine::agent::AgentRunStatus::Cancelled {
                return Err(DelegationCancelled.into());
            }
            return Err(err);
        }
    };
    let final_status = manager.finish_agent_run(&run_id, status, detail).await?;
    if final_status == crate::engine::agent::AgentRunStatus::Cancelled {
        return Err(DelegationCancelled.into());
    }

    manager
        .send_event(
            crate::engine::agent::AgentEvent::SubagentResult {
                parent_id: caller_id,
                subagent_id: target_agent_id,
                outcome: outcome.clone(),
                report: None,
                subagent_run_id: Some(run_id.clone()),
                parent_run_id: parent_run_id.clone(),
            },
            session_id.clone(),
        )
        .await;

    // When the sub-agent finished normally (AgentOutcome::None), surface its
    // last response text so the parent agent sees the actual result instead
    // of "agent_outcome: None".
    match outcome {
        crate::engine::AgentOutcome::None => {
            let text = last_text.unwrap_or_else(|| "Sub-agent completed.".to_string());
            Ok(ToolResult::Success(text))
        }
        other => Ok(ToolResult::AgentOutcome(other)),
    }
}

#[cfg(test)]
mod run_app_tests {
    use super::*;
    use crate::engine::skill::{Skill, SkillRegistry, SkillSource};
    use crate::engine::tools::ToolCall;
    use std::time::{Duration, Instant};

    /// A registry holding the given skills only.
    struct Installed(Vec<Skill>);

    #[async_trait::async_trait]
    impl SkillRegistry for Installed {
        async fn get_skill(&self, name: &str) -> Option<Skill> {
            self.0.iter().find(|s| s.name == name).cloned()
        }
        async fn reload_one(&self, name: &str) -> Option<Skill> {
            self.get_skill(name).await
        }
        async fn list_skills(&self) -> Vec<Skill> {
            self.0.clone()
        }
        async fn match_trigger(&self, _: &str) -> Option<(String, String)> {
            None
        }
        async fn list_metadata(&self) -> Vec<(String, String, bool)> {
            Vec::new()
        }
    }

    /// A skill whose `bash` app runs `script` (written to `run.sh` in `dir`).
    fn bash_app(dir: &std::path::Path, name: &str, extra: &str, script: &str) -> Skill {
        std::fs::write(dir.join("run.sh"), script).unwrap();
        let text = format!(
            "---\nname: {name}\ndescription: A test app.\n{extra}app:\n  launcher: bash\n  entry: run.sh\n---\nbody\n"
        );
        let mut skill =
            crate::extensions::skills::parse_skill_text(&text, SkillSource::Project).unwrap();
        skill.skill_dir = Some(dir.to_path_buf());
        skill
    }

    fn tools_with(dir: &std::path::Path, skills: Vec<Skill>) -> Tools {
        let (manager, _events) = AgentManager::new(
            crate::config::Config::default(),
            None,
            Arc::new(Installed(skills)),
            Arc::new(crate::engine::test_registries::Empty),
            Arc::new(crate::engine::test_registries::Empty),
            crate::engine::InterfaceMode::Web,
        );
        let mut tools = Tools::new(dir.to_path_buf()).unwrap();
        tools.set_context(manager, "ling".into());
        tools
    }

    fn run_app(skill: &str) -> ToolCall {
        ToolCall {
            tool: "RunApp".into(),
            args: serde_json::json!({ "skill": skill }),
            block_id: None,
        }
    }

    fn alive(pid: i32) -> bool {
        pid > 0 && unsafe { libc::kill(pid, 0) } == 0
    }

    /// A `bash` app runs like any other command the engine starts: off the
    /// runtime's workers, and killed when its call is dropped (Stop).
    #[tokio::test]
    async fn a_bash_app_is_killed_when_its_call_is_dropped() {
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("app.pid");
        let script = format!("echo $$ > '{}'\nexec sleep 5\n", pid_file.display());
        let tools = tools_with(dir.path(), vec![bash_app(dir.path(), "waiter", "", &script)]);
        let ran = tokio::time::timeout(Duration::from_millis(800), tools.execute(run_app("waiter"))).await;
        assert!(ran.is_err(), "the call held the runtime until its script ended: {ran:?}");
        let pid: i32 = std::fs::read_to_string(&pid_file)
            .ok()
            .and_then(|s| s.trim().parse().ok())
            .unwrap_or(0);
        assert!(pid > 0, "the script never started");
        let deadline = Instant::now() + Duration::from_secs(5);
        while alive(pid) && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let survived = alive(pid);
        if survived {
            unsafe { libc::kill(pid, libc::SIGKILL) };
        }
        assert!(!survived, "the app's script outlived its call");
    }

    /// A `bash` app's entry is told where its account's data is, as every
    /// command of an app is (`AppReach::apply_command_env`); no sync
    /// folder for an app that declares none.
    #[tokio::test]
    async fn a_bash_apps_entry_is_told_its_data_folder() {
        let dir = tempfile::tempdir().unwrap();
        let script = "printf '%s|%s' \"$LINGGEN_APP_DATA\" \"${LINGGEN_SYNC_DIR-none}\"\n";
        let tools = tools_with(dir.path(), vec![bash_app(dir.path(), "teller", "", script)]);
        let ToolResult::CommandOutput { stdout, .. } = tools.execute(run_app("teller")).await.unwrap() else {
            panic!("a command's output");
        };
        let (data, sync) = stdout.trim().split_once('|').expect("two values");
        assert!(data.ends_with("/data") && data.len() > "/data".len(), "{stdout}");
        assert_eq!(sync, "none", "{stdout}");
    }

    /// She is told a page is open only when a window said it opened it. With
    /// no window, or a browser that refused the new tab, she is told that.
    #[tokio::test]
    async fn a_page_is_open_only_when_a_window_says_so() {
        use crate::engine::events::ServerEvent;
        let dir = tempfile::tempdir().unwrap();
        let mut skill = bash_app(dir.path(), "jukebox", "", "");
        skill.app.as_mut().unwrap().launcher = "web".into();
        let mut tools = tools_with(dir.path(), vec![skill]);
        let events_tx = crate::engine::event_bus::EventBus::new(16);
        let mut windows = events_tx.listen();
        tools.ask_user_bridge = Some(Arc::new(AskUserBridge {
            events_tx,
            pending: Default::default(),
            session_id: Some("s1".into()),
        }));
        let said = |result: anyhow::Result<ToolResult>| match result {
            Ok(ToolResult::Success(text)) => text,
            other => panic!("{other:?}"),
        };
        let unseen = said(tools.execute(run_app("jukebox")).await);
        assert!(unseen.starts_with("not done:"), "{unseen}");

        let _ = windows.recv().await;
        let window = tokio::spawn(async move {
            let ServerEvent::AppLaunched { launch, .. } = windows.recv().await.unwrap() else {
                panic!("a launch");
            };
            assert!(crate::engine::skill::launch::shown(&launch.expect("it asks")));
        });
        let seen = said(tools.execute(run_app("jukebox")).await);
        assert!(seen.contains("is open in front of them"), "{seen}");
        window.await.unwrap();
    }

    /// A user-only skill is refused to the model through RunApp as through
    /// Skill: one rule decides whether a model may start a skill.
    #[tokio::test]
    async fn a_user_only_app_is_refused_to_the_model() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("ran");
        let script = format!("touch '{}'\n", marker.display());
        let skill = bash_app(dir.path(), "private", "disable-model-invocation: true\n", &script);
        let tools = tools_with(dir.path(), vec![skill]);
        let err = tools.execute(run_app("private")).await.unwrap_err().to_string();
        assert!(err.contains("user-only"), "{err}");
        assert!(!marker.exists(), "the user-only app's script ran");
    }
}
