//! What a turn's level (`SessionSpec::ceiling`) refuses whatever it is
//! granted, so that the turn is not offered it. Nothing is decided here: the
//! permission gate itself is asked, with every grant there is
//! (`permission::answer_with_every_grant`, `skill::judge`), and it refuses
//! the same call if it is made anyway. A turn under no ceiling — the owner's
//! own — is refused nothing here. Lock:
//! `tests::what_is_offered_is_what_the_gate_lets_through`.

use crate::engine::permission::{
    answer_with_every_grant, ActionClass, PermissionCheckResult, PermissionMode,
};
use crate::engine::skill::{judge, tools::working_folder, Skill};
use crate::engine::skill_tool::SkillToolDef;
use crate::engine::AgentEngine;
use std::collections::HashSet;
use std::path::Path;

/// Whether every call of an app's action of `class`, run in `folder`, is
/// refused under `ceiling`: one that must be asked of the person is too.
fn action_refused(
    (app, tool, class): (&str, &str, ActionClass),
    folder: &Path,
    own_dir: Option<&Path>,
    ceiling: PermissionMode,
) -> bool {
    let session = |needs| answer_with_every_grant(tool, Some(needs), folder, own_dir, ceiling);
    let action = judge::Action {
        app,
        tool,
        class,
        cwd: folder,
    };
    !judge::judge(judge::Asker::Model { session: &session }, &action).is_allow()
}

/// Whether `app`'s action `tool`, called from outside the app, is refused
/// under `ceiling` whatever is granted.
pub(crate) fn action_beyond(
    ceiling: Option<PermissionMode>,
    app: &Skill,
    tool: &SkillToolDef,
) -> bool {
    ceiling.is_some_and(|c| {
        action_refused(
            (&app.name, &tool.name, tool.class),
            &working_folder(app),
            None,
            c,
        )
    })
}

impl AgentEngine {
    /// Whether every call of the tool the engine calls `name` is refused at
    /// this turn's level, whatever the session is granted.
    pub(crate) fn beyond_its_level(&self, name: &str) -> bool {
        let Some(ceiling) = self.session_spec().ceiling else {
            return false;
        };
        // The gate lets a data tool through unasked.
        if self.tools.is_skill_data_tool(name) {
            return false;
        }
        let own_dir = self.session_permissions.own_dir.as_deref();
        let cwd = self.tools.builtins.cwd();
        if let Some(def) = self.tools.skill_tools.get(name) {
            let app = def.skill_name.as_deref().unwrap_or_default();
            return action_refused((app, name, def.class), &cwd, own_dir, ceiling);
        }
        // A tool that names its own path is refused for good only where the
        // always-free scratch folder is; any other is judged where it runs.
        let at = match name {
            "Read" | "Glob" | "Grep" | "Write" | "Edit" | "Bash" => std::env::temp_dir(),
            _ => cwd,
        };
        let refused = |at: &Path| {
            !matches!(
                answer_with_every_grant(name, None, at, own_dir, ceiling),
                PermissionCheckResult::Allowed
            )
        };
        // A listing runs where the turn does, an action where its app does.
        let an_action_runs = || {
            self.skills_here()
                .any(|(app, _)| !self.tools.builtins.offered_here(app).is_empty())
        };
        match name {
            "AppTool" => refused(&at) && !an_action_runs(),
            // Free at every level, but it takes up a skill they were given.
            "Skill" => !self.may_take_up_a_skill(),
            _ => refused(&at),
        }
    }

    /// Whether there is a skill the `Skill` tool would not refuse this turn.
    fn may_take_up_a_skill(&self) -> bool {
        let given = self.cfg.consumer_allowed_skills.as_ref();
        self.installed_skills.iter().any(|skill| {
            given.is_none_or(|names| names.contains(&skill.name))
                && self.tools.builtins.reach_app(&skill.name).is_some()
        })
    }

    /// The names of what this turn may call, where its set is unrestricted
    /// (`allowed` is `None`) and it is held to a level or kept off this
    /// Mac's host all the same; `None` for any other turn.
    pub(crate) fn names_within_its_limits(
        &self,
        allowed: Option<&HashSet<String>>,
    ) -> Option<HashSet<String>> {
        let limited = self.session_spec().ceiling.is_some() || self.someone_elses_mac();
        (allowed.is_none() && limited).then(|| {
            let name = |d: &serde_json::Value| d["function"]["name"].as_str().map(str::to_owned);
            self.callable_tool_definitions(None)
                .iter()
                .filter_map(name)
                .collect()
        })
    }
}

#[cfg(test)]
mod tests;
