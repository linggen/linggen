//! Mission `.md` parser + serializer.
//!
//! The frontmatter mirrors SKILL.md (`description`, `allowed-tools`,
//! `permission`) plus a mission's own fields (`schedule`, `enabled`,
//! `catchup_hours`, `cwd`, `agent`, `kickoff`). A key it does not know is
//! ignored, and gone at the next save.

use crate::engine::mission::record::{Mission, MissionPermission, MISSION_AGENT_ID};
use crate::extensions::frontmatter::split as split_frontmatter;
use anyhow::Result;
use serde::{Deserialize, Serialize};

/// YAML frontmatter for a `mission.md` file. Internal to the parser — the engine consumes `Mission`.
#[derive(Debug, Serialize, Deserialize, Clone, Default)]
struct MissionFrontmatter {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    description: String,

    #[serde(default)]
    schedule: String,
    #[serde(default)]
    enabled: bool,
    #[serde(
        rename = "catchup_hours",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    catchup_hours: Option<u64>,
    #[serde(rename = "run-if", default, skip_serializing_if = "Option::is_none")]
    run_if: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    prepare: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    agent: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    kickoff: Vec<String>,

    #[serde(rename = "kickoff-day", default, skip_serializing_if = "Vec::is_empty")]
    kickoff_day: Vec<String>,

    #[serde(
        rename = "kickoff-attended",
        default,
        skip_serializing_if = "Vec::is_empty"
    )]
    kickoff_attended: Vec<String>,

    #[serde(
        rename = "kickoff-stop",
        default,
        skip_serializing_if = "Vec::is_empty"
    )]
    kickoff_stop: Vec<String>,

    #[serde(
        rename = "kickoff-fresh",
        default,
        skip_serializing_if = "std::ops::Not::not"
    )]
    kickoff_fresh: bool,

    #[serde(
        rename = "kickoff-then",
        default,
        skip_serializing_if = "std::collections::BTreeMap::is_empty"
    )]
    kickoff_then: std::collections::BTreeMap<String, Vec<String>>,

    #[serde(
        rename = "allowed-tools",
        default,
        skip_serializing_if = "Vec::is_empty"
    )]
    allowed_tools: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    permission: Option<MissionPermission>,

    #[serde(default, skip_serializing_if = "is_zero")]
    created_at: u64,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

/// Parse a mission `.md` file.
pub(crate) fn parse_mission_md(id: &str, content: &str) -> Result<Mission> {
    let id = id.to_string();
    let (yaml_opt, body_raw) = split_frontmatter(content);
    let body = body_raw.trim_start_matches('\n').trim_end().to_string();

    let Some(yaml) = yaml_opt else {
        return Ok(default_mission(id, content.to_string()));
    };

    let fm: MissionFrontmatter = serde_norway::from_str(yaml)
        .map_err(|e| anyhow::anyhow!("Bad frontmatter in {}: {}", id, e))?;

    Ok(Mission {
        id: id.clone(),
        name: fm.name.clone().or_else(|| Some(id_to_display_name(&id))),
        description: fm.description,
        schedule: fm.schedule,
        enabled: fm.enabled,
        catchup_hours: fm.catchup_hours,
        run_if: fm.run_if,
        prepare: fm.prepare,
        cwd: fm.cwd,
        model: fm.model,
        kickoff: fm.kickoff,
        kickoff_day: fm.kickoff_day,
        kickoff_attended: fm.kickoff_attended,
        kickoff_stop: fm.kickoff_stop,
        kickoff_fresh: fm.kickoff_fresh,
        kickoff_then: fm.kickoff_then,
        allowed_tools: fm.allowed_tools,
        permission: fm.permission,
        prompt: body,
        agent_id: fm.agent.unwrap_or_else(|| MISSION_AGENT_ID.to_string()),
        skill: None,
        created_at: fm.created_at,
    })
}

fn default_mission(id: String, prompt: String) -> Mission {
    Mission {
        name: Some(id_to_display_name(&id)),
        id,
        description: String::new(),
        schedule: String::new(),
        enabled: false,
        catchup_hours: None,
        run_if: None,
        prepare: Vec::new(),
        cwd: None,
        model: None,
        kickoff: Vec::new(),
        kickoff_day: Vec::new(),
        kickoff_attended: Vec::new(),
        kickoff_stop: Vec::new(),
        kickoff_fresh: false,
        kickoff_then: Default::default(),
        allowed_tools: Vec::new(),
        permission: None,
        prompt,
        agent_id: MISSION_AGENT_ID.to_string(),
        skill: None,
        created_at: 0,
    }
}

/// Convert a mission to its `.md` file content.
/// `agent:` is omitted from the frontmatter when it's the default
/// (`MISSION_AGENT_ID`) — keeps mission.md files clean for the
/// common case.
pub(super) fn mission_to_md(mission: &Mission) -> String {
    let agent_fm = if mission.agent_id == MISSION_AGENT_ID {
        None
    } else {
        Some(mission.agent_id.clone())
    };
    let fm = MissionFrontmatter {
        name: mission.name.clone(),
        description: mission.description.clone(),
        schedule: mission.schedule.clone(),
        enabled: mission.enabled,
        catchup_hours: mission.catchup_hours,
        run_if: mission.run_if.clone(),
        prepare: mission.prepare.clone(),
        cwd: mission.cwd.clone(),
        model: mission.model.clone(),
        agent: agent_fm,
        kickoff: mission.kickoff.clone(),
        kickoff_day: mission.kickoff_day.clone(),
        kickoff_attended: mission.kickoff_attended.clone(),
        kickoff_stop: mission.kickoff_stop.clone(),
        kickoff_fresh: mission.kickoff_fresh,
        kickoff_then: mission.kickoff_then.clone(),
        allowed_tools: mission.allowed_tools.clone(),
        permission: mission.permission.clone(),
        created_at: mission.created_at,
    };
    let yaml = serde_norway::to_string(&fm).unwrap_or_default();
    format!("---\n{}---\n\n{}\n", yaml, mission.prompt)
}

/// Convert id like "daily-code-review" to "Daily Code Review".
pub(super) fn id_to_display_name(id: &str) -> String {
    id.split('-')
        .map(|word| {
            let mut chars = word.chars();
            match chars.next() {
                None => String::new(),
                Some(c) => c.to_uppercase().to_string() + &chars.collect::<String>(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Sanitize a name to a safe filename (lowercase, hyphens, no
/// special chars). Collapses runs of hyphens; trims leading/trailing.
pub(super) fn name_to_filename(name: &str) -> String {
    let sanitized: String = name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() {
                c.to_lowercase().next().unwrap_or(c)
            } else {
                '-'
            }
        })
        .collect();
    let mut result = String::new();
    let mut prev_hyphen = false;
    for c in sanitized.chars() {
        if c == '-' {
            if !prev_hyphen {
                result.push('-');
            }
            prev_hyphen = true;
        } else {
            result.push(c);
            prev_hyphen = false;
        }
    }
    result.trim_matches('-').to_string()
}
