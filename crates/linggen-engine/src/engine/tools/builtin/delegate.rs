//! Handing work on: Task, Skill, RunApp.

use super::super::delegation::{RunAppArgs, SkillArgs};
use super::super::{ToolCall, ToolResult, Tools};
use super::Tool;
use crate::engine::permission::PermissionMode;
use anyhow::Result;
use async_trait::async_trait;
use serde_json::{json, Value};
use std::time::Duration;

pub struct TaskTool;
#[async_trait]
impl Tool for TaskTool {
    // A delegate holds the host's tools.
    fn reaches_host(&self) -> bool {
        true
    }
    fn name(&self) -> &'static str {
        "Task"
    }
    // A delegated subagent run — open-ended by nature.
    fn max_duration(&self) -> Option<Duration> {
        None
    }
    fn aliases(&self) -> &'static [&'static str] {
        &["delegate_to_agent"]
    }
    fn description(&self) -> &'static str {
        "Delegate a task to another agent. Send a specific task description with clear scope and expected output."
    }
    fn tier(&self) -> PermissionMode {
        PermissionMode::Admin
    }
    fn args_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "target_agent_id": {"type": "string", "description": "ID of the agent to delegate to"},
                "task": {"type": "string", "description": "Task description for the target agent"},
                "run_in_background": {"type": "boolean", "description": "Run beside the chat and return a task id; you will be told in a new turn when it ends. Use TaskOutput and TaskStop to manage it."},
                "model": {"type": "string", "description": "Model id the helper runs on, e.g. a cheaper one for narrow work. Omit to use the agent's own model, else yours. An unknown id is refused with the list."}
            },
            "required": ["target_agent_id", "task"]
        })
    }
    fn legacy_schema_entry(&self) -> Value {
        json!({
            "name": "Task",
            "args": {"target_agent_id": "string", "task": "string", "run_in_background": "bool?", "model": "string?"},
            "returns": "{agent_outcome}",
            "notes": "Delegates a task to another agent. Subject to max delegation depth."
        })
    }
    /// A Task is run by the engine's delegation dispatch
    /// (`AgentEngine::handle_delegation_batch`), the one entrance: only it
    /// knows the parent's model, grants and tool ceiling a child inherits.
    /// Reaching here means a call skipped it; refuse rather than run a child
    /// that inherits nothing.
    async fn execute(&self, _tools: &Tools, _call: ToolCall) -> Result<ToolResult> {
        anyhow::bail!("Task runs through the engine's delegation dispatch, not Tools::execute")
    }
}

#[cfg(test)]
mod task_tests {
    use super::*;
    use crate::engine::tools::TaskArgs;

    #[test]
    fn background_is_an_optional_task_argument_in_both_schemas() {
        let schema = TaskTool.args_schema();
        assert_eq!(schema["properties"]["run_in_background"]["type"], "boolean");
        assert_eq!(schema["required"], json!(["target_agent_id", "task"]));
        assert_eq!(TaskTool.legacy_schema_entry()["args"]["run_in_background"], "bool?");
        let args: TaskArgs = serde_json::from_value(json!({"target_agent_id": "ling", "task": "test"})).unwrap();
        assert!(!args.run_in_background);
        assert!(args.model.is_none());
        assert_eq!(schema["properties"]["model"]["type"], "string");
        assert_eq!(TaskTool.legacy_schema_entry()["args"]["model"], "string?");
        let args: TaskArgs =
            serde_json::from_value(json!({"target_agent_id": "ling", "task": "t", "model": "gpt-6-luna"})).unwrap();
        assert_eq!(args.model.as_deref(), Some("gpt-6-luna"));
    }

    /// One entrance: a Task call that reaches `Tools::execute` is refused.
    #[tokio::test]
    async fn a_task_reaching_the_tool_registry_is_refused_not_run() {
        let tools = Tools::new(std::env::temp_dir()).unwrap();
        let call = ToolCall {
            tool: "Task".into(),
            args: json!({"target_agent_id": "ling", "task": "test"}),
            block_id: None,
        };
        let error = tools.execute(call).await.unwrap_err().to_string();
        assert!(error.contains("delegation dispatch"), "{error}");
    }
}

pub struct SkillTool;
#[async_trait]
impl Tool for SkillTool {
    // An app, judged by whose data the turn carries.
    fn reaches_host(&self) -> bool {
        false
    }
    fn name(&self) -> &'static str {
        "Skill"
    }
    // A skill defines its own work, and plenty of it runs for minutes.
    fn max_duration(&self) -> Option<Duration> {
        None
    }
    fn aliases(&self) -> &'static [&'static str] {
        &["skill"]
    }
    fn description(&self) -> &'static str {
        "Invoke a skill by name. Returns the skill's full instructions. Use to discover and run installed skills."
    }
    fn tier(&self) -> PermissionMode {
        PermissionMode::Admin
    }
    fn args_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "skill": {"type": "string", "description": "Skill name to invoke"},
                "args": {"type": "string", "description": "Optional arguments for the skill"}
            },
            "required": ["skill"]
        })
    }
    fn legacy_schema_entry(&self) -> Value {
        json!({
            "name": "Skill",
            "args": {"skill": "string", "args": "string?"},
            "returns": "string",
            "notes": "Invoke a skill by name. Returns the skill's full instructions. Pass optional args for the skill."
        })
    }
    async fn execute(&self, tools: &Tools, call: ToolCall) -> Result<ToolResult> {
        let args: SkillArgs = serde_json::from_value(call.args)
            .map_err(|e| anyhow::anyhow!("invalid args for Skill: {}", e))?;
        tools.invoke_skill(args).await
    }
}

pub struct RunAppTool;
#[async_trait]
impl Tool for RunAppTool {
    // An app, judged by whose data the turn carries.
    fn reaches_host(&self) -> bool {
        false
    }
    fn name(&self) -> &'static str {
        "RunApp"
    }
    // Hands off to an app; the run does not own its lifetime.
    fn max_duration(&self) -> Option<Duration> {
        None
    }
    fn aliases(&self) -> &'static [&'static str] {
        &["run_app"]
    }
    fn description(&self) -> &'static str {
        "Launch an app-enabled skill. The skill must have an 'app' config with a launcher (web/bash/url). For web apps, returns the URL to open in the UI."
    }
    fn tier(&self) -> PermissionMode {
        PermissionMode::Admin
    }
    fn args_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "skill": {"type": "string", "description": "Name of the skill to launch"},
                "args": {"type": "string", "description": "Optional arguments for the skill"}
            },
            "required": ["skill"]
        })
    }
    fn legacy_schema_entry(&self) -> Value {
        json!({
            "name": "RunApp",
            "args": {"skill": "string", "args": "string?"},
            "returns": "{skill,launcher,url}",
            "notes": "Launch an app-enabled skill. The skill must have an 'app' config with a launcher (web/bash/url). For web apps, returns the URL to open."
        })
    }
    async fn execute(&self, tools: &Tools, call: ToolCall) -> Result<ToolResult> {
        let args: RunAppArgs = serde_json::from_value(call.args)
            .map_err(|e| anyhow::anyhow!("invalid args for RunApp: {}", e))?;
        tools.run_app(args).await
    }
}
