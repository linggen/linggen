//! Whether a session is Ling's own talk with the person, or work in a folder
//! (doc/memory-spec.md § Decided 2026-12-23: which task is brought up). In
//! her talk a task comes up at three moments only — the talk touches it, its
//! day is near, the person asks — and nobody is sent to the next todo. At
//! work in a folder that folder's tasks are named, as in the coding hosts.
//! Decided here for both readers: the turn's recall (`server::chat::runtime`)
//! and the prompt's memory block (`prompt::owner_memory`).

use super::types::AgentEngine;
use crate::state_fs::day_session;
use chrono::NaiveDate;

/// Which tasks a turn's recall may name besides the rows it finds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TasksSaid {
    /// None: an app's own recall, held to the app's rows.
    No,
    /// The folder's next todo.
    NextTodo,
    /// Ling's own talk: at a person's turn, the tasks whose day is near on
    /// their day (memory says them once a day). A turn nobody spoke at may
    /// end in silence, so it is told none and the day is not spent on it.
    Near(Option<NaiveDate>),
}

impl AgentEngine {
    /// The day's session wherever it stands, and any other chat that stands
    /// in no project. Never a mission, a delegated run or a helper: they work.
    pub(crate) fn own_talk(&self) -> bool {
        let tools = &self.tools.builtins;
        if self.active_mission.is_some() || tools.delegated_session || tools.delegation_depth() > 0
        {
            return false;
        }
        is_own_talk(tools.session_id.as_deref(), &tools.cwd())
    }

    /// This turn was told the tasks whose day is near on `day`.
    pub fn told_near(&mut self, day: NaiveDate) {
        self.near_day = Some(day);
    }

    /// The day this turn was told of, once her reply is out; asked as the
    /// run ends. A turn with no reply keeps nothing, so the next is told.
    pub fn take_near_said(&mut self) -> Option<NaiveDate> {
        let day = self.near_day.take()?;
        let said = self
            .last_assistant_text
            .as_deref()
            .is_some_and(|t| !t.trim().is_empty());
        said.then_some(day)
    }

    /// What this turn's recall of the owner's memory says of their tasks.
    pub fn tasks_said(&self) -> TasksSaid {
        match self.own_talk() {
            true => TasksSaid::Near(self.tools.builtins.person_spoke.then(day_session::today)),
            false => TasksSaid::NextTodo,
        }
    }
}

fn is_own_talk(session: Option<&str>, cwd: &std::path::Path) -> bool {
    session.is_some_and(day_session::is_day_session) || super::tools::memory_root(cwd).is_none()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn a_day_is_her_own_talk_anywhere_and_a_project_session_is_work() {
        let project = Path::new("/opt/alex/proj");
        assert!(is_own_talk(Some("sess-day-2026-12-23"), project));
        assert!(!is_own_talk(Some("sess-abc"), project) && !is_own_talk(None, project));
        assert!(is_own_talk(Some("sess-abc"), &dirs::home_dir().unwrap()));
    }
}
