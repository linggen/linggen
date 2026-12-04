use std::collections::{BTreeMap, HashSet};
use serde_json::{json, Value};
use super::AgentEngine;
use super::skill::reach::Offer;
use super::skill::tools::{action_row, anywhere_tools};

#[derive(Debug, Clone)]
pub struct Entry {
    pub name: String,
    pub folder: String,
    pub line: String,
    pub kind: Kind,
    description: String,
    use_info: Value,
    schema: Value,
}

#[derive(Debug, Clone)]
pub enum Kind {
    Tool,
    Action { app: String, action: String },
    Open { app: String },
    Skill { skill: String },
}

#[derive(Debug)]
pub enum Found {
    Entry(Value),
    Entries(Vec<Entry>),
    Nothing(Vec<String>),
}

#[derive(Debug, Default)]
pub struct Catalogue { entries: Vec<Entry> }

fn folder(name: &str) -> Option<&'static str> {
    Some(match name {
        "Read" | "Write" | "Edit" | "Glob" | "Grep" | "lock_paths" | "unlock_paths" => "files",
        "Bash" => "shell",
        "WebSearch" | "WebFetch" => "web",
        "ImageSearch" | "VideoSearch" | "GenerateImage" => "media",
        "browser_open" | "browser_read" | "browser_act" => "browser",
        "Task" | "TaskList" | "TaskOutput" | "TaskStop" | "EnterPlanMode" | "ExitPlanMode" | "UpdatePlan" => "tasks",
        "Skill" | "RunApp" | "AppTool" => "apps",
        "agent_chat" | "SendMessage" | "AskUser" | "answer_prompt" => "people",
        "Express" | "Voice" | "sense" | "recent_activity" => "presence",
        "note_write" | "note_done" => "notes",
        _ => return None,
    })
}

fn line(text: &str) -> String {
    let normalized = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let sentence = normalized.split_inclusive(|c| c == '.' || c == '!' || c == '?').next().unwrap_or("");
    sentence.chars().take(90).collect()
}

fn entry(name: String, folder: String, description: String, kind: Kind, use_info: Value, schema: Value) -> Entry {
    Entry { name, folder, line: line(&description), kind, description, use_info, schema }
}

impl AgentEngine {
    pub fn catalogue(&self, allowed: Option<&HashSet<String>>) -> Catalogue {
        let defs = self.offered_tool_definitions(allowed);
        let has = |name: &str| defs.iter().any(|d| d["function"]["name"] == name);
        let mut entries = Vec::new();
        for def in &defs {
            let f = &def["function"];
            let Some(name) = f["name"].as_str() else { continue };
            let folder = if let Some(rest) = name.strip_prefix("mcp__") {
                format!("mcp/{}", rest.split("__").next().unwrap_or(rest))
            } else { folder(name).unwrap_or("other").to_string() };
            entries.push(entry(name.into(), folder, f["description"].as_str().unwrap_or("").into(), Kind::Tool, f.clone(), f["parameters"].clone()));
        }
        let own = self.active_skill.as_ref().map(|s| s.name.as_str());
        for skill in &self.installed_skills {
            if Some(skill.name.as_str()) == own { continue; }
            if self.tools.builtins.app_reachable(skill, Offer::Anywhere).is_err() { continue; }
            let permitted = self.cfg.consumer_allowed_skills.as_ref().is_none_or(|s| s.contains(&skill.name));
            if has("AppTool") {
                for action in anywhere_tools(skill) {
                    let row = action_row(skill, action);
                    let required: Vec<String> = action.args.iter().filter(|(_, p)| p.required).map(|(n, _)| n.clone()).collect();
                    let schema = json!({"type":"object", "properties": row["args"], "required": required});
                    entries.push(entry(format!("{}/{}", skill.name, action.name), skill.name.clone(), action.description.clone(), Kind::Action { app: skill.name.clone(), action: action.name.clone() }, row, schema));
                }
            }
            if permitted && skill.app.is_some() && has("RunApp") {
                entries.push(entry(format!("{}/open", skill.name), skill.name.clone(), skill.description.clone(), Kind::Open { app: skill.name.clone() }, json!({"description":skill.description}), json!({"type":"object"})));
            }
            if permitted && !skill.disable_model_invocation && has("Skill") {
                entries.push(entry(format!("skill/{}", skill.name), "skills".into(), skill.description.clone(), Kind::Skill { skill: skill.name.clone() }, json!({"kind":"skill", "description":skill.description}), json!({"type":"object"})));
            }
        }
        entries.sort_by(|a,b| a.name.cmp(&b.name));
        entries.dedup_by(|a,b| a.name == b.name);
        Catalogue { entries }
    }
}

impl Catalogue {
    fn folders(&self) -> BTreeMap<&str, Vec<&Entry>> {
        let mut folders: BTreeMap<&str, Vec<&Entry>> = BTreeMap::new();
        for e in &self.entries { folders.entry(&e.folder).or_default().push(e); }
        folders
    }

    pub fn directory(&self, max_chars: usize) -> String {
        let folders = self.folders();
        let rows: Vec<(&str, Vec<String>)> = folders.iter().map(|(name, entries)| {
            let full = format!("{}: {}", name, entries.iter().map(|e| format!("{}: {}", e.name, e.line)).collect::<Vec<_>>().join(", "));
            let names = format!("{}: {}", name, entries.iter().map(|e| e.name.as_str()).collect::<Vec<_>>().join(", "));
            let examples = format!("{}: {} ({})", name, entries.len(), entries.iter().take(3).map(|e| e.name.as_str()).collect::<Vec<_>>().join(", "));
            (*name, vec![full, names, examples, (*name).to_string()])
        }).collect();
        let mut levels = vec![0; rows.len()];
        loop {
            let text = rows.iter().zip(&levels).map(|(r,l)| r.1[*l].as_str()).collect::<Vec<_>>().join("\n");
            if text.chars().count() <= max_chars { return text; }
            let choice = rows.iter().enumerate().filter(|(i,_)| levels[*i] < 3).max_by_key(|(i,r)| r.1[levels[*i]].chars().count());
            if let Some((i,_)) = choice { levels[i] += 1; } else { return text.chars().take(max_chars).collect(); }
        }
    }

    pub fn find(&self, what: &str) -> Found {
        if let Some(e) = self.entries.iter().find(|e| e.name == what).or_else(|| self.entries.iter().find(|e| e.name.eq_ignore_ascii_case(what))) { return Found::Entry(e.use_info.clone()); }
        let folders = self.folders();
        if let Some((_, es)) = folders.iter().find(|(f,_)| f.eq_ignore_ascii_case(what)) { return Found::Entries(es.iter().map(|e| (*e).clone()).collect()); }
        let mut matches: Vec<_> = self.entries.iter().filter_map(|e| { let score = word_score(what, e); (score > 0).then_some((score,e)) }).collect();
        matches.sort_by(|a,b| b.0.cmp(&a.0).then_with(|| a.1.name.cmp(&b.1.name)));
        if matches.is_empty() { Found::Nothing(folders.keys().map(|s| s.to_string()).collect()) } else { Found::Entries(matches.into_iter().take(8).map(|(_,e)| e.clone()).collect()) }
    }

    pub fn call(&self, name: &str, args: Value) -> Result<(String, Value), String> {
        let Some(e) = self.entries.iter().find(|e| e.name == name).or_else(|| self.entries.iter().find(|e| e.name.eq_ignore_ascii_case(name))) else {
            let near = match self.find(name) { Found::Entries(es) => es.into_iter().map(|e| e.name).collect::<Vec<_>>().join(", "), _ => self.entries.iter().take(3).map(|e| e.name.clone()).collect::<Vec<_>>().join(", ") };
            return Err(format!("Unknown entry {name}. Nearest: {near}"));
        };
        let args = match args { Value::String(s) => serde_json::from_str(&s).map_err(|e| format!("Invalid JSON arguments: {e}"))?, v => v };
        if !args.is_object() { return Err("Arguments must be an object".into()); }
        if let Some(required) = e.schema["required"].as_array() {
            if required.iter().filter_map(Value::as_str).any(|key| args.get(key).is_none()) { return Err(format!("Missing required arguments. Arguments: {}", e.schema)); }
        }
        Ok(match &e.kind {
            Kind::Tool => (e.name.clone(), args),
            Kind::Action { app, action } => ("AppTool".into(), json!({"app":app,"tool":action,"args":args})),
            Kind::Open { app } => { let mut a = args; a["skill"] = json!(app); ("RunApp".into(), a) },
            Kind::Skill { skill } => { let mut a = args; a["skill"] = json!(skill); ("Skill".into(), a) },
        })
    }
}

fn word_score(what: &str, entry: &Entry) -> usize {
    let text = format!("{} {}", entry.name, entry.description).to_lowercase();
    what.to_lowercase().split_whitespace().filter(|w| text.contains(w)).count()
}

#[cfg(test)]
mod tests;
