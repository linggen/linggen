//! The summaries of an older store made to mean what one means now, once,
//! beside the engine's first answers after it opened the store.
//!
//! Until 2026-12 a row was in its directory's index by a flag, and a row
//! outside it could have a summary too. Now the summary says it
//! (`memory::index`), so the summaries of rows that are not in the index go,
//! and a row in it that has none gets the line the index showed for it. The
//! two statements are the store's (`MemoryStore::settle_summaries`); the
//! engine keeps a copy of the store from before a new version first opened
//! it (`hosted::backup_once`).
//!
//! Nothing waits for it: rows read the same before and after, since a
//! summary is believed only where the flag stands. A store knows it is done
//! by holding no such row. That also covers a store an older build wrote in
//! again, and one the move was cut short in: the next open does the rest.

use crate::handle::Memory;

/// Only for a store that is its own: a replica's rows come with the pull.
/// What fails is said in the log and tried again at the next open.
pub(crate) async fn run(state: &Memory) {
    if state.replica.role() == crate::replica::state::Role::Replica {
        return;
    }
    for store in [&state.store, &state.episodic] {
        let table = store.table_name();
        match store.settle_summaries().await {
            Ok((0, 0)) => {}
            Ok((cleared, named)) => tracing::info!(
                "memory: {table}: {cleared} summaries of rows outside the index cleared, {named} rows in it given one"
            ),
            Err(e) => tracing::warn!("memory: {table}: old summaries stay until the next open: {e:#}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::{MemoryType, Origin};
    use serde_json::json;

    /// A replica's copy is its primary's to change, and the index of both
    /// is the same with the move done or not.
    #[tokio::test]
    async fn a_replicas_store_is_left_alone_and_shows_the_same_index() {
        let dir = tempfile::tempdir().unwrap();
        let state = crate::hosted::open_quiet_fake(dir.path(), String::new()).await.unwrap();
        for (content, summary, flag) in [("a note", Some("a note's line"), false), ("a rule", None, true)] {
            let row = crate::memory::Memory::new(content, MemoryType::Fact, Origin::User);
            state.store.insert(std::slice::from_ref(&row)).await.unwrap();
            state.store.as_an_older_build(&row.id, summary, flag).await;
        }
        let index = || async {
            let rows = state.call(&crate::Who::Owner, "list", json!({"indexed": true})).await.unwrap().into_result().unwrap();
            let lines: Vec<String> = rows.as_array().unwrap().iter().map(|r| r["summary"].as_str().unwrap().to_string()).collect();
            lines
        };
        state.replica.update(|f| f.primary = Some("http://127.0.0.1:9".into()));
        run(&state).await;
        assert_eq!(index().await, ["a rule"]);
        assert_eq!(state.store.settle_summaries().await.unwrap(), (1, 1), "untouched until now");
        assert_eq!(index().await, ["a rule"]);
    }

    #[tokio::test]
    async fn both_tables_are_done_once() {
        let dir = tempfile::tempdir().unwrap();
        let state = crate::hosted::open_quiet_fake(dir.path(), String::new()).await.unwrap();
        for store in [&state.store, &state.episodic] {
            let row = crate::memory::Memory::new("a note", MemoryType::Fact, Origin::User);
            store.insert(std::slice::from_ref(&row)).await.unwrap();
            store.as_an_older_build(&row.id, Some("a note's line"), false).await;
        }
        run(&state).await;
        for store in [&state.store, &state.episodic] {
            assert_eq!(store.settle_summaries().await.unwrap(), (0, 0));
        }
    }
}
