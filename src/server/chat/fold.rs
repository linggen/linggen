//! A person's messages sent while an agent's turn runs join that turn at its
//! next step, as Claude Code folds what is typed while it works into the
//! running turn (`doc/session.md` § Message queue). Until a step takes a
//! message in it stays in the queue, editable and removable.
//!
//! Each queued message waits here beside its own turn task, which holds what
//! showing it needs (sender, via, pictures). A step asks every message ready
//! for its turn, in order; each one takes itself off the queue, shows in the
//! chat, and hands its words back — or nothing, when the person removed it.
//! One that is not ready (the skill has every message
//! wait for the whole turn) joins only on Steer.
//!
//! Steer means now: the message is made ready and the running turn's steer
//! signal fires, so what the turn waits on hands off (`engine/steer.rs`).
use crate::engine::steer::SteerSignal;
use crate::engine::InboxMessage;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::oneshot;

/// The reply a waiting message sends back to the step that asked for it.
/// The message carries its own ack: only a step that takes it tells it so.
pub(crate) type Reply = oneshot::Sender<Option<InboxMessage>>;

struct Waiting {
    id: String,
    /// The running turn it is for (`queue_key` of session and agent).
    key: String,
    ready: bool,
    /// Steered and not yet taken: the turn's steer stands for it.
    steered: bool,
    call: oneshot::Sender<Reply>,
}

/// What a Steer did to a native queued message.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Steered {
    /// It is ready, and the running turn was told to take it in now.
    Now,
    /// It no longer waits here.
    Gone,
}

#[derive(Default)]
pub(crate) struct Fold {
    waiting: Mutex<Vec<Waiting>>,
    /// The running turn's steer signal, by its `key`, while it runs.
    signals: Mutex<HashMap<String, Arc<SteerSignal>>>,
}

/// How long a step waits for one message to show itself before going on.
#[cfg(not(test))]
const HANDOVER: Duration = Duration::from_secs(10);
#[cfg(test)]
const HANDOVER: Duration = Duration::from_millis(200);

impl Fold {
    fn waiting(&self) -> std::sync::MutexGuard<'_, Vec<Waiting>> {
        self.waiting
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Wait to be taken into the running turn for `key`. `ready` is false
    /// when the message should wait for the whole turn unless steered.
    pub fn wait(&self, key: &str, id: &str, ready: bool) -> oneshot::Receiver<Reply> {
        let (call, rx) = oneshot::channel();
        self.waiting().push(Waiting {
            id: id.into(),
            key: key.into(),
            ready,
            steered: false,
            call,
        });
        rx
    }

    pub fn forget(&self, id: &str) {
        self.waiting().retain(|w| w.id != id);
    }

    /// The person removed (or took back to edit) a queued message: it stops
    /// waiting, and a Steer it made is withdrawn unless another steered
    /// message still waits for the same turn — else the next step would cut
    /// the reply or move a Bash with nothing to take in.
    pub fn withdraw(&self, id: &str) {
        let key = {
            let mut waiting = self.waiting();
            let Some(at) = waiting.iter().position(|w| w.id == id) else {
                return;
            };
            let gone = waiting.remove(at);
            let still_steered = waiting.iter().any(|w| w.key == gone.key && w.steered);
            if !gone.steered || still_steered {
                return;
            }
            gone.key
        };
        if let Some(signal) = self.signals().get(&key) {
            signal.settle();
        }
    }

    /// Steer: the message joins the running turn now — ready for its next
    /// step, and the turn's signal fired so it gets there without waiting.
    pub fn steer(&self, id: &str) -> Steered {
        let key = {
            let mut waiting = self.waiting();
            let Some(entry) = waiting.iter_mut().find(|w| w.id == id) else {
                return Steered::Gone;
            };
            entry.ready = true;
            entry.steered = true;
            entry.key.clone()
        };
        if let Some(signal) = self.signals().get(&key) {
            signal.fire();
        }
        Steered::Now
    }

    fn signals(&self) -> std::sync::MutexGuard<'_, HashMap<String, Arc<SteerSignal>>> {
        self.signals
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// The turn for `key` starts: a fresh steer signal for it.
    pub fn open_turn(&self, key: &str) -> Arc<SteerSignal> {
        let signal = Arc::new(SteerSignal::default());
        self.signals().insert(key.into(), signal.clone());
        signal
    }

    /// The turn for `key` is over: nothing steers it any more.
    pub fn close_turn(&self, key: &str) {
        self.signals().remove(key);
    }

    /// A step of the turn for `key`: every ready message, in the order sent.
    pub async fn take(&self, key: &str) -> Vec<InboxMessage> {
        let calls: Vec<Waiting> = {
            let mut waiting = self.waiting();
            let (due, keep) = std::mem::take(&mut *waiting)
                .into_iter()
                .partition(|w| w.key == key && w.ready);
            *waiting = keep;
            due
        };
        let mut taken = Vec::new();
        for waiting in calls {
            let (reply, answer) = oneshot::channel();
            if waiting.call.send(reply).is_err() {
                continue;
            }
            match tokio::time::timeout(HANDOVER, answer).await {
                Ok(Ok(Some(message))) => taken.push(message),
                // Removed meanwhile, or its task is gone.
                Ok(_) => {}
                // Too slow: it runs as its own turn; words that arrive now
                // drop with their ack untold. The rest are let go too, to
                // run after it as their own turns, so none overtakes it.
                Err(_) => break,
            }
        }
        taken
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Answer a waiting message's call the way its turn task does.
    fn answer(rx: oneshot::Receiver<Reply>, text: Option<&'static str>) {
        tokio::spawn(async move {
            if let Ok(reply) = rx.await {
                let _ = reply.send(text.map(|t| words(t).0));
            }
        });
    }

    fn words(text: &str) -> (InboxMessage, oneshot::Receiver<()>) {
        let (taken, accepted) = oneshot::channel();
        let message = InboxMessage {
            text: text.into(),
            images: Vec::new(),
            aloud: false,
            unheard: None,
            taken,
        };
        (message, accepted)
    }

    /// A message whose words come after the step stopped waiting is not
    /// taken, and its task learns so: it runs as its own turn. The ones
    /// behind it are let go too, so none runs ahead of it.
    #[tokio::test]
    async fn a_late_handover_runs_as_its_own_turn_first() {
        let fold = Fold::default();
        let slow = fold.wait("s/ling", "1", true);
        let behind = fold.wait("s/ling", "2", true);
        let late = tokio::spawn(async move {
            let reply = slow.await.unwrap();
            tokio::time::sleep(HANDOVER * 2).await;
            let (message, accepted) = words("late");
            // The step's receiver is gone, or holds it unread and drops it.
            let sent = reply.send(Some(message)).is_ok();
            (sent, accepted.await.is_ok())
        });
        assert!(fold.take("s/ling").await.is_empty());
        assert!(
            behind.await.is_err(),
            "the one behind is let go to run as its own turn"
        );
        let (_, taken) = late.await.unwrap();
        assert!(!taken, "a late message is never taken");
    }

    #[tokio::test]
    async fn a_step_takes_ready_messages_for_its_turn_in_order() {
        let fold = Fold::default();
        answer(fold.wait("s/ling", "1", true), Some("first"));
        answer(fold.wait("s/yinyue", "2", true), Some("for another member"));
        answer(fold.wait("s/ling", "3", false), Some("waits for the turn"));
        answer(fold.wait("s/ling", "4", true), None); // removed meanwhile
        answer(fold.wait("s/ling", "5", true), Some("second"));
        let words: Vec<String> = fold
            .take("s/ling")
            .await
            .into_iter()
            .map(|m| m.text)
            .collect();
        assert_eq!(words, ["first", "second"]);
        assert!(
            fold.take("s/ling").await.is_empty(),
            "a message is taken once"
        );

        answer(fold.wait("s/ling", "6", true), Some("third"));
        assert_eq!(fold.steer("6"), Steered::Now);
        assert_eq!(fold.steer("3"), Steered::Now);
        let words: Vec<String> = fold
            .take("s/ling")
            .await
            .into_iter()
            .map(|m| m.text)
            .collect();
        assert_eq!(words, ["waits for the turn", "third"]);
        assert_eq!(
            fold.steer("3"),
            Steered::Gone,
            "a taken message no longer waits"
        );
    }

    /// Steer fires the running turn's signal, whether the message waited
    /// for the whole turn or for the next step; a turn not running has none.
    #[test]
    fn steer_tells_the_running_turn_to_take_it_now() {
        let fold = Fold::default();
        let _ready = fold.wait("s/ling", "1", true);
        let _waits = fold.wait("s/ling", "2", false);
        assert_eq!(
            fold.steer("1"),
            Steered::Now,
            "no turn running: it is just ready"
        );
        let signal = fold.open_turn("s/ling");
        let other = fold.open_turn("s/yinyue");
        assert_eq!(fold.steer("1"), Steered::Now);
        assert!(signal.pending());
        signal.settle();
        assert_eq!(fold.steer("2"), Steered::Now);
        assert!(
            signal.pending(),
            "a message that waited for the turn steers too"
        );
        assert!(!other.pending(), "another member's turn is left alone");
        fold.close_turn("s/ling");
        assert_eq!(fold.steer("9"), Steered::Gone);
    }

    /// A removed steered message withdraws its Steer; one still waiting
    /// keeps it, and removing an unsteered one changes nothing.
    #[test]
    fn removing_a_steered_message_withdraws_its_steer_unless_another_waits() {
        let fold = Fold::default();
        let signal = fold.open_turn("s/ling");
        let _a = fold.wait("s/ling", "a", true);
        let _b = fold.wait("s/ling", "b", true);
        let _c = fold.wait("s/ling", "c", true);
        fold.steer("a");
        fold.steer("b");
        fold.withdraw("a");
        assert!(signal.pending(), "b is still steered and waiting");
        fold.withdraw("c");
        assert!(signal.pending(), "an unsteered message leaves the steer be");
        fold.withdraw("b");
        assert!(!signal.pending(), "nothing steered waits any more");
        assert_eq!(
            fold.steer("a"),
            Steered::Gone,
            "a withdrawn message no longer waits"
        );
    }
}
