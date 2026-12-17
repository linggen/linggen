//! A row's `links`: the ids of other rows its text names, kept only when such
//! a row is there (live) and is the same person's (`doc/memory-spec.md`
//! § Fields). The store writes them; a caller never does. This file is the
//! one place that decides which ids are links: every write that sets a row's
//! words calls [`derive`] (the lock below lists the writes), and the store's
//! open derives the rest once ([`backfill`]).
//!
//! A link is checked when it is written, not after: an id stays in `links`
//! when its row is later archived or deleted (re-derived only when the
//! row's own words change). What acts on links matches them against live
//! rows — a turn's "touches" against the rows it recalled
//! (`reminders::touched`); a row read in full shows them as stored.

use crate::error::MemError;
use crate::handle::Memory;
use crate::memory::Memory as Row;
use crate::memory::{AccountScope, MemoryStore};
use std::collections::{HashMap, HashSet};

/// The length of a row id (`memory::types::short_id`).
const ID_LEN: usize = 10;

/// The most links a row keeps.
pub(crate) const MAX_LINKS: usize = 20;

/// The most words one lookup reads: a long log names many ten-letter words.
const MAX_CANDIDATES: usize = 400;

/// Is `word` shaped like a row id (a start line names tasks by it)?
pub(crate) fn is_id(word: &str) -> bool {
    word.len() == ID_LEN && word.chars().all(|c| c.is_ascii_alphanumeric())
}

/// The words of `content` shaped like a row id — a run of exactly ten ASCII
/// letters and digits — in the order they first appear, without `self_id`.
pub(crate) fn candidates(content: &str, self_id: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    content
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| w.len() == ID_LEN && *w != self_id)
        .filter(|w| seen.insert(*w))
        .take(MAX_CANDIDATES)
        .map(str::to_string)
        .collect()
}

/// The links of a row whose words are `content`, written by `whose`: the
/// candidates that are live rows of that person, first named first, at most
/// [`MAX_LINKS`].
pub(crate) async fn derive(
    state: &Memory,
    whose: &AccountScope,
    content: &str,
    self_id: &str,
) -> Result<Vec<String>, MemError> {
    let words = candidates(content, self_id);
    let there = live_rows(state, &words).await?;
    Ok(pick(&words, &there, whose))
}

/// Which of `words` are live rows, with their account, in either table.
async fn live_rows(
    state: &Memory,
    words: &[String],
) -> Result<HashMap<String, Option<String>>, MemError> {
    Ok(live(state, words).await?.into_iter().map(|r| (r.id, r.account_id)).collect())
}

/// The live rows, in either table, that `ids` name.
async fn live(state: &Memory, ids: &[String]) -> Result<Vec<Row>, MemError> {
    let mut rows = Vec::new();
    if ids.is_empty() {
        return Ok(rows);
    }
    for store in [&state.store, &state.episodic] {
        for chunk in ids.chunks(MAX_CANDIDATES) {
            rows.extend(store.live_of(chunk).await?);
        }
    }
    Ok(rows)
}

/// The rows stored links name, as they stand now, by id: the live ones of
/// `whose`, read in one query per table however many rows' links are asked
/// at once (`task_get` answers each link with its row's status). An id
/// whose row is gone since is absent.
pub(crate) async fn linked_now(
    state: &Memory,
    whose: &AccountScope,
    ids: &[String],
) -> Result<HashMap<String, Row>, MemError> {
    let mut wanted = ids.to_vec();
    wanted.sort();
    wanted.dedup();
    Ok(live(state, &wanted)
        .await?
        .into_iter()
        .filter(|r| whose.admits(r))
        .map(|r| (r.id.clone(), r))
        .collect())
}

fn pick(words: &[String], there: &HashMap<String, Option<String>>, whose: &AccountScope) -> Vec<String> {
    words
        .iter()
        .filter(|w| there.get(*w).is_some_and(|account| whose.admits_account(account.as_deref())))
        .take(MAX_LINKS)
        .cloned()
        .collect()
}

/// The person a stored row belongs to, as a scope that admits that account
/// alone.
pub(crate) fn whose_row(account: Option<&str>) -> AccountScope {
    AccountScope::from_args(account.map(str::to_string), account.is_none(), false)
}

/// How many rows one write of the backfill carries.
const BACKFILL_BATCH: usize = 500;

/// Derive the links of every row that has none yet (NULL): rows from before
/// the column, rows an engine-down `ling mem` wrote, a restored older export.
/// Runs at the store's open, in the background; a second run finds nothing.
/// Returns how many rows it wrote.
pub(crate) async fn backfill(state: &Memory) -> Result<usize, MemError> {
    let mut written = 0;
    for store in [&state.store, &state.episodic] {
        written += backfill_table(state, store).await?;
    }
    Ok(written)
}

async fn backfill_table(state: &Memory, store: &MemoryStore) -> Result<usize, MemError> {
    let rows = store.underived().await?;
    let mut written = 0;
    for batch in rows.chunks(BACKFILL_BATCH) {
        let mut words_of = Vec::with_capacity(batch.len());
        let mut all = Vec::new();
        let mut seen = HashSet::new();
        for row in batch {
            let words = candidates(&row.content, &row.id);
            all.extend(words.iter().filter(|w| seen.insert((*w).clone())).cloned());
            words_of.push(words);
        }
        let there = live_rows(state, &all).await?;
        let derived: Vec<(String, String, Vec<String>)> = batch
            .iter()
            .zip(&words_of)
            .map(|(row, words)| {
                let links = pick(words, &there, &whose_row(row.account_id.as_deref()));
                (row.id.clone(), row.content.clone(), links)
            })
            .collect();
        written += store.put_links(&derived).await?;
    }
    Ok(written)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::Memory as Row;
    use crate::memory::{MemoryType, Origin, Tier};
    use std::sync::Arc;

    async fn scratch() -> (tempfile::TempDir, Arc<Memory>) {
        let dir = tempfile::tempdir().unwrap();
        let state = crate::hosted::open_quiet_fake(dir.path(), "http://127.0.0.1:0".into())
            .await
            .unwrap();
        (dir, state)
    }

    fn row(content: &str, tier: Tier, account: Option<&str>) -> Row {
        let mut r = Row::new(content, MemoryType::Fact, Origin::Agent);
        r.tier = tier;
        r.account_id = account.map(str::to_string);
        r
    }

    async fn call(state: &Arc<Memory>, verb: &str, args: serde_json::Value) -> serde_json::Value {
        state
            .call(&crate::Who::Owner, verb, args)
            .await
            .unwrap()
            .into_result()
            .unwrap()
    }

    async fn add(state: &Arc<Memory>, args: serde_json::Value) -> serde_json::Value {
        call(state, "add", args).await
    }

    async fn update(state: &Arc<Memory>, args: serde_json::Value) -> serde_json::Value {
        call(state, "update", args).await
    }

    async fn stored(state: &Arc<Memory>, id: &str) -> Row {
        for store in [&state.store, &state.episodic] {
            if let Some(r) = store.get(id).await.unwrap() {
                return r;
            }
        }
        panic!("no row {id}");
    }

    #[test]
    fn a_candidate_is_a_ten_character_run_named_once_never_the_row_itself() {
        let words = candidates("see d8CWRvdFIL, (id=ugErHYDNRQ) and d8CWRvdFIL's twin; abc123 ugErHYDNRQx 行atAWSIwBu9行", "atAWSIwBu9");
        assert_eq!(words, ["d8CWRvdFIL", "ugErHYDNRQ"]);
    }

    #[tokio::test]
    async fn an_add_links_the_rows_it_names_that_exist_and_nothing_else() {
        let (_dir, state) = scratch().await;
        let long = row("the plan", Tier::Semantic, None);
        let task = row("the task", Tier::Episodic, None);
        let theirs = row("Alex's row", Tier::Episodic, Some("acct-alex"));
        state.store.insert(std::slice::from_ref(&long)).await.unwrap();
        state.episodic.insert(&[task.clone(), theirs.clone()]).await.unwrap();
        // "everything" looks like an id and is none; the other account's row
        // is never linked.
        let text = format!(
            "follows {} and {}; everything else waits; not {}",
            task.id, long.id, theirs.id
        );
        let added = add(&state, serde_json::json!({ "content": text, "episodic": true })).await;
        let id = added["fact"]["id"].as_str().unwrap();
        assert_eq!(added["fact"]["links"], serde_json::json!([task.id, long.id]));
        assert_eq!(stored(&state, id).await.links, Some(vec![task.id.clone(), long.id.clone()]));
    }

    #[tokio::test]
    async fn an_update_that_drops_the_id_drops_the_link_and_a_recall_count_keeps_it() {
        let (_dir, state) = scratch().await;
        let other = row("the other", Tier::Episodic, None);
        state.episodic.insert(std::slice::from_ref(&other)).await.unwrap();
        let added = add(
            &state,
            serde_json::json!({ "content": format!("waits on {}", other.id), "episodic": true }),
        )
        .await;
        let id = added["fact"]["id"].as_str().unwrap().to_string();
        // A count is no edit, and keeps the links.
        state
            .episodic
            .add_recalled(&HashMap::from([(id.clone(), 1)]))
            .await
            .unwrap();
        assert_eq!(stored(&state, &id).await.links, Some(vec![other.id.clone()]));
        let after = update(&state, serde_json::json!({ "id": id, "content": "waits on nothing" })).await;
        assert!(after.get("links").is_none(), "{after}");
        assert_eq!(stored(&state, &id).await.links, Some(vec![]));
    }

    #[tokio::test]
    async fn the_cap_counts_rows_found_not_words_that_look_like_ids() {
        let (_dir, state) = scratch().await;
        let target = row("far down", Tier::Episodic, None);
        state.episodic.insert(std::slice::from_ref(&target)).await.unwrap();
        let mut text: String = (0..60).map(|i| format!("word{i:06} ")).collect();
        text.push_str(&target.id);
        let added = add(&state, serde_json::json!({ "content": text, "episodic": true })).await;
        assert_eq!(added["fact"]["links"], serde_json::json!([target.id]));
    }

    #[tokio::test]
    async fn the_backfill_derives_each_rows_links_once_and_keeps_its_age() {
        let (_dir, state) = scratch().await;
        let target = row("the target", Tier::Semantic, None);
        let naming = row(&format!("see {}", target.id), Tier::Episodic, None);
        let quiet = row("names nothing", Tier::Episodic, None);
        let other = row(&format!("Alex's, naming {}", target.id), Tier::Episodic, Some("acct-alex"));
        state.store.insert(std::slice::from_ref(&target)).await.unwrap();
        state.episodic.insert(&[naming.clone(), quiet.clone(), other.clone()]).await.unwrap();
        assert_eq!(backfill(&state).await.unwrap(), 4);
        let got = stored(&state, &naming.id).await;
        assert_eq!(got.links, Some(vec![target.id.clone()]));
        assert_eq!(got.updated_at, naming.updated_at, "a backfill is no edit");
        assert_eq!(stored(&state, &quiet.id).await.links, Some(vec![]));
        assert_eq!(stored(&state, &other.id).await.links, Some(vec![]), "another person's row is not linked");
        assert_eq!(backfill(&state).await.unwrap(), 0);
    }

    /// Every store write in `ops/` either derives the links of the words it
    /// writes, or writes no new words. A write added anywhere else fails here
    /// until it is listed, with the reason: a write that set words without
    /// [`derive`] left the links of the old words on the row.
    #[test]
    fn every_store_write_in_ops_derives_links_or_writes_no_new_words() {
        // file → (calls, derives?, why)
        let expected: &[(&str, usize, bool, &str)] = &[
            ("memory/write.rs", 4, true, "add, add_batch and the merges: links derived before the write"),
            ("memory/update.rs", 2, true, "update and the move across tables: links derived with the words"),
            ("memory/lost.rs", 2, true, "the lost write's line and its own row"),
            ("days.rs", 1, false, "renew: the recall count and the clock, no words"),
            ("recalls.rs", 1, false, "add_recalled: a count, no words"),
            ("memory/links.rs", 1, true, "the backfill"),
            ("tasks.rs", 2, true, "a commit's line on a task: links derived with the words; the expiry's fixed line names no row, so the links stay"),
        ];
        let re = regex::Regex::new(
            r"(?s)\b(?:store|episodic|other|target_store|current_store|pick_store\([^)]*\))\s*\.\s*(?:insert|insert_with_dedup|insert_with_dedup_except|update|update_quiet|update_full_public|put_synced|renew|put_links|add_recalled)\s*\(",
        )
        .unwrap();
        let ops = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/ops");
        let mut found: Vec<(String, usize, bool)> = Vec::new();
        let mut stack = vec![ops.clone()];
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(&dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                    continue;
                }
                if path.extension().is_none_or(|e| e != "rs") || path.to_string_lossy().ends_with("_tests.rs") {
                    continue;
                }
                let text = std::fs::read_to_string(&path).unwrap();
                let live = text.split("#[cfg(test)]").next().unwrap_or("");
                let calls = re.find_iter(live).count();
                if calls > 0 {
                    let rel = path.strip_prefix(&ops).unwrap().to_string_lossy().replace('\\', "/");
                    found.push((rel, calls, live.contains("links::derive") || live.contains("fn derive(")));
                }
            }
        }
        found.sort();
        for (file, calls, derives) in &found {
            let Some((_, want, must_derive, why)) = expected.iter().find(|(f, ..)| f == file) else {
                panic!("{file} writes rows ({calls}x) and is not in this list: does it set a row's words? then call links::derive");
            };
            assert_eq!(calls, want, "{file}: store writes changed ({why}); derive links where words are set, then fix this count");
            assert!(!must_derive || *derives, "{file} writes words without links::derive");
        }
        assert_eq!(found.len(), expected.len(), "a listed file no longer writes: {found:?}");
    }
}
