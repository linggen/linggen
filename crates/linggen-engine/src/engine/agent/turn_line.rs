//! A session's line of turns: its turn lock, which the text side's turns
//! hold one at a time, and its floor, which a live talk holds
//! (`AgentManager::session_floor`, design-one-agent-many-models § 8).
//!
//! The one place that decides how a turn stands in line beside a talk. A
//! person's typed words, while a talk is open, take the turn lock alone
//! ([`TurnLine::beside_the_talk`]; the chat's door asks): the talk goes on
//! and the text side answers. Every other turn (a page's kickoff, a task's
//! end, Yinyue's, a plan's run, and typed words with no talk open) takes the
//! floor first, then the turn lock, and holds both while it runs
//! ([`TurnLine::lock_owned`]): it waits for a talk to end, no talk opens
//! under it, and with no talk open all keep the one order they came in.
//! Never the turn lock, then the floor: a turn holding the lock while it
//! waits for a talk would hold up typing.

use std::sync::Arc;
use tokio::sync::{Mutex, OwnedMutexGuard, TryLockError};

/// One session's line of turns (`AgentManager::session_turn`).
#[derive(Clone)]
pub struct TurnLine {
    pub(super) floor: Arc<Mutex<()>>,
    pub(super) turn: Arc<Mutex<()>>,
}

/// What a turn holds while it runs: the session's turn lock, and the floor
/// unless it runs beside a live talk.
pub struct HeldTurn {
    _floor: Option<OwnedMutexGuard<()>>,
    _turn: OwnedMutexGuard<()>,
}

impl TurnLine {
    /// The turn's place for any turn but a person's typed words: once no
    /// live talk is open, and the turn before it is done.
    pub async fn lock_owned(self) -> HeldTurn {
        let floor = self.floor.lock_owned().await;
        let turn = self.turn.lock_owned().await;
        HeldTurn {
            _floor: Some(floor),
            _turn: turn,
        }
    }

    /// The turn's place for a person's typed words: once the text side's
    /// turn before it is done, beside a live talk.
    pub async fn beside_the_talk(self) -> HeldTurn {
        let turn = self.turn.lock_owned().await;
        HeldTurn {
            _floor: None,
            _turn: turn,
        }
    }

    /// [`Self::lock_owned`] now, or not at all.
    pub fn try_lock_owned(&self) -> Result<HeldTurn, TryLockError> {
        let floor = self.floor.clone().try_lock_owned()?;
        let turn = self.turn.clone().try_lock_owned()?;
        Ok(HeldTurn {
            _floor: Some(floor),
            _turn: turn,
        })
    }

    /// Whether a turn that waits for a talk could start now.
    pub fn is_free(&self) -> bool {
        self.try_lock_owned().is_ok()
    }

    #[cfg(test)]
    pub(super) fn same_as(&self, other: &TurnLine) -> bool {
        Arc::ptr_eq(&self.turn, &other.turn) && Arc::ptr_eq(&self.floor, &other.floor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn line() -> TurnLine {
        TurnLine {
            floor: Default::default(),
            turn: Default::default(),
        }
    }

    async fn soon<T>(f: impl std::future::Future<Output = T>) -> Option<T> {
        tokio::time::timeout(Duration::from_millis(50), f)
            .await
            .ok()
    }

    /// A typed turn runs beside a talk; every other waits for its end, and
    /// holds the floor while it runs.
    #[tokio::test]
    async fn only_typed_words_run_beside_a_talk() {
        let line = line();
        let talk = line.floor.clone().lock_owned().await;
        assert!(!line.is_free());
        let typed = soon(line.clone().beside_the_talk())
            .await
            .expect("typing runs beside the talk");
        drop(typed);
        assert!(
            soon(line.clone().lock_owned()).await.is_none(),
            "a kickoff waits for the talk"
        );
        drop(talk);
        let kickoff = soon(line.clone().lock_owned())
            .await
            .expect("after the talk");
        assert!(
            line.floor.clone().try_lock_owned().is_err(),
            "no talk opens under it"
        );
        assert!(line.turn.try_lock().is_err());
        drop(kickoff);
        assert!(line.is_free());
    }
}
