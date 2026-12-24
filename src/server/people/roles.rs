//! Household roles: named permission bundles assigned to people (`server::people`).
//!
//! Authorization always reads a role's fields (`level`, `apps`, `models`,
//! `daily_tokens`) — never its display `name`.

use serde::{Deserialize, Serialize};

use crate::engine::permission::PermissionMode;
use crate::server::person::MOST_FOR_ANOTHER;

/// The preset role id new, unassigned members fall back to.
pub(crate) const DEFAULT_ROLE_ID: &str = "guest";

/// How gated actions run under a role: ask first, or run automatically.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum RoleMode {
    #[default]
    Ask,
    Auto,
}

/// One configurable household role.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Role {
    #[serde(default)]
    pub id: String,
    pub name: String,
    pub level: PermissionMode,
    /// Apps the role grants; `None` means all per-account apps not kept by the owner.
    #[serde(default = "no_apps")]
    pub apps: Option<Vec<String>>,
    /// Models of this Mac turns under this role may run on.
    #[serde(default)]
    pub models: Vec<String>,
    /// Daily token budget on this Mac's models; `None` means no limit.
    #[serde(default)]
    pub daily_tokens: Option<u64>,
    #[serde(default)]
    pub default_mode: RoleMode,
    #[serde(default)]
    pub maximum_mode: RoleMode,
}

fn no_apps() -> Option<Vec<String>> { Some(Vec::new()) }

/// The editable preset roles seeded for new households and legacy v1 files.
/// Each starts on Linggen Cloud's model, so a new member can chat at once.
pub(crate) fn default_roles() -> Vec<Role> {
    let cloud = || vec![crate::provider::models::LINGGEN_CLOUD_MODEL_ID.to_string()];
    vec![
        Role {
            id: DEFAULT_ROLE_ID.to_string(),
            name: "Guest".to_string(),
            level: PermissionMode::Chat,
            apps: Some(vec!["lingjing".to_string(), "dj".to_string()]),
            models: cloud(),
            daily_tokens: None,
            default_mode: RoleMode::Ask,
            maximum_mode: RoleMode::Ask,
        },
        Role {
            id: "family".to_string(),
            name: "Family".to_string(),
            level: PermissionMode::Chat,
            apps: Some(Vec::new()),
            models: cloud(),
            daily_tokens: None,
            default_mode: RoleMode::Auto,
            maximum_mode: RoleMode::Auto,
        },
    ]
}

/// The Guest of a file kept while a new household's had Lingjing alone:
/// exactly that, unedited, becomes the present default.
pub(super) fn bring_guest_up(roles: &mut [Role]) {
    let Some(now) = default_roles().into_iter().find(|r| r.id == DEFAULT_ROLE_ID) else {
        return;
    };
    let before = Role {
        apps: Some(vec!["lingjing".to_string()]),
        ..now.clone()
    };
    if let Some(guest) = roles.iter_mut().find(|r| **r == before) {
        *guest = now;
    }
}

/// Validate and normalize a role's mutable fields.
pub(crate) fn normalize_role(mut role: Role, tidy: fn(Vec<String>) -> Vec<String>) -> Result<Role, &'static str> {
    let name = role.name.trim().to_string();
    if name.is_empty() {
        return Err("role name cannot be empty");
    }
    if role.level > MOST_FOR_ANOTHER {
        return Err("admin is the owner's own; set chat, read or edit");
    }
    if role.default_mode > role.maximum_mode {
        return Err("default_mode cannot exceed maximum_mode");
    }
    role.name = name;
    role.apps = role.apps.map(tidy);
    role.models = tidy(role.models);
    Ok(role)
}

/// Generate a fresh role id that does not collide with any existing role.
pub(crate) fn next_role_id(existing: &[Role]) -> String {
    loop {
        let short = &uuid::Uuid::new_v4().simple().to_string()[..8];
        let id = format!("role-{short}");
        if !existing.iter().any(|r| r.id == id) {
            return id;
        }
    }
}

/// Create (`id == ""`) or update (non-empty `id`) a role in `roles`.
pub(crate) fn save_role(
    roles: &mut Vec<Role>,
    role: Role,
    tidy: fn(Vec<String>) -> Vec<String>,
) -> Result<Role, &'static str> {
    let raw_id = role.id.clone();
    let mut clean = normalize_role(role, tidy)?;
    if roles.iter().any(|r| r.id != clean.id && r.name.trim().to_lowercase() == clean.name.to_lowercase()) {
        return Err("A role with this name already exists.");
    }
    if raw_id.is_empty() {
        clean.id = next_role_id(roles);
        roles.push(clean.clone());
        return Ok(clean);
    }
    let trimmed_id = raw_id.trim();
    if trimmed_id.is_empty() || trimmed_id != raw_id {
        return Err("invalid role id");
    }
    let Some(slot) = roles.iter_mut().find(|r| r.id == raw_id) else {
        return Err("unknown role");
    };
    *slot = clean.clone();
    Ok(clean)
}

/// Remove role `id` from `roles` if it exists and is not assigned.
pub(crate) fn delete_role(
    roles: &mut Vec<Role>,
    id: &str,
    is_assigned: bool,
) -> Result<(), &'static str> {
    let id = id.trim();
    if id.is_empty() {
        return Err("role id cannot be empty");
    }
    let Some(pos) = roles.iter().position(|r| r.id == id) else {
        return Err("unknown role");
    };
    if id == DEFAULT_ROLE_ID {
        return Err("the fallback role is required for new members");
    }
    if is_assigned {
        return Err("role is assigned to a member");
    }
    roles.remove(pos);
    Ok(())
}
