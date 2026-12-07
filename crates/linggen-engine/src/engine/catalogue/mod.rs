pub(crate) mod cards;

use super::session_spec::Driver;
use super::skill::reach::Offer;
use super::skill::tools::action_row;
use super::AgentEngine;
use crate::memory_host::meaning;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashSet};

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
    /// By meaning: the nearest there are, which may not fit.
    Nearest(Vec<Entry>),
    Nothing(Vec<String>),
}

/// Which folder gives way first when a directory is too long.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Shorten {
    /// The longest, down to its count while others keep their lines.
    LongestFolder,
    /// The longest that still has lines: every tool is named before any
    /// folder is a count, so a live voice sees what it can do.
    LinesBeforeNames,
}

/// How many entries a search with words answers.
const MOST_FOUND: usize = 8;
/// What one word of the question in an entry adds to its nearness (a cosine).
const WORD_WEIGHT: f32 = 0.05;

#[derive(Debug, Default)]
pub struct Catalogue {
    entries: Vec<Entry>,
}

fn folder(name: &str) -> Option<&'static str> {
    Some(match name {
        "Read" | "Write" | "Edit" | "Glob" | "Grep" | "lock_paths" | "unlock_paths" => "files",
        "Bash" => "shell",
        "WebSearch" | "WebFetch" => "web",
        "ImageSearch" | "VideoSearch" | "GenerateImage" => "media",
        "browser_open" | "browser_read" | "browser_act" => "browser",
        "Task" | "TaskList" | "TaskOutput" | "TaskStop" | "EnterPlanMode" | "ExitPlanMode"
        | "UpdatePlan" => "tasks",
        "Skill" | "RunApp" | "AppTool" => "apps",
        "agent_chat" | "SendMessage" | "AskUser" | "answer_prompt" | "tell_voice" => "people",
        "Express" | "Voice" | "sense" | "recent_activity" => "presence",
        "note_write" | "note_done" => "notes",
        _ => return None,
    })
}

fn line(text: &str) -> String {
    let normalized = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let end = normalized
        .char_indices()
        .find_map(|(i, c)| {
            if !matches!(c, '.' | '!' | '?')
                || normalized[i + c.len_utf8()..]
                    .chars()
                    .next()
                    .is_some_and(|next| next != ' ')
            {
                return None;
            }
            if c == '.'
                && (normalized[..=i].ends_with("e.g.") || normalized[..=i].ends_with("i.e."))
            {
                return None;
            }
            Some(i + c.len_utf8())
        })
        .unwrap_or(normalized.len());
    let sentence = &normalized[..end];
    if sentence.chars().count() > 90 {
        format!("{}…", sentence.chars().take(89).collect::<String>())
    } else {
        sentence.to_string()
    }
}

fn entry(
    name: String,
    folder: String,
    description: String,
    kind: Kind,
    use_info: Value,
    schema: Value,
) -> Entry {
    Entry {
        name,
        folder,
        line: line(&description),
        kind,
        description,
        use_info,
        schema,
    }
}

impl AgentEngine {
    /// Whether this turn reaches tools through the directory. A live voice
    /// always does, whatever it may call: it has a few cards in hand and
    /// carries no manual, so at a place held to its app's tools the directory
    /// lists what the app names and nothing else.
    pub fn uses_catalogue(&self, allowed: Option<&HashSet<String>>) -> bool {
        if self.session_spec.driver == Driver::LiveVoice {
            return allowed.is_none_or(|set| !set.is_empty());
        }
        self.may_hold_whole_set()
            && allowed.is_none_or(|set| set.contains("AppTool"))
            && !self.is_withheld("AppTool")
    }

    pub(crate) fn translate_listed_calls(&self, actions: Vec<super::types::ToolUse>) -> Vec<super::types::ToolUse> {
        let actions: Vec<_> = match self.session_spec.driver {
            Driver::Typed => actions,
            Driver::LiveVoice => actions.into_iter().map(cards::by_engine_name).collect(),
        };
        let Some(cat) = &self.tools.builtins.catalogue else { return actions };
        actions.into_iter().map(|mut call| {
            let wrapper = call.action.tool == "use_tool";
            let (name, args) = if wrapper {
                (call.action.args.get("name").and_then(Value::as_str).unwrap_or("").to_string(),
                 call.action.args.get("args").cloned().unwrap_or_else(|| json!({})))
            } else if cat.entries.iter().any(|e| e.name == call.action.tool)
                && super::tools::canonical_tool_name(&call.action.tool).is_none()
            {
                (call.action.tool.clone(), call.action.args.clone())
            } else { return call };
            match cat.call(&name, args.clone()) {
                Ok((tool, args)) => { call.action.tool = tool; call.action.args = args; }
                Err(_) if !wrapper => { call.action.tool = "use_tool".into(); call.action.args = json!({"name": name, "args": args}); }
                Err(_) => {}
            }
            call
        }).collect()
    }

    pub fn catalogue(&self, allowed: Option<&HashSet<String>>) -> Catalogue {
        let defs = self.callable_tool_definitions(allowed);
        let has = |name: &str| defs.iter().any(|d| d["function"]["name"] == name);
        let mut entries = Vec::new();
        for def in &defs {
            let f = &def["function"];
            let Some(name) = f["name"].as_str() else {
                continue;
            };
            if matches!(name, "AppTool" | "RunApp" | "Skill" | "find_tools" | "use_tool") {
                continue;
            }
            let folder = if name.starts_with("mcp__memory__") {
                "memory".to_string()
            } else if let Some(rest) = name.strip_prefix("mcp__") {
                format!("mcp/{}", rest.split("__").next().unwrap_or(rest))
            } else {
                folder(name).unwrap_or("other").to_string()
            };
            entries.push(entry(
                name.into(),
                folder,
                f["description"].as_str().unwrap_or("").into(),
                Kind::Tool,
                f.clone(),
                f["parameters"].clone(),
            ));
        }
        let own = self.active_skill.as_ref().map(|s| s.name.as_str());
        for skill in &self.installed_skills {
            if Some(skill.name.as_str()) == own {
                continue;
            }
            // Skills and apps share the same person, privacy and agent-presence boundary.
            if self
                .tools
                .builtins
                .app_reachable(skill, Offer::Anywhere)
                .is_err()
            {
                continue;
            }
            let permitted = self
                .cfg
                .consumer_allowed_skills
                .as_ref()
                .is_none_or(|s| s.contains(&skill.name));
            if has("AppTool") {
                for action in self.tools.builtins.offered_here(skill) {
                    let row = action_row(skill, action);
                    let required: Vec<String> = action
                        .args
                        .iter()
                        .filter(|(_, p)| p.required)
                        .map(|(n, _)| n.clone())
                        .collect();
                    let schema =
                        json!({"type":"object", "properties": row["args"], "required": required});
                    entries.push(entry(
                        format!("{}/{}", skill.name, action.name),
                        skill.name.clone(),
                        action.description.clone(),
                        Kind::Action {
                            app: skill.name.clone(),
                            action: action.name.clone(),
                        },
                        row,
                        schema,
                    ));
                }
            }
            if permitted && skill.app.is_some() && has("RunApp") {
                entries.push(entry(
                    format!("{}/open", skill.name),
                    skill.name.clone(),
                    skill.description.clone(),
                    Kind::Open {
                        app: skill.name.clone(),
                    },
                    json!({"description":skill.description}),
                    json!({"type":"object"}),
                ));
            }
            if permitted && !skill.disable_model_invocation && has("Skill") {
                entries.push(entry(
                    format!("skill/{}", skill.name),
                    "skills".into(),
                    skill.description.clone(),
                    Kind::Skill {
                        skill: skill.name.clone(),
                    },
                    json!({"kind":"skill", "description":skill.description}),
                    json!({"type":"object"}),
                ));
            }
        }
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        entries.dedup_by(|a, b| a.name == b.name);
        Catalogue { entries }
    }
}

impl Catalogue {
    fn folders(&self) -> BTreeMap<&str, Vec<&Entry>> {
        let mut folders: BTreeMap<&str, Vec<&Entry>> = BTreeMap::new();
        for e in &self.entries {
            folders.entry(&e.folder).or_default().push(e);
        }
        folders
    }

    /// The apps it can open, each with what it is for.
    pub(crate) fn apps(&self) -> Vec<(&str, &str)> {
        let app = |e: &'_ Entry| matches!(e.kind, Kind::Open { .. });
        self.entries.iter().filter(|e| app(e)).map(|e| (e.folder.as_str(), e.line.as_str())).collect()
    }

    pub fn directory(&self, max_chars: usize, in_hand: &HashSet<String>) -> String {
        self.directory_shortened(max_chars, in_hand, Shorten::LongestFolder)
    }

    /// The directory within `max_chars`, its folders shortened in the order
    /// `shorten` says.
    pub(crate) fn directory_shortened(&self, max_chars: usize, in_hand: &HashSet<String>, shorten: Shorten) -> String {
        let filtered = Catalogue {
            entries: self
                .entries
                .iter()
                .filter(|e| !in_hand.contains(&e.name))
                .cloned()
                .collect(),
        };
        let folders = filtered.folders();
        let rows: Vec<(&str, Vec<String>)> = folders
            .iter()
            .map(|(name, entries)| {
                let full = format!(
                    "{}: {}",
                    name,
                    entries
                        .iter()
                        .map(|e| format!("{}: {}", e.name, e.line))
                        .collect::<Vec<_>>()
                        .join(", ")
                );
                let names = format!(
                    "{}: {}",
                    name,
                    entries
                        .iter()
                        .map(|e| e.name.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                );
                let examples = format!(
                    "{}: {} ({})",
                    name,
                    entries.len(),
                    entries
                        .iter()
                        .take(3)
                        .map(|e| e.name.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                );
                (*name, vec![full, names, examples, (*name).to_string()])
            })
            .collect();
        let mut levels = vec![0; rows.len()];
        loop {
            let text = rows
                .iter()
                .zip(&levels)
                .map(|(r, l)| r.1[*l].as_str())
                .collect::<Vec<_>>()
                .join("\n");
            if text.chars().count() <= max_chars {
                return text;
            }
            let choice = rows
                .iter()
                .enumerate()
                .filter(|(i, _)| levels[*i] < 3)
                .max_by_key(|(i, r)| {
                    let lines_go_first = shorten == Shorten::LinesBeforeNames && levels[*i] == 0;
                    (lines_go_first, r.1[levels[*i]].chars().count())
                });
            if let Some((i, _)) = choice {
                levels[i] += 1;
            } else {
                for kept in (0..rows.len()).rev() {
                    let suffix = format!("{} folders more", rows.len() - kept);
                    let prefix = rows
                        .iter()
                        .take(kept)
                        .map(|r| r.0)
                        .collect::<Vec<_>>()
                        .join("\n");
                    let text = if prefix.is_empty() {
                        suffix
                    } else {
                        format!("{prefix}\n{suffix}")
                    };
                    if text.chars().count() <= max_chars {
                        return text;
                    }
                }
                return String::new();
            }
        }
    }

    pub async fn find(&self, what: &str) -> Found {
        if let Some(e) = self.entries.iter().find(|e| e.name == what).or_else(|| {
            self.entries
                .iter()
                .find(|e| e.name.eq_ignore_ascii_case(what))
        }) {
            return Found::Entry(e.use_info.clone());
        }
        let folders = self.folders();
        if let Some((_, es)) = folders.iter().find(|(f, _)| f.eq_ignore_ascii_case(what)) {
            return Found::Entries(es.iter().map(|e| (*e).clone()).collect());
        }
        if let Some(near) = self.nearest(what).await {
            return Found::Nearest(near);
        }
        let mut matches: Vec<_> = self
            .entries
            .iter()
            .filter_map(|e| {
                let score = word_score(what, e);
                (score > 0).then_some((score, e))
            })
            .collect();
        matches.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.name.cmp(&b.1.name)));
        if matches.is_empty() {
            Found::Nothing(folders.keys().map(|s| s.to_string()).collect())
        } else {
            Found::Entries(
                matches
                    .into_iter()
                    .take(MOST_FOUND)
                    .map(|(_, e)| e.clone())
                    .collect(),
            )
        }
    }

    /// Have the entries' meanings ready for [`Self::find`], in the background.
    pub fn learn_meanings(&self) {
        meaning::learn(self.meanings());
    }

    /// The entries nearest to `what` by meaning, in any language; a word of
    /// `what` in an entry counts a little. There is always a nearest one, so
    /// the answer says it may not fit. `None` while the meanings are not
    /// ready: the words decide.
    async fn nearest(&self, what: &str) -> Option<Vec<Entry>> {
        let near = meaning::nearness(what, &self.meanings()).await?;
        let mut ranked: Vec<(f32, &Entry)> = near
            .into_iter()
            .zip(&self.entries)
            .map(|(near, e)| (near + WORD_WEIGHT * word_score(what, e) as f32, e))
            .collect();
        ranked.sort_by(|a, b| b.0.total_cmp(&a.0));
        Some(ranked.into_iter().take(MOST_FOUND).map(|(_, e)| e.clone()).collect())
    }

    fn meanings(&self) -> Vec<String> {
        let text = |e: &Entry| format!("{}: {}", e.name, e.description.chars().take(400).collect::<String>());
        self.entries.iter().map(text).collect()
    }

    pub fn call(&self, name: &str, args: Value) -> Result<(String, Value), String> {
        let Some(e) = self.entries.iter().find(|e| e.name == name).or_else(|| {
            self.entries
                .iter()
                .find(|e| e.name.eq_ignore_ascii_case(name))
        }) else {
            let words = name_words(name);
            let mut nearest: Vec<_> = self
                .entries
                .iter()
                .map(|e| {
                    let entry_words = name_words(&e.name);
                    let shared = words.iter().filter(|w| entry_words.contains(w)).count();
                    let same_folder = name
                        .split('/')
                        .next()
                        .is_some_and(|f| e.folder.eq_ignore_ascii_case(f));
                    (shared, same_folder, &e.name)
                })
                .collect();
            nearest.sort_by(|a, b| {
                b.0.cmp(&a.0)
                    .then_with(|| b.1.cmp(&a.1))
                    .then_with(|| a.2.cmp(b.2))
            });
            let near = nearest
                .iter()
                .take(5)
                .map(|(_, _, n)| n.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            return Err(format!("Unknown entry {name}. Nearest: {near}"));
        };
        let args = match args {
            Value::String(s) => {
                serde_json::from_str(&s).map_err(|e| format!("Invalid JSON arguments: {e}"))?
            }
            v => v,
        };
        if !args.is_object() {
            return Err("Arguments must be an object".into());
        }
        if let Some(required) = e.schema["required"].as_array() {
            if required
                .iter()
                .filter_map(Value::as_str)
                .any(|key| args.get(key).is_none())
            {
                return Err(format!(
                    "Missing required arguments. Arguments: {}",
                    e.schema
                ));
            }
        }
        Ok(match &e.kind {
            Kind::Tool => (e.name.clone(), args),
            Kind::Action { app, action } => (
                "AppTool".into(),
                json!({"app":app,"tool":action,"args":args}),
            ),
            Kind::Open { app } => {
                let mut a = args;
                a["skill"] = json!(app);
                ("RunApp".into(), a)
            }
            Kind::Skill { skill } => {
                let mut a = args;
                a["skill"] = json!(skill);
                ("Skill".into(), a)
            }
        })
    }
}

fn name_words(name: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    for c in name.chars() {
        if c == '/' || c == '_' || (c.is_uppercase() && !word.is_empty()) {
            if !word.is_empty() {
                words.push(std::mem::take(&mut word));
            }
        }
        if c != '/' && c != '_' {
            word.extend(c.to_lowercase());
        }
    }
    if !word.is_empty() {
        words.push(word);
    }
    words
}

fn word_score(what: &str, entry: &Entry) -> usize {
    let text = format!("{} {}", entry.name, entry.description).to_lowercase();
    what.to_lowercase()
        .split_whitespace()
        .filter(|w| text.contains(w))
        .count()
}

#[cfg(test)]
mod tests;
