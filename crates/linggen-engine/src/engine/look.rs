//! A look: a turn of Ling's text side beside a live talk, started by the
//! talk's watch alone (`server::live_talk::watch`, the one starter of a
//! turn beside the talk). The turn carries it in its settings
//! (`TurnSettings::look`); its presence says the turn is a look, and through
//! it the engine reads what the talk holds while the look runs.
//!
//! What it is read for: at a practice place (`Skill::practice`,
//! `memory-scan: false`), a look writes memory only while her voice's own
//! `remember` ask is open (`tools::memory_mcp`, the one place that decides).
//! The talk's asks are the server's record, so it is asked at the moment of
//! the write: an ask may join a look that is already running.

use async_trait::async_trait;
use std::sync::Arc;

/// What a look reads of its talk.
#[async_trait]
pub trait TalkAsks: Send + Sync {
    /// Her voice asked her text side to keep something (`text_side`
    /// `remember`), and that ask is still open: not dropped, not yet
    /// answered.
    async fn remember_is_open(&self) -> bool;
}

/// The talk beside a look, as its turn's settings carry it.
#[derive(Clone)]
pub struct Look(pub Arc<dyn TalkAsks>);

impl Look {
    /// Whether a `remember` ask of her voice's is open now.
    pub async fn remember_is_open(&self) -> bool {
        self.0.remember_is_open().await
    }
}

impl std::fmt::Debug for Look {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Look")
    }
}

/// The same talk: one handle, compared by what it points to.
impl PartialEq for Look {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for Look {}
