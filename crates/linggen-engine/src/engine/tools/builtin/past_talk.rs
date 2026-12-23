//! past_talk — what was said on an earlier day (`state_fs::past_talk`).

use super::super::{ToolCall, ToolResult, Tools};
use super::Tool;
use crate::engine::permission::PermissionMode;
use crate::state_fs::past_talk::{self, Line};
use crate::state_fs::row_author::is_engine_prompt;
use crate::state_fs::sessions::{ChatMsg, SessionMeta};
use crate::state_fs::{day_session, RowAuthor, SessionStore};
use anyhow::Result;
use async_trait::async_trait;
use chrono::NaiveDate;
use serde::Deserialize;
use serde_json::{json, Value};

#[derive(Deserialize)]
struct Args {
    #[serde(default)]
    day: Option<String>,
    #[serde(default)]
    words: Option<String>,
}

pub struct PastTalkTool;
#[async_trait]
impl Tool for PastTalkTool {
    // The days of the reader's own account (`Tools::days_of`).
    fn reaches_host(&self) -> bool {
        false
    }
    fn name(&self) -> &'static str {
        past_talk::TOOL
    }
    fn aliases(&self) -> &'static [&'static str] {
        &["PastTalk"]
    }
    fn description(&self) -> &'static str {
        past_talk::DESCRIPTION
    }
    fn tier(&self) -> PermissionMode {
        PermissionMode::Read
    }
    fn args_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "day": { "type": "string", "description": past_talk::DAY },
                "words": { "type": "string", "description": past_talk::WORDS }
            }
        })
    }
    fn legacy_schema_entry(&self) -> Value {
        json!({
            "name": past_talk::TOOL,
            "args": { "day": "string?", "words": "string?" },
            "returns": "JSON: the lines said (who, said, day), or which days are kept",
            "notes": "Earlier days of this chat; look here before saying they never told you."
        })
    }
    async fn execute(&self, tools: &Tools, call: ToolCall) -> Result<ToolResult> {
        let answered = |value: Value| Ok(ToolResult::Success(value.to_string()));
        let args: Args = match serde_json::from_value(call.args) {
            Ok(args) => args,
            Err(e) => return answered(json!({ "error": e.to_string() })),
        };
        let Some(person) = tools.days_of() else {
            return answered(json!({ "error": "no days are kept for whoever is asking" }));
        };
        let Some(manager) = tools.get_manager() else {
            return answered(json!({ "error": "no days are kept here" }));
        };
        let store = manager.global_sessions;
        let kept = days_kept(store, person.as_deref());
        answered(past_talk::answer(
            args.day.as_deref(),
            args.words.as_deref(),
            day_session::today(),
            &kept,
            |day| lines_of(store, day, person.as_deref()),
        ))
    }
}

/// The days of `person` kept in `store` (`day_session::id_for`), newest first.
fn days_kept(store: &SessionStore, person: Option<&str>) -> Vec<NaiveDate> {
    let mut days: Vec<NaiveDate> = store
        .list_sessions()
        .unwrap_or_default()
        .iter()
        .filter_map(|meta| {
            day_session::day_in(&meta.id).filter(|day| day_session::id_for(*day, person) == meta.id)
        })
        .collect();
    days.sort_unstable_by(|a, b| b.cmp(a));
    days.dedup();
    days
}

/// What was said in `person`'s day `day`, as its chat shows it.
fn lines_of(store: &SessionStore, day: NaiveDate, person: Option<&str>) -> Vec<Line> {
    let id = day_session::id_for(day, person);
    let Ok(Some(meta)) = store.get_session_meta(&id) else {
        return Vec::new();
    };
    let rows = store.get_chat_history(&id).unwrap_or_default();
    rows.iter().filter_map(|row| said(row, &meta)).collect()
}

/// A row as someone's words; none for a tool's result, the engine's own
/// rows, a prompt it wrote, and a silence.
fn said(row: &ChatMsg, meta: &SessionMeta) -> Option<Line> {
    let who = match row.author() {
        RowAuthor::Person => "them",
        RowAuthor::Agent(id) if id != "memory" => id,
        _ => return None,
    };
    if row.is_observation || is_engine_prompt(&row.from_id, &row.content) {
        return None;
    }
    let words = crate::engine::tool_render::sanitize_message_for_ui(&row.from_id, &row.content)?;
    let words = words.trim();
    let last = words.rsplit("\n\n").next().unwrap_or_default();
    if words.is_empty() || (who != "them" && crate::engine::context::is_silence(last)) {
        return None;
    }
    let place = row.place_in(meta);
    Some(Line {
        who: who.to_string(),
        said: words.to_string(),
        at: (!place.starts_with(':')).then_some(place),
    })
}

#[cfg(test)]
#[path = "past_talk_tests.rs"]
mod tests;
