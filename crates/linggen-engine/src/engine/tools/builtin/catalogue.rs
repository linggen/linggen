use super::super::{PlaceReach, ToolCall, ToolResult, Tools};
use super::{Card, CardArg, Tool};
use crate::engine::catalogue::{Entry, Found};
use crate::engine::permission::PermissionMode;
use anyhow::Result;
use async_trait::async_trait;
use serde_json::{json, Value};
use std::collections::HashSet;

pub struct FindTools;
pub struct UseTool;

#[async_trait]
impl Tool for FindTools {
    fn name(&self) -> &'static str { "find_tools" }
    fn description(&self) -> &'static str { "Find a tool of yours, or read how to use one. Leave `what` out for the directory, or give a tool's name, a folder, or a few words." }
    fn card(&self) -> Option<Card> {
        Some(Card {
            line: "Find a tool of yours, or read how to use one.",
            args: const { &[CardArg::may("what", "string", "a tool's name, or what you need in a few words")] },
        })
    }
    fn tier(&self) -> PermissionMode { PermissionMode::Read }
    fn place_reach(&self) -> PlaceReach { PlaceReach::Stays }
    fn args_schema(&self) -> Value { json!({"type":"object", "properties":{"what":{"type":"string"}}}) }
    fn legacy_schema_entry(&self) -> Value { json!({"name":self.name(), "args":{"what":"string?"}, "returns":"directory or matching tools"}) }
    async fn execute(&self, tools: &Tools, call: ToolCall) -> Result<ToolResult> {
        let cat = tools.catalogue.as_ref().ok_or_else(|| anyhow::anyhow!("no tool directory in this turn"))?;
        let text = match call.args.get("what").and_then(Value::as_str) {
            None => cat.directory(12000, &HashSet::new()),
            Some(what) => match cat.find(what).await {
                Found::Entry(info) => info.to_string(),
                Found::Entries(entries) => listed(&entries),
                Found::Nearest(entries) => format!("The nearest by meaning; none may fit.\n{}", listed(&entries)),
                Found::Nothing(folders) => format!("No matching tools. Folders: {}", folders.join(", ")),
            },
        };
        Ok(ToolResult::Success(text))
    }
}

fn listed(entries: &[Entry]) -> String {
    let one = |e: &Entry| json!({"name":e.name,"folder":e.folder,"description":e.line}).to_string();
    entries.iter().map(one).collect::<Vec<_>>().join("\n")
}

#[async_trait]
impl Tool for UseTool {
    fn name(&self) -> &'static str { "use_tool" }
    fn description(&self) -> &'static str { "Run one of your tools by its name from the directory." }
    fn card(&self) -> Option<Card> {
        Some(Card {
            line: "Run one of your tools from the list.",
            args: const { &[
                CardArg::needed("name", "string", "the tool's name"),
                // Text, as the voice was measured with; `Catalogue::call` reads both.
                CardArg::may("args", "string", "its arguments as a JSON object"),
            ] },
        })
    }
    fn tier(&self) -> PermissionMode { PermissionMode::Read }
    fn place_reach(&self) -> PlaceReach { PlaceReach::Stays }
    fn args_schema(&self) -> Value { json!({"type":"object", "properties":{"name":{"type":"string"},"args":{"type":"object"}},"required":["name"]}) }
    fn legacy_schema_entry(&self) -> Value { json!({"name":self.name(),"args":{"name":"string","args":"object?"},"returns":"tool result"}) }
    async fn execute(&self, tools: &Tools, call: ToolCall) -> Result<ToolResult> {
        let fallback = "use_tool runs only in a turn that has a directory";
        let Some(cat) = &tools.catalogue else { anyhow::bail!(fallback) };
        let name = call.args.get("name").and_then(Value::as_str).unwrap_or("");
        let args = call.args.get("args").cloned().unwrap_or_else(|| json!({}));
        match cat.call(name, args) {
            Err(error) => anyhow::bail!(error),
            Ok(_) => anyhow::bail!(fallback),
        }
    }
}
