//! Load once on the blocking pool. The engine starts a background load and
//! warm-up; short-lived local CLI calls keep the lazy load.
//!
//! While the engine warms the model, a call that needs it waits for the
//! warm-up up to [`WARM_WAIT`], then runs; past that bound it is refused with
//! how long memory has been warming. A caller that must never hold its turn
//! (the automatic recall) asks with [`Patience::AnswerNow`] and is refused at
//! once instead. [`Warmup::ready`] is the one place this is decided. A write
//! waits only until the bound counted from the warm-up's start
//! ([`Patience::WaitFromStart`]), then is kept and applied later
//! (`call::kept`).
//!
//! The engine's warm-up does not end on a failure: the first load on a new
//! Mac fetches about 1.2 GB, and one drop of the Wi-Fi left it without memory
//! until a restart. It tries again ([`next_try`]), and until a try succeeds
//! memory is still warming, with the last failure in [`WarmingUp`]'s words.

use anyhow::{Context, Result};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tokio::sync::{watch, OnceCell};

/// How long a call that needs the model waits for its warm-up. Under the MCP
/// door's 25 s (`http::mcp::CALL_TIMEOUT`), leaving 5 s for the embed and the
/// commit after the wait; the owner's Mac warms in about 12 s.
pub const WARM_WAIT: Duration = Duration::from_secs(20);

/// Whether a call that needs the model waits for its warm-up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Patience {
    /// Wait up to the warm-up's bound, then run (or be refused).
    WaitForWarmup,
    /// Refused at once while warming: a caller that must never hold a turn.
    AnswerNow,
    /// Wait only until the bound counted from the warm-up's start, and never
    /// longer than `at_most` (what the caller waits): a write, which past
    /// that is kept for later (`call::kept`) — on a new Mac, fetching the
    /// model for minutes, it does not hold every turn.
    WaitFromStart { at_most: Duration },
}

/// The pause after the `failed`th try in a row: 15 s, doubling to 5 minutes.
pub(crate) fn next_try(failed: u32) -> Duration {
    Duration::from_secs(15 << failed.saturating_sub(1).min(5)).min(Duration::from_secs(300))
}

type Outcome<T> = Option<Result<Arc<T>, String>>;

struct Warmup<T> {
    started: Instant,
    /// The bound a waiting call waits for this warm-up.
    wait: Duration,
    result: watch::Sender<Outcome<T>>,
    /// Why the last try failed, while another is to come.
    failed: Mutex<Option<String>>,
}

impl<T> Warmup<T> {
    /// The model once warm; a waiting caller waits up to the bound for it.
    async fn ready(&self, patience: Patience) -> Result<Arc<T>> {
        let bound = match patience {
            Patience::WaitForWarmup => self.wait,
            Patience::AnswerNow => Duration::ZERO,
            Patience::WaitFromStart { at_most } => {
                self.wait.saturating_sub(self.started.elapsed()).min(at_most)
            }
        };
        let mut done = self.result.subscribe();
        // `wait_for` looks at the current value first, so a zero bound
        // still answers from a finished warm-up.
        let _ = tokio::time::timeout(bound, done.wait_for(Option::is_some)).await;
        let outcome = done.borrow();
        match &*outcome {
            Some(Ok(model)) => Ok(Arc::clone(model)),
            Some(Err(error)) => Err(anyhow::anyhow!(error.clone())),
            None => Err(WarmingUp { elapsed: self.started.elapsed(), failed: self.failed.lock().unwrap().clone() }.into()),
        }
    }
}

/// The model has not yet completed its first inference.
#[derive(Debug)]
pub(crate) struct WarmingUp {
    elapsed: Duration,
    /// Why the last try failed; another is to come ([`next_try`]).
    failed: Option<String>,
}

impl std::fmt::Display for WarmingUp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Memory is warming up ({:.1}s elapsed", self.elapsed.as_secs_f64())?;
        if let Some(why) = &self.failed {
            write!(f, "; the last try failed, trying again: {why}")?;
        }
        write!(f, ").")
    }
}

impl std::error::Error for WarmingUp {}

pub struct LoadOnce<T> {
    cell: OnceCell<Arc<T>>,
    load: fn() -> Result<T>,
    warmup: OnceLock<Warmup<T>>,
}

impl<T: Send + Sync + 'static> LoadOnce<T> {
    /// Nothing is loaded until the first [`Self::get`].
    pub fn new(load: fn() -> Result<T>) -> Self {
        Self {
            cell: OnceCell::new(),
            load,
            warmup: OnceLock::new(),
        }
    }

    /// Start the background load and first inference before publishing the
    /// hosted store. The model is not exposed until the inference succeeds;
    /// after a try that failed comes the next, `pause` later.
    pub(crate) fn start_warmup(
        self: &Arc<Self>,
        pause: fn(u32) -> Duration,
        probe: fn(&T) -> Result<()>,
    ) -> Option<tokio::task::JoinHandle<()>> {
        self.begin(WARM_WAIT)?;
        let this = Arc::clone(self);
        Some(tokio::spawn(async move {
            let warmup = this.warmup.get().expect("warm-up started");
            for tries in 1.. {
                match this.try_to_warm(probe).await {
                    Ok(model) => return drop(warmup.result.send_replace(Some(Ok(model)))),
                    Err(why) => *warmup.failed.lock().unwrap() = Some(why),
                }
                tokio::time::sleep(pause(tries)).await;
            }
        }))
    }

    /// A warm-up of one try, whose failure stands, with its own bound: for
    /// tests of one that outlasts the bound, or fails.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn start_warmup_once(
        self: &Arc<Self>,
        wait: Duration,
        probe: impl FnOnce(&T) -> Result<()> + Send + 'static,
    ) -> Option<tokio::task::JoinHandle<()>> {
        self.begin(wait)?;
        let this = Arc::clone(self);
        Some(tokio::spawn(async move {
            let ended = this.try_to_warm(probe).await;
            this.warmup.get().expect("warm-up started").result.send_replace(Some(ended));
        }))
    }

    /// `None` when a warm-up was started before.
    fn begin(&self, wait: Duration) -> Option<()> {
        let warmup = Warmup { started: Instant::now(), wait, result: watch::Sender::new(None), failed: Mutex::new(None) };
        self.warmup.set(warmup).ok()
    }

    /// One load and inference, or why it failed.
    async fn try_to_warm(&self, probe: impl FnOnce(&T) -> Result<()> + Send + 'static) -> Result<Arc<T>, String> {
        let (load, began) = (self.load, Instant::now());
        let result = tokio::task::spawn_blocking(move || {
            let model = load().context("loading the embedding model")?;
            let first = Instant::now();
            probe(&model).context("running the first embedding")?;
            Ok::<_, anyhow::Error>((model, first.elapsed()))
        })
        .await
        .context("embedding warm-up worker failed")
        .and_then(|result| result);
        let elapsed_ms = began.elapsed().as_millis() as u64;
        match result {
            Ok((model, first)) => {
                tracing::info!(
                    target: "linggen::memory",
                    elapsed_ms,
                    first_inference_ms = first.as_millis() as u64,
                    "memory: embedder warm"
                );
                Ok(Arc::new(model))
            }
            Err(error) => {
                tracing::warn!(elapsed_ms, "memory: embedding warm-up failed: {error:#}");
                Err(format!("Memory embedding warm-up failed: {error:#}"))
            }
        }
    }

    /// The value, waiting for a warm-up under way ([`Warmup::ready`]); with
    /// none started it loads lazily, and concurrent callers share one load.
    pub async fn get(&self) -> Result<Arc<T>> {
        self.get_with(Patience::WaitForWarmup).await
    }

    /// [`Self::get`], saying whether to wait for a warm-up under way.
    pub async fn get_with(&self, patience: Patience) -> Result<Arc<T>> {
        if let Some(warmup) = self.warmup.get() {
            return warmup.ready(patience).await;
        }
        let load = self.load;
        self.cell
            .get_or_try_init(|| async move {
                tokio::task::spawn_blocking(load)
                    .await
                    .context("loader thread failed")?
                    .context("loading the embedding model")
                    .map(Arc::new)
            })
            .await
            .cloned()
    }

    /// A warm-up under way, as a call that waits as `patience` says meets it
    /// ([`Warmup::ready`]): `None` once it finished (a failed warm-up is the
    /// call's own error to meet) or with none started — nothing is loaded.
    pub(crate) async fn warming(&self, patience: Patience) -> Option<WarmingUp> {
        let warmup = self.warmup.get()?;
        warmup.ready(patience).await.err()?.downcast::<WarmingUp>().ok()
    }

    /// Whether a background warm-up was started (the engine's store) — a
    /// short-lived CLI store has none and loads lazily.
    pub(crate) fn warmup_started(&self) -> bool {
        self.warmup.get().is_some()
    }

    /// Loaded already — without waiting or starting a load.
    pub fn is_ready(&self) -> bool {
        match self.warmup.get() {
            Some(warmup) => matches!(&*warmup.result.borrow(), Some(Ok(_))),
            None => self.cell.initialized(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static LOADS: AtomicUsize = AtomicUsize::new(0);
    fn counted() -> Result<usize> {
        std::thread::sleep(std::time::Duration::from_millis(50));
        Ok(LOADS.fetch_add(1, Ordering::SeqCst) + 1)
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn concurrent_callers_share_one_load() {
        let once = Arc::new(LoadOnce::new(counted));
        assert!(!once.is_ready());
        let mut handles = Vec::new();
        for _ in 0..8 {
            let o = Arc::clone(&once);
            handles.push(tokio::spawn(async move { *o.get().await.unwrap() }));
        }
        for h in handles {
            assert_eq!(h.await.unwrap(), 1);
        }
        assert!(once.is_ready());
        assert_eq!(LOADS.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn the_pause_between_tries_doubles_to_five_minutes() {
        let secs = [1, 2, 3, 4, 5, 6, 60].map(|n| next_try(n).as_secs());
        assert_eq!(secs, [15, 30, 60, 120, 240, 300, 300]);
    }

    static TRIES: AtomicUsize = AtomicUsize::new(0);
    fn fails_once() -> Result<&'static str> {
        if TRIES.fetch_add(1, Ordering::SeqCst) == 0 {
            anyhow::bail!("model not downloadable yet")
        }
        Ok("loaded")
    }

    #[tokio::test]
    async fn a_failed_load_is_retried_by_the_next_caller() {
        let once = LoadOnce::new(fails_once);
        assert!(once.get().await.is_err());
        assert!(!once.is_ready());
        assert_eq!(*once.get().await.unwrap(), "loaded");
        assert!(once.is_ready());
    }
}
