use super::skill_tool::{SkillToolDef, SkillToolKind};
use super::tools::{self, ToolCall, ToolResult, Tools};
use crate::engine::agent::AgentManager;
use anyhow::{anyhow, Result};
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;
use tracing::debug;

#[derive(Clone)]
pub struct ToolRegistry {
    pub builtins: Tools,
    /// By name, and each tool's arguments by name too: the list a model is
    /// sent is the same after a restart, so what it has cached still holds.
    pub skill_tools: BTreeMap<String, SkillToolDef>,
}

impl ToolRegistry {
    pub fn new(builtins: Tools) -> Self {
        Self {
            builtins,
            skill_tools: BTreeMap::new(),
        }
    }

    /// Whether [`Self::execute`] has a tool of this name to run: the same
    /// three kinds it looks in.
    pub fn has(&self, name: &str) -> bool {
        tools::canonical_tool_name(name).is_some()
            || crate::mcp_client::is_mcp_tool(name)
            || self.skill_tools.contains_key(name)
    }

    /// Whether the tool `name` reaches this Mac's host
    /// (`session_policy::host_is_theirs`): a built-in answers itself
    /// (`Tool::reaches_host`); an app's own tool does not — it runs in the
    /// root of the account the turn carries, judged at each call
    /// (`Tools::reach_app`). Anything else — an MCP server's tool, a tool no
    /// app owns, a name nothing has — does: closed unless known.
    pub fn reaches_host(&self, name: &str) -> bool {
        if let Some(host) = tools::builtin_reaches_host(name) {
            return host;
        }
        self.skill_tools
            .get(name)
            .is_none_or(|tool| tool.skill_name.is_none())
    }

    pub async fn execute(&self, call: ToolCall) -> Result<ToolResult> {
        // 1. Built-in engine tools (Read, Edit, Bash, ...). Memory is not
        //    among them — it is an MCP server, routed by qualified name in
        //    `Tools::execute`.
        if tools::canonical_tool_name(&call.tool).is_some() {
            return self.builtins.execute(call).await;
        }

        // 2. A tool from a connected MCP server, routed by its qualified
        //    `mcp__<server>__<tool>` name. Discovered at runtime, so it is in
        //    no static registry — `Tools::execute` owns the routing (and the
        //    session state a memory call picks up on the way out).
        //
        //    This branch is why the first model-issued MCP call worked at all:
        //    the names reached the model's schema and passed the permission
        //    gate, then died here as "unknown tool". Nothing caught it while
        //    memory was still a built-in and took branch 1 instead.
        if crate::mcp_client::is_mcp_tool(&call.tool) {
            return self.builtins.execute(call).await;
        }

        // 3. Skill-unique tools (shell `cmd`, HTTP `endpoint`, or data
        //    tool). Schema + dispatch target live on the SkillToolDef.
        if let Some(skill_tool) = self.skill_tools.get(&call.tool) {
            debug!(
                "Skill tool: {} args={}",
                call.tool,
                tools::summarize_tool_args(&call.tool, &call.args)
            );
            return match skill_tool.kind() {
                SkillToolKind::Http => {
                    self.dispatch_via_skill_http(&skill_tool.name, &call.args)
                        .await
                }
                SkillToolKind::Press => {
                    let app = skill_tool.skill_name.as_deref().unwrap_or_default();
                    self.builtins.press_button(app, skill_tool, call.args).await
                }
                SkillToolKind::Shell | SkillToolKind::Data => {
                    // A tool held from before the Mac's account changed is
                    // asked again here, at each call.
                    let reach = skill_tool
                        .skill_name
                        .as_deref()
                        .and_then(|app| self.builtins.reach_app(app));
                    let def = skill_tool.clone();
                    let (cwd, env) = (self.builtins.cwd(), self.builtins.tool_env(&skill_tool.senses));
                    let params = self.builtins.session_params_for(skill_tool.skill_name.as_deref());
                    // Off the async threads, so the turn around it can see a
                    // Stop meanwhile; dropped, its command is killed.
                    let abandoned = AbandonOnDrop::default();
                    let flag = abandoned.0.clone();
                    let args = call.args;
                    tokio::task::spawn_blocking(move || {
                        def.execute_bound(&args, &cwd, &env, (&params, &flag), reach.as_ref())
                    })
                    .await?
                }
            };
        }

        anyhow::bail!("unknown tool: {}", call.tool)
    }

    /// Stub for skill-declared HTTP tools. No production skill uses the
    /// `Http` kind today; the capability-routing path was removed when
    /// memory moved to built-in tools. Re-add via a direct reqwest POST
    /// helper here if a real consumer appears, or drop the kind.
    async fn dispatch_via_skill_http(&self, name: &str, args: &Value) -> Result<ToolResult> {
        let _ = args;
        Err(anyhow!(
            "Skill HTTP tool '{name}' dispatch is not implemented — \
             re-add a direct POST helper if a skill needs HTTP-backed tools."
        ))
    }

    /// Resolve a tool name to its canonical form. Returns the name if it is a
    /// known built-in, a registered skill tool, or a server-qualified MCP tool
    /// (already canonical — the qualified name *is* the name, and it is what
    /// the permission gate and the log line must show).
    pub fn canonical_tool_name<'a>(&self, tool: &'a str) -> Option<&'a str> {
        if tools::canonical_tool_name(tool).is_some() {
            return Some(tool);
        }
        if self.skill_tools.contains_key(tool) {
            return Some(tool);
        }
        if crate::mcp_client::is_mcp_tool(tool) {
            return Some(tool);
        }
        None
    }

    /// Returns true if `tool` is a registered skill tool.
    pub fn has_skill_tool(&self, tool: &str) -> bool {
        self.skill_tools.contains_key(tool)
    }

    /// Returns true if `tool` is a skill data tool — a tool with neither
    /// a `cmd` nor an `endpoint`, which just echoes its args back as a
    /// JSON content block (e.g. the built-in `PageUpdate` for app skills).
    /// Data tools touch no files, run no commands, and pose no privilege
    /// risk, so the permission layer should skip its path/tier check
    /// entirely for them. HTTP tools are NOT data tools — they still go
    /// through permission checks.
    pub fn is_skill_data_tool(&self, tool: &str) -> bool {
        self.skill_tools
            .get(tool)
            .map(|def| def.kind() == SkillToolKind::Data)
            .unwrap_or(false)
    }

    /// `true` if `name` passes the allowed-tools filter (or no filter set).
    /// A built-in this machine cannot run is already left out of the
    /// schemas (`Tool::offered`).
    /// `own`: the listed-only tools the agent's own spec lists, which an
    /// unrestricted set holds too.
    fn is_allowed(allowed: Option<&HashSet<String>>, own: &[&str], name: &str) -> bool {
        match allowed {
            // Wildcard (`*`): everything EXCEPT listed-only tools (only an
            // agent that lists them explicitly gets those).
            None => !tools::is_listed_only(name) || own.contains(&name),
            Some(set) => set.contains(name),
        }
    }

    /// Merge built-in and skill tool schemas, filtered by the allowed
    /// set. MCP-discovered schemas join them in `json_schema`, which is how
    /// memory's tools reach the model.
    /// `withheld` names what this turn may not offer, whatever the set.
    pub fn tool_schema_json(
        &self,
        allowed_tools: Option<&HashSet<String>>,
        own: &[&str],
        withheld: impl Fn(&str) -> bool,
    ) -> String {
        let mut tools_arr = tools::full_tool_schema_entries();
        tools_arr.retain(|entry| {
            entry
                .get("name")
                .and_then(|v| v.as_str())
                .map(|name| Self::is_allowed(allowed_tools, own, name) && !withheld(name))
                .unwrap_or(false)
        });

        for (name, def) in &self.skill_tools {
            if !Self::is_allowed(allowed_tools, &[], name) || withheld(name) {
                continue;
            }
            tools_arr.push(def.to_schema_json());
        }

        serde_json::json!({ "tools": tools_arr }).to_string()
    }

    /// Build OpenAI-compatible tool definitions for native function
    /// calling. Built-ins (incl. Memory_*) + skill-unique tools, filtered
    /// by the allowed set.
    pub fn oai_tool_definitions(
        &self,
        allowed: Option<&HashSet<String>>,
    ) -> Vec<serde_json::Value> {
        let mut defs = tools::json_schema::oai_tool_definitions(allowed);

        for (name, def) in &self.skill_tools {
            if !Self::is_allowed(allowed, &[], name) {
                continue;
            }
            defs.push(def.to_oai_schema());
        }
        defs
    }

    /// The definitions of `own` — listed-only tools an unrestricted set
    /// holds because the agent's own spec lists them.
    pub fn own_tool_definitions(&self, own: &[&str]) -> Vec<serde_json::Value> {
        if own.is_empty() {
            return Vec::new();
        }
        let set: HashSet<String> = own.iter().map(|t| t.to_string()).collect();
        tools::json_schema::oai_tool_definitions(Some(&set))
    }

    pub fn register_skill_tool(&mut self, tool: SkillToolDef) {
        self.skill_tools.insert(tool.name.clone(), tool);
    }

    // --- Passthrough methods to builtins ---

    pub fn set_context(&mut self, manager: Arc<AgentManager>, agent_id: String) {
        self.builtins.set_context(manager, agent_id);
    }

    pub fn set_run_id(&mut self, run_id: Option<String>) {
        self.builtins.set_run_id(run_id);
    }

    pub fn get_manager(&self) -> Option<Arc<AgentManager>> {
        self.builtins.get_manager()
    }

    pub fn set_ask_user_bridge(&mut self, bridge: std::sync::Arc<tools::AskUserBridge>) {
        self.builtins.set_ask_user_bridge(bridge);
    }

    pub fn set_browser_bridge(
        &mut self,
        hub: Arc<dyn crate::engine::tools::browser_tool::BrowserBridge>,
    ) {
        self.builtins.set_browser_bridge(hub);
    }

    pub fn ask_user_bridge(&self) -> Option<&std::sync::Arc<tools::AskUserBridge>> {
        self.builtins.ask_user_bridge()
    }
}

/// Set when the call that runs an app's command is dropped before its end
/// (`SkillToolDef::execute_bound` then kills the command).
#[derive(Default)]
struct AbandonOnDrop(Arc<std::sync::atomic::AtomicBool>);

impl Drop for AbandonOnDrop {
    fn drop(&mut self) {
        self.0.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}
