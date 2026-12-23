//! `recalled`: how often a row was handed to a model. The store counts it
//! itself, for every host; nobody sends a count after the fact.
//!
//! Told apart in one place, `ops::memory::read::search` ([`note`]): every
//! row a search answers with is counted, unless the caller says the search
//! is no recall (`uncounted`). Searches are what the automatic recall of a
//! turn and an agent's own look-ups are, on this Mac, on a phone and in
//! another agent's tool, so a host that says nothing is counted. The few
//! that are no recall are ours and say so: a person looking (the settings
//! page, the command line) and the memory agent's own reading for the
//! dream, the scan and the solve. `get` and `list` hand a model what it
//! named, or a page of everything, and count nothing.
//!
//! A count must not slow a search, nor write a version of a table each: it
//! is kept in memory and written every few minutes ([`flush`], from
//! `ops::upkeep`) and before a sweep, which is what reads it
//! (`memory::expiry`). What was not written when the process ends is lost.

use crate::error::MemError;
use crate::handle::Memory;
use crate::memory::{Bar, Hit};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// Counts not written yet, by row id.
#[derive(Default)]
pub struct Recalls(Mutex<HashMap<String, u32>>);

impl Recalls {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, u32>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn take(&self) -> HashMap<String, u32> {
        std::mem::take(&mut *self.lock())
    }

    fn add(&self, counts: HashMap<String, u32>) {
        let mut held = self.lock();
        for (id, n) in counts {
            let count = held.entry(id).or_default();
            *count = count.saturating_add(n);
        }
    }
}

/// These rows went to whoever searched. A search without a bar hands out its
/// best rows however far they are; only those near enough to have come unasked
/// count, or every search would keep ten rows from expiring.
pub(in crate::ops) fn note(state: &Memory, hits: &[Hit], bar: Bar) {
    let near = if bar == Bar::None { Bar::Unasked } else { bar };
    let recalled = hits.iter().filter(|h| near.admits(&h.memory, h.score));
    state.recalls.add(recalled.map(|h| (h.memory.id.clone(), 1)).collect());
}

/// Write what was counted: here, or on a replica at its primary (queued
/// while that one is away). What does not write is kept for the next time.
/// The store's own bookkeeping, run whoever is signed in here: the rows are
/// those a search fitted to its caller answered with, and only their count
/// changes.
pub(crate) async fn flush(state: &Arc<Memory>) {
    let counts = state.recalls.take();
    if counts.is_empty() {
        return;
    }
    let args = json!({ "counts": counts });
    if let Err(e) = state.run("recalled", args, crate::call::kept::FULL_WAIT).await {
        tracing::warn!("memory: recall counts not written yet: {}", e.message);
        state.recalls.add(counts);
    }
}

/// Between machines, never a caller's: what a machine's searches handed out.
#[derive(Debug, Deserialize)]
pub struct RecalledRequest {
    counts: HashMap<String, u32>,
}

pub(in crate::ops) async fn recalled(state: &Memory, req: RecalledRequest) -> Result<Value, MemError> {
    add_to_rows(state, &req.counts).await?;
    Ok(json!({ "counted": req.counts.len() }))
}

/// [`flush`] on the store that sweeps, which is never a replica's.
pub(in crate::ops) async fn flush_here(state: &Memory) -> Result<(), MemError> {
    let counts = state.recalls.take();
    let written = add_to_rows(state, &counts).await;
    if written.is_err() {
        state.recalls.add(counts);
    }
    written
}

async fn add_to_rows(state: &Memory, counts: &HashMap<String, u32>) -> Result<(), MemError> {
    for store in [&state.store, &state.episodic] {
        store.add_recalled(counts).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn opened(dir: &std::path::Path) -> Arc<Memory> {
        crate::hosted::open_quiet_fake(dir, String::new()).await.unwrap()
    }

    async fn call(state: &Arc<Memory>, verb: &str, args: Value) -> Value {
        state.call(&crate::Who::Owner, verb, args).await.unwrap().into_result().unwrap()
    }

    async fn recalled_of(state: &Arc<Memory>, id: &str) -> u64 {
        call(state, "get", json!({"id": id})).await["recalled"].as_u64().unwrap_or(0)
    }

    /// The lock on who is counted: a search is, whatever host asks; a person
    /// looking, the memory agent's reading, a list and a get are not.
    #[tokio::test]
    async fn a_search_is_counted_and_a_person_looking_is_not() {
        let dir = tempfile::tempdir().unwrap();
        let state = opened(dir.path()).await;
        let mut ids = Vec::new();
        for content in ["Alex keeps bees", "Alex keeps goats"] {
            let added = call(&state, "add", json!({"content": content})).await;
            ids.push(added["fact"]["id"].as_str().unwrap().to_string());
        }
        // The settings page's own body, then a list and a get.
        let page = json!({"query": "Alex keeps bees", "min_score": 0, "limit": 50, "uncounted": true});
        assert_eq!(call(&state, "search", page.clone()).await.as_array().unwrap().len(), 2);
        call(&state, "list", json!({})).await;
        flush(&state).await;
        for id in &ids {
            assert_eq!(recalled_of(&state, id).await, 0);
        }

        // Only the rows it answered with: those a model was handed.
        let one = json!({"query": "Alex keeps bees", "min_score": 0, "limit": 1});
        for _ in 0..2 {
            assert_eq!(call(&state, "search", one.clone()).await[0]["id"], ids[0]);
        }
        assert_eq!(recalled_of(&state, &ids[0]).await, 0, "a search writes nothing");
        flush(&state).await;
        assert_eq!((recalled_of(&state, &ids[0]).await, recalled_of(&state, &ids[1]).await), (2, 0));
        flush(&state).await;
        assert_eq!(recalled_of(&state, &ids[0]).await, 2, "written once");
        assert!(call(&state, "get", json!({"id": ids[0]})).await.get("updated_at").is_none());
    }

    /// A search without a bar hands out far rows too: those are not counted.
    #[tokio::test]
    async fn a_far_row_a_search_hands_out_is_not_counted() {
        let dir = tempfile::tempdir().unwrap();
        let state = opened(dir.path()).await;
        let near = call(&state, "add", json!({"content": "Alex keeps bees"})).await["fact"]["id"].clone();
        let far = call(&state, "add", json!({"content": "the deploy script needs port 4100"})).await["fact"]["id"].clone();
        let hits = call(&state, "search", json!({"query": "Alex keeps bees"})).await;
        assert_eq!(hits.as_array().unwrap().len(), 2);
        flush(&state).await;
        assert_eq!(recalled_of(&state, near.as_str().unwrap()).await, 1);
        assert_eq!(recalled_of(&state, far.as_str().unwrap()).await, 0);
    }

    /// Another account signed in here may not run upkeep, but what its
    /// searches were handed is counted all the same.
    #[tokio::test]
    async fn another_accounts_searches_are_counted_too() {
        use crate::call::{Home, Machine, Person};
        let dir = tempfile::tempdir().unwrap();
        let state = opened(dir.path()).await;
        state.set_machine(Arc::new(|| Machine {
            signed_in: Some(Person { id: "u-b".into(), name: None }),
            home: Home::Account("u-home".into()),
        }));
        let added = call(&state, "add", json!({"content": "Alex keeps bees"})).await;
        let id = added["fact"]["id"].as_str().unwrap();
        call(&state, "search", json!({"query": "Alex keeps bees", "min_score": 0})).await;
        flush(&state).await;
        assert_eq!(recalled_of(&state, id).await, 1);
        let refused = state.call(&crate::Who::Owner, "recalled", json!({"counts": {id: 1}})).await;
        assert!(refused.is_err(), "the verb itself stays the home account's");
    }
}
