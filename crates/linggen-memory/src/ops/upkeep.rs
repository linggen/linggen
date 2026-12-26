//! Background storage maintenance — the scheduler half. (Its tick also writes
//! the recall counts, `ops::recalls`, and moves the active tasks nobody has
//! written to for two hours back to todo, `ops::tasks`.)
//!
//! `memory::maintenance` decides *whether* a table needs work; this decides
//! *when* to ask, and runs the pass. It is deliberately part of memory
//! rather than of any caller: memory also serves Claude Code, Codex and
//! OpenClaw, where nobody ever runs a dream and nothing would ever call in.
//! A store that only stays healthy when some other process remembers to
//! maintain it is not maintained.
//!
//! It is also deliberately **silent**. Compaction is storage plumbing, like
//! a WAL checkpoint — there is no decision for the user in it and nothing
//! they could act on, so it never reaches a report, a status line, or a
//! prompt. Silent is not untraceable: every pass logs what it moved, and
//! the disk figure `stats` already publishes simply gets smaller.
//!
//! ## Why a condition and not a calendar
//!
//! Bloat is driven by writes, not by time, so a pure schedule is wrong at
//! both ends: a bulk import can shred the store within an hour of a run,
//! while a quiet month triggers a full rewrite that reclaims nothing.
//! Checking is nearly free — a few thousand `stat` calls — so we check
//! often and act only on the measured condition. Upstream guidance says
//! the same thing, loosely: run "after large writes or on a schedule".

use crate::handle::Memory;
use crate::memory::maintenance::{self, Footprint, Report, PRUNE_OLDER_THAN_DAYS};
use crate::memory::MemoryStore;
use std::sync::Arc;
use std::time::Duration;

/// How often to look.
///
/// Short on purpose. A check that lands while memory is busy does
/// nothing and waits for the next one, so the interval is really "how long
/// a missed window costs" — at an hour, an active day could skip
/// maintenance entirely by never having its one instant fall in a quiet
/// moment. Ten minutes makes catching a genuine lull likely, and the check
/// itself is a directory walk plus two metadata reads.
const CHECK_EVERY: Duration = Duration::from_secs(10 * 60);

/// Wait this long after startup before the first check, so a store that
/// was opened to serve one urgent request answers it first.
const FIRST_CHECK_DELAY: Duration = Duration::from_secs(90);

/// This much without a request is a quiet moment. Compaction holds the
/// table's write lock, so a write that comes meanwhile waits; a quiet
/// moment is the better time for it. Not a condition: a table that is
/// overdue is rewritten in use (`Footprint::due_now`).
const IDLE_FOR: Duration = Duration::from_secs(5 * 60);

/// Spawn the maintenance loop. Returns immediately; the task lives as long
/// as the runtime does and is dropped with it on shutdown.
pub fn spawn(state: Arc<Memory>) {
    tokio::spawn(async move {
        tokio::time::sleep(FIRST_CHECK_DELAY).await;
        let mut ticker = tokio::time::interval(CHECK_EVERY);
        // The first tick fires instantly; we already slept for it.
        ticker.tick().await;
        loop {
            run_if_due(&state).await;
            // After the look at how quiet it is: a count is written as a call.
            crate::ops::recalls::flush(&state).await;
            // Active tasks nobody has written to for 2 h go back to todo.
            crate::ops::tasks::expire_untouched(&state).await;
            ticker.tick().await;
        }
    });
}

/// One evaluation: measure both tables, maintain whichever is due.
///
/// Never returns an error — a failed pass logs and leaves the store exactly
/// as it was. Maintenance falling behind is a slow disk problem; a store
/// that goes down because compaction failed is an outage.
async fn run_if_due(state: &Memory) {
    // Backup expiry is a directory walk, not a table rewrite — it never
    // waits for a lull.
    prune_backups(state).await;

    let quiet = state.idle_for() >= IDLE_FOR;
    for store in [&state.store, &state.episodic] {
        maintain_table(state, store, quiet).await;
    }
}

/// Expire old backups under `memory/backups/` (`memory::backups`).
async fn prune_backups(state: &Memory) {
    let dir = crate::memory::backups::backups_dir(&state.data_dir);
    let now = chrono::Utc::now();
    let pass = tokio::task::spawn_blocking(move || crate::memory::backups::prune(&dir, now));
    match pass.await {
        Ok(removed) if !removed.is_empty() => {
            tracing::info!(
                removed = removed.len(),
                "maintenance: expired backups removed"
            );
        }
        Ok(_) => {}
        Err(e) => tracing::warn!(error = %e, "maintenance: backup expiry failed"),
    }
}

/// Measure one table, and if it is due, compact + prune it.
async fn maintain_table(state: &Memory, store: &Arc<MemoryStore>, quiet: bool) {
    let table = store.table_name().to_string();

    let before = match footprint(state, store).await {
        Some(f) => f,
        None => return,
    };
    if !before.due_now(quiet) {
        tracing::debug!(
            table = %table,
            rows = before.rows,
            fragments = before.fragments,
            quiet,
            "maintenance: not due"
        );
        return;
    }

    tracing::info!(
        table = %table,
        rows = before.rows,
        fragments = before.fragments,
        versions = before.versions,
        mb = before.total_bytes() / 1_048_576,
        "maintenance: starting"
    );

    let began = std::time::Instant::now();
    let prune_older_than = chrono::Duration::days(PRUNE_OLDER_THAN_DAYS);
    if let Err(e) = store.optimize_storage(prune_older_than).await {
        tracing::warn!(table = %table, error = %e, "maintenance: failed");
        return;
    }

    let ms = began.elapsed().as_millis() as u64;
    let Some(after) = footprint(state, store).await else {
        tracing::info!(table = %table, ms, "maintenance: done");
        return;
    };
    let report = Report { before, after };
    tracing::info!(table = %table, ms, "maintenance: done — {report}");
}

/// Current footprint of a table, or `None` if it can't be read — in which
/// case we decline to act rather than guess at whether a rewrite is safe.
async fn footprint(state: &Memory, store: &Arc<MemoryStore>) -> Option<Footprint> {
    let rows = match store.count().await {
        Ok(n) => n,
        Err(e) => {
            tracing::warn!(error = %e, "maintenance: could not count rows");
            return None;
        }
    };
    let (fragments, small) = match store.fragment_stats().await {
        Ok(s) => s,
        Err(e) => {
            tracing::warn!(error = %e, "maintenance: could not read fragment stats");
            return None;
        }
    };
    Some(maintenance::measure(
        &state.data_dir,
        store.table_name(),
        rows as u64,
        fragments as u64,
        small as u64,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::{Memory as Row, MemoryType, Origin};

    async fn write_one_by_one(store: &MemoryStore, rows: usize) {
        for i in 0..rows {
            let mut row = Row::new(format!("row {i}"), MemoryType::Fact, Origin::Agent);
            row.vector = Some((0..crate::memory::VECTOR_DIM as usize).map(|d| ((i * 31 + d) % 97) as f32).collect());
            store.insert(&[row]).await.unwrap();
        }
    }

    async fn small(store: &MemoryStore) -> usize {
        store.fragment_stats().await.unwrap().1
    }

    /// A store asked something every moment is still compacted: left alone
    /// while it is only due, rewritten once it is overdue, every row kept.
    #[tokio::test]
    async fn a_store_never_quiet_is_still_compacted() {
        let dir = tempfile::tempdir().unwrap();
        let state = crate::handle::scratch_state(dir.path(), "127.0.0.1:9".parse().unwrap()).await;

        write_one_by_one(&state.episodic, 100).await;
        state.mark_request();
        run_if_due(&state).await;
        assert!(small(&state.episodic).await >= 100, "in use and only due: it waits");

        write_one_by_one(&state.episodic, 200).await;
        state.mark_request();
        run_if_due(&state).await;
        assert!(small(&state.episodic).await < 10, "overdue: it no longer waits");
        assert_eq!(state.episodic.count().await.unwrap(), 300);
    }
}
