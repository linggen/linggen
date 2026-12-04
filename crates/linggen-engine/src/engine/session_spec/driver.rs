//! Who drives a turn: how the same session is assembled for a model that
//! writes or for one that speaks (doc/session.md § Typed or spoken). Not
//! another agent or session: the place, memory, the gate and the thread are
//! the same. What it changes is read from the spec's prompt profile
//! (`SessionSpec::profile`), from what is in hand
//! (`AgentEngine::in_hand`), and from what a driver has no way to
//! answer ([`Driver::withholds`]).

use super::SessionSpec;
use serde::{Deserialize, Serialize};

/// Who drives a turn. Never loaded from session metadata.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Driver {
    /// A text model, over the engine's own loop.
    #[default]
    Typed,
    /// A live voice model: its service asks for a call, the engine runs it.
    LiveVoice,
}

impl Driver {
    /// The tools a turn of this driver is never given: a live voice asks
    /// aloud, so it has no question cards and no plan to approve.
    pub(crate) fn withholds(self, tool: &str) -> bool {
        match self {
            Driver::Typed => false,
            Driver::LiveVoice => matches!(
                tool,
                "AskUser" | "answer_prompt" | "EnterPlanMode" | "ExitPlanMode"
            ),
        }
    }
}

impl SessionSpec {
    /// This turn as `driver` drives it, set per turn as the ceiling is:
    /// after [`SessionSpec::typed`], which makes every turn typed.
    pub fn driven_by(mut self, driver: Driver) -> Self {
        self.driver = driver;
        self
    }
}
