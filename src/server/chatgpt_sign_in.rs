//! The ChatGPT sign-in in progress: at most one, and this alone starts and
//! ends it. A sign-in waits on the person's browser for minutes, then saves
//! its tokens — so whoever signs out ends it first (`stop`), or the account
//! they removed comes back by itself.

use std::future::Future;
use std::sync::Mutex;

use tokio::task::JoinHandle;

use crate::util::LockExt;

#[derive(Default)]
pub struct ChatGptSignIn {
    task: Mutex<Option<JoinHandle<()>>>,
}

impl ChatGptSignIn {
    /// Run `flow` as the sign-in in progress. One already running ends
    /// first, its callback port freed: two at once answer each other's
    /// browser ("State mismatch").
    pub fn start(&self, flow: impl Future<Output = ()> + Send + 'static) {
        let mut task = self.task.lock_ok();
        let prior = task.take();
        *task = Some(tokio::spawn(async move {
            if let Some(prior) = prior {
                end(prior).await;
            }
            flow.await;
        }));
    }

    /// End the sign-in in progress, if any. Once this returns it saves
    /// nothing more.
    pub async fn stop(&self) {
        let running = self.task.lock_ok().take();
        if let Some(running) = running {
            end(running).await;
        }
    }

    pub fn running(&self) -> bool {
        self.task
            .lock_ok()
            .as_ref()
            .is_some_and(|t| !t.is_finished())
    }
}

/// Aborted, and waited for: an abort alone lets the flow finish the step it
/// is on.
async fn end(task: JoinHandle<()>) {
    task.abort();
    let _ = task.await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::time::Duration;

    /// A sign-in that saves (`saved`) once its browser answers (`answer`).
    fn flow(
        saved: &Arc<AtomicUsize>,
        answer: &Arc<tokio::sync::Notify>,
    ) -> impl Future<Output = ()> {
        let (saved, answer) = (saved.clone(), answer.clone());
        async move {
            answer.notified().await;
            saved.fetch_add(1, Ordering::SeqCst);
        }
    }

    #[tokio::test]
    async fn a_stopped_sign_in_saves_nothing_when_the_browser_answers_later() {
        let (saved, answer) = (
            Arc::new(AtomicUsize::new(0)),
            Arc::new(tokio::sync::Notify::new()),
        );
        let sign_in = ChatGptSignIn::default();
        sign_in.start(flow(&saved, &answer));
        tokio::task::yield_now().await;
        assert!(sign_in.running());
        sign_in.stop().await;
        assert!(!sign_in.running());
        answer.notify_one();
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(saved.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn a_second_sign_in_ends_the_first() {
        let (saved, first, second) = (
            Arc::new(AtomicUsize::new(0)),
            Arc::new(tokio::sync::Notify::new()),
            Arc::new(tokio::sync::Notify::new()),
        );
        let sign_in = ChatGptSignIn::default();
        sign_in.start(flow(&saved, &first));
        tokio::task::yield_now().await;
        sign_in.start(flow(&saved, &second));
        first.notify_one();
        second.notify_one();
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(saved.load(Ordering::SeqCst), 1, "only the second one saved");
        assert!(!sign_in.running());
    }

    /// The lock: signing out ends the sign-in in progress before it forgets
    /// the tokens, and no other route forgets them.
    #[test]
    fn signing_out_ends_the_sign_in_first() {
        let providers = include_str!("api/providers.rs");
        let from = providers
            .find("async fn sign_out_chatgpt")
            .expect("the one sign-out");
        let body = &providers[from..];
        let body = &body[..body.find("\n}\n").unwrap()];
        let stop = body
            .find("chatgpt_sign_in.stop()")
            .expect("ends the sign-in in progress");
        let logout = body.find(".logout()").expect("forgets the tokens");
        assert!(stop < logout);
        let manager = ["CodexAuthManager", "::new()"].concat();
        assert_eq!(providers.matches(manager.as_str()).count(), 1);
        assert!(!include_str!("api/config.rs").contains(manager.as_str()));
    }
}
