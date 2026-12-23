//! The store's step to v3 (2026-12-11, `doc/memory-spec.md` § Fields): the
//! status becomes the task state, and the columns retired on 2026-12-04 go.
//!
//! It runs at one place, [`crate::hosted`]'s open, after both tables are
//! open and before anything is served or the change log is attached. That
//! open is the engine's and also the engine-down `ling mem` verbs'
//! (`hosted::serve_here`), so whichever opens a v2 store first moves it.
//!
//! What is left to do is read from the tables, not the sidecar: a table
//! that still has a retired column, or a row whose status is an old word.
//! In order, each part safe to run again after a crash:
//! 1. a copy of the store (`backups/schema-v3-<ts>/`);
//! 2. the summaries settled by the retired `indexed` flag, so that "has a
//!    summary" is the index; checked, and the step stops here if not;
//! 3. the sidecar set to 3, before any `todo` is on disk: from here an
//!    older engine refuses the store instead of sweeping its open tasks;
//! 4. the status words rewritten in both tables: the old `solve` is
//!    `todo`, `solved` is `close`, `new` is empty. Only `status` is
//!    written: `updated_at`, the dream's and expiry's clock, stays;
//! 5. the retired columns dropped, last.
//! An error fails the open: a store half moved is never served.
//!
//! The old words are named here and nowhere else in the code
//! (`repo_check::no_file_names_an_old_status_word`).

use crate::memory::schema_version;
use crate::memory::{AccountScope, MemoryStore, SortOrder};
use anyhow::{anyhow, Context, Result};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// What this step moves a store to.
const VERSION: u32 = 3;

/// Each old status word and what it is now (`None`: empty).
const REWRITE: [(&str, Option<&str>); 3] = [
    ("solve", Some("todo")),
    ("solved", Some("close")),
    ("new", None),
];

/// Rows per (table, tier, status), the live rows; `-` is an empty status.
pub(crate) type Counts = BTreeMap<(String, String, String), usize>;

/// What the step did, for the log and for a rehearsal.
#[derive(Debug, Default)]
pub(crate) struct Report {
    pub ran: bool,
    pub backup: Option<PathBuf>,
    pub before: Counts,
    pub after: Counts,
    /// Open rows whose log is out of order or says a line twice: ids only,
    /// to be fixed by hand (they hold the person's words).
    pub untidy: Vec<String>,
}

/// Move the store at `data_dir` to v3 if anything of v2 is left in it.
pub(crate) async fn run(data_dir: &Path, stores: [&MemoryStore; 2]) -> Result<Report> {
    let mut report = Report::default();
    if !work_left(stores).await? {
        return Ok(report);
    }
    report.ran = true;
    report.before = counts(stores).await?;
    report.backup = Some(backup(data_dir).context("copying the store before its step to v3")?);
    for store in stores {
        let (cleared, named) = store.settle_summaries_by_flag().await?;
        tracing::info!("memory: {}: {cleared} summaries outside the index cleared, {named} rows in it given one", store.table_name());
    }
    schema_version::write_version(data_dir, VERSION)?;
    for store in stores {
        for (old, now) in REWRITE {
            store.rewrite_status(old, now).await?;
        }
    }
    for store in stores {
        store.drop_v2_columns().await?;
    }
    if work_left(stores).await? {
        return Err(anyhow!(
            "the store's step to v3 left work undone; the copy is in {:?}",
            report.backup
        ));
    }
    report.after = counts(stores).await?;
    report.untidy = untidy(stores).await?;
    tracing::info!(
        "memory: store moved to v3 (copy in {:?}); rows before {:?}, after {:?}; open rows with an untidy log: {:?}",
        report.backup,
        report.before,
        report.after,
        report.untidy
    );
    Ok(report)
}

/// A retired column, or a row with an old status word, in either table.
async fn work_left(stores: [&MemoryStore; 2]) -> Result<bool> {
    let old = REWRITE
        .iter()
        .map(|(w, _)| format!("'{w}'"))
        .collect::<Vec<_>>()
        .join(", ");
    for store in stores {
        if store.has_v2_columns().await? {
            return Ok(true);
        }
        if store.count_raw(&format!("status IN ({old})")).await? > 0 {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Live rows per (table, tier, status), read from the raw column.
pub(crate) async fn counts(stores: [&MemoryStore; 2]) -> Result<Counts> {
    let mut out = Counts::new();
    for store in stores {
        for (tier, status) in store.tier_status_pairs().await? {
            *out.entry((
                store.table_name().to_string(),
                tier,
                status.unwrap_or_else(|| "-".into()),
            ))
            .or_default() += 1;
        }
    }
    Ok(out)
}

async fn untidy(stores: [&MemoryStore; 2]) -> Result<Vec<String>> {
    let filters = crate::ops::memory::settle::open_rows(AccountScope::Any);
    let mut ids = Vec::new();
    for store in stores {
        for row in store.list(&filters, SortOrder::Newest, 100_000, 0).await? {
            if crate::ops::memory::settle::untidy_log(&row.content) {
                ids.push(row.id);
            }
        }
    }
    Ok(ids)
}

/// The store directory and its sidecar, copied as the v2 step's backup is.
fn backup(data_dir: &Path) -> std::io::Result<PathBuf> {
    crate::ops::migration::backup_store(data_dir, crate::memory::backups::SCHEMA_V3)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::schema_version::{classify, read_version, write_version, Compat};
    use crate::memory::{Memory as Row, MemoryType, Origin, Tier};

    /// A store as a v2 build left it, under `dir`: both tables with the
    /// columns v3 dropped, rows of every old status word in each, a summary
    /// outside the index and a flagged row without one, sidecar 2.
    async fn v2_store(dir: &Path) -> Vec<(Row, &'static str, bool)> {
        let semantic = MemoryStore::open_semantic(dir).await.unwrap();
        let episodic = MemoryStore::open_episodic(dir).await.unwrap();
        let mut rows = Vec::new();
        for (n, (store, tier)) in [(&semantic, Tier::Semantic), (&episodic, Tier::Episodic)]
            .into_iter()
            .enumerate()
        {
            store.as_a_v2_table().await;
            for (word, summary, flag) in [
                ("solve", None, false),
                ("solved", Some("a stray line"), false),
                ("new", Some("a rule"), true),
                ("", None, true),
            ] {
                let mut row = Row::new(
                    format!("row {n} {word}\n[2026-12-0{}] why", n + 1),
                    MemoryType::Fact,
                    Origin::Agent,
                );
                row.tier = tier;
                row.updated_at = Some(row.created_at - chrono::Duration::days(3));
                store.insert(std::slice::from_ref(&row)).await.unwrap();
                store.as_an_older_build(&row.id, summary, flag).await;
                if !word.is_empty() {
                    store.set_status_raw(&row.id, word).await;
                }
                rows.push((row, word, flag));
            }
        }
        write_version(dir, 2).unwrap();
        rows
    }

    #[tokio::test]
    async fn a_v2_store_moves_to_v3_at_its_open_and_once() {
        let dir = tempfile::tempdir().unwrap();
        let rows = v2_store(dir.path()).await;
        assert_eq!(classify(dir.path()), Compat::Migrate { from: 2 });

        let state = crate::hosted::open_quiet_fake(dir.path(), String::new())
            .await
            .unwrap();
        assert_eq!(
            read_version(dir.path()),
            Some(schema_version::STORE_SCHEMA_VERSION)
        );
        let want: Vec<(String, arrow_schema::DataType)> = {
            let mut cols: Vec<_> = crate::memory::schema::build_schema()
                .fields()
                .iter()
                .map(|f| (f.name().clone(), f.data_type().clone()))
                .collect();
            cols.sort_by(|a, b| a.0.cmp(&b.0));
            cols
        };
        for store in [&state.store, &state.episodic] {
            assert_eq!(store.column_types().await, want, "{}", store.table_name());
        }
        for (row, word, flag) in &rows {
            let store = if row.tier == Tier::Episodic {
                &state.episodic
            } else {
                &state.store
            };
            let now = store.get(&row.id).await.unwrap().unwrap();
            let status = match *word {
                "solve" => crate::memory::Status::Todo,
                "solved" => crate::memory::Status::Close,
                _ => crate::memory::Status::None,
            };
            assert_eq!(now.status, status, "{word}");
            assert_eq!(now.updated_at, row.updated_at, "the clock stays");
            assert_eq!(now.content, row.content);
            assert_eq!(crate::memory::index::in_index(&now), *flag, "{word}");
        }
        let backups = std::fs::read_dir(crate::memory::backups::backups_dir(dir.path()))
            .unwrap()
            .filter(|e| {
                e.as_ref()
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with("schema-v3-")
            })
            .count();
        assert_eq!(backups, 1);
        drop(state);

        // A second open finds nothing to do and takes no second copy.
        let state = crate::hosted::open_quiet_fake(dir.path(), String::new())
            .await
            .unwrap();
        let report = run(dir.path(), [&state.store, &state.episodic])
            .await
            .unwrap();
        assert!(!report.ran);
        assert_eq!(classify(dir.path()), Compat::Current);
    }

    /// Cut short after the status words were rewritten, before the columns
    /// went: the sidecar already says 3 (an older build refuses the store),
    /// and the next open finishes the step.
    #[tokio::test]
    async fn a_step_cut_short_is_finished_by_the_next_open() {
        let dir = tempfile::tempdir().unwrap();
        let rows = v2_store(dir.path()).await;
        {
            let semantic = MemoryStore::open_semantic(dir.path()).await.unwrap();
            let episodic = MemoryStore::open_episodic(dir.path()).await.unwrap();
            for store in [&semantic, &episodic] {
                store.settle_summaries_by_flag().await.unwrap();
            }
            write_version(dir.path(), VERSION).unwrap();
            for store in [&semantic, &episodic] {
                for (old, now) in REWRITE {
                    store.rewrite_status(old, now).await.unwrap();
                }
            }
        }
        // A table's own open does not take the 3 back.
        drop(MemoryStore::open_semantic(dir.path()).await.unwrap());
        assert_eq!(read_version(dir.path()), Some(3));
        let state = crate::hosted::open_quiet_fake(dir.path(), String::new())
            .await
            .unwrap();
        for store in [&state.store, &state.episodic] {
            assert!(!store.has_v2_columns().await.unwrap());
        }
        let open = rows.iter().find(|(_, w, _)| *w == "solve").unwrap();
        let now = state.store.get(&open.0.id).await.unwrap().unwrap();
        assert_eq!(now.status, crate::memory::Status::Todo);
        assert_eq!(
            read_version(dir.path()),
            Some(schema_version::STORE_SCHEMA_VERSION)
        );
    }

    /// A store this build made is of its version from the start.
    #[tokio::test]
    async fn a_new_store_has_nothing_to_move() {
        let dir = tempfile::tempdir().unwrap();
        let state = crate::hosted::open_quiet_fake(dir.path(), String::new())
            .await
            .unwrap();
        assert_eq!(
            read_version(dir.path()),
            Some(schema_version::STORE_SCHEMA_VERSION)
        );
        let report = run(dir.path(), [&state.store, &state.episodic])
            .await
            .unwrap();
        assert!(!report.ran && report.backup.is_none());
    }
}

/// The rehearsal on a copy of a real store (`doc/memory-spec.md` § Fields):
/// `LINGGEN_V3_REHEARSAL=<data dir holding memory/>` names the copy, never
/// a live store. It counts by the raw columns, moves the copy, and checks
/// that every row kept its words, its clock and its place in the index.
/// Prints ids and counts only. A second copy (`…_CUT`) is cut short after
/// the rewrite and finished by its next open.
#[cfg(test)]
mod rehearsal {
    use super::*;
    use crate::memory::{Filters, Memory as Row};
    use std::collections::{BTreeSet, HashMap};

    async fn rows(
        dir: &Path,
    ) -> HashMap<String, (u64, Option<chrono::DateTime<chrono::Utc>>, String)> {
        use std::hash::{Hash, Hasher};
        let semantic = MemoryStore::open_semantic(dir).await.unwrap();
        let episodic = MemoryStore::open_episodic(dir).await.unwrap();
        let all = Filters {
            include_expired: true,
            ..Filters::of(AccountScope::Any)
        };
        let mut out = HashMap::new();
        for store in [&semantic, &episodic] {
            let got: Vec<Row> = store
                .list(&all, SortOrder::Newest, 1_000_000, 0)
                .await
                .unwrap();
            for row in got {
                let mut h = std::collections::hash_map::DefaultHasher::new();
                row.content.hash(&mut h);
                out.insert(
                    row.id.clone(),
                    (h.finish(), row.updated_at, store.table_name().to_string()),
                );
            }
        }
        out
    }

    async fn flagged(dir: &Path) -> (BTreeSet<String>, usize) {
        let semantic = MemoryStore::open_semantic(dir).await.unwrap();
        let episodic = MemoryStore::open_episodic(dir).await.unwrap();
        let mut ids = BTreeSet::new();
        let mut with_summary = 0;
        for store in [&semantic, &episodic] {
            ids.extend(store.ids_where(Some("indexed = true")).await.unwrap());
            with_summary += store.count_raw("summary IS NOT NULL").await.unwrap();
        }
        (ids, with_summary)
    }

    async fn summarized(dir: &Path) -> BTreeSet<String> {
        let semantic = MemoryStore::open_semantic(dir).await.unwrap();
        let episodic = MemoryStore::open_episodic(dir).await.unwrap();
        let mut ids = BTreeSet::new();
        for store in [&semantic, &episodic] {
            ids.extend(store.ids_where(Some("summary IS NOT NULL")).await.unwrap());
        }
        ids
    }

    async fn raw_counts(dir: &Path) -> Counts {
        let semantic = MemoryStore::open_semantic(dir).await.unwrap();
        let episodic = MemoryStore::open_episodic(dir).await.unwrap();
        counts([&semantic, &episodic]).await.unwrap()
    }

    fn total(c: &Counts, table: &str, status: &str) -> usize {
        c.iter()
            .filter(|((t, _, s), _)| t == table && s == status)
            .map(|(_, n)| n)
            .sum()
    }

    #[tokio::test]
    #[ignore = "runs only on a named copy of a real store"]
    async fn rehearse_the_step_on_a_copy() {
        let Ok(dir) = std::env::var("LINGGEN_V3_REHEARSAL") else {
            return;
        };
        let dir = PathBuf::from(dir);
        assert!(
            !dir.starts_with(dirs_home().join(".linggen")),
            "a copy, never the live store"
        );
        assert_eq!(schema_version::read_version(&dir), Some(2), "a v2 copy");

        let before_rows = rows(&dir).await;
        let before = raw_counts(&dir).await;
        let (flag_ids, summaries_before) = flagged(&dir).await;
        println!(
            "REHEARSAL before: rows {} · by (table, tier, status) {before:?}",
            before_rows.len()
        );
        println!("REHEARSAL before: rows in the index by the flag {} · rows with a summary {summaries_before}", flag_ids.len());

        let started = std::time::Instant::now();
        let state = crate::hosted::open_quiet_fake(&dir, String::new())
            .await
            .unwrap();
        let took = started.elapsed();
        let report = run(&dir, [&state.store, &state.episodic]).await.unwrap();
        assert!(!report.ran, "a second run finds nothing to do");
        let live_index = state
            .store
            .count_raw("summary IS NOT NULL AND expired_at IS NULL")
            .await
            .unwrap()
            + state
                .episodic
                .count_raw("summary IS NOT NULL AND expired_at IS NULL")
                .await
                .unwrap();
        let untidy_ids = untidy([&state.store, &state.episodic]).await.unwrap();
        println!(
            "REHEARSAL live rows in the index {live_index}; open rows with an untidy log: {}",
            untidy_ids.len()
        );
        let tasks = state
            .episodic
            .list(
                &crate::ops::memory::settle::open_rows(AccountScope::Any),
                SortOrder::Newest,
                100_000,
                0,
            )
            .await
            .unwrap()
            .len();
        let schema_ok = {
            let mut want: Vec<_> = crate::memory::schema::build_schema()
                .fields()
                .iter()
                .map(|f| (f.name().clone(), f.data_type().clone()))
                .collect();
            want.sort_by(|a, b| a.0.cmp(&b.0));
            state.store.column_types().await == want && state.episodic.column_types().await == want
        };
        drop(state);

        let after_rows = rows(&dir).await;
        let after = raw_counts(&dir).await;
        let summed = summarized(&dir).await;
        println!(
            "REHEARSAL step took {took:?}; sidecar {:?}; schema equals build_schema: {schema_ok}",
            schema_version::read_version(&dir)
        );
        println!(
            "REHEARSAL after: rows {} · by (table, tier, status) {after:?}",
            after_rows.len()
        );
        println!(
            "REHEARSAL after: rows with a summary {} (= the flag's set: {})",
            summed.len(),
            summed == flag_ids
        );
        println!("REHEARSAL open short-term tasks (todo|active) {tasks}");

        assert_eq!(schema_version::read_version(&dir), Some(3));
        assert!(schema_ok);
        assert_eq!(before_rows.len(), after_rows.len(), "row count");
        let mut changed = Vec::new();
        for (id, was) in &before_rows {
            if after_rows.get(id) != Some(was) {
                changed.push(id.clone());
            }
        }
        assert!(
            changed.is_empty(),
            "rows whose words, clock or table changed: {changed:?}"
        );
        assert_eq!(summed, flag_ids, "the index is the flag's");
        for table in ["semantic", "episodic"] {
            assert_eq!(
                total(&after, table, "todo"),
                total(&before, table, "solve"),
                "{table} todo"
            );
            assert_eq!(
                total(&after, table, "close"),
                total(&before, table, "solved"),
                "{table} close"
            );
            for old in ["solve", "solved", "new"] {
                assert_eq!(total(&after, table, old), 0, "{table} {old}");
            }
            assert_eq!(
                total(&after, table, "-"),
                total(&before, table, "-") + total(&before, table, "new"),
                "{table} empty"
            );
        }
        assert_eq!(tasks, total(&before, "episodic", "solve"));
    }

    #[tokio::test]
    #[ignore = "runs only on a named copy of a real store"]
    async fn rehearse_a_step_cut_short_on_a_copy() {
        let Ok(dir) = std::env::var("LINGGEN_V3_REHEARSAL_CUT") else {
            return;
        };
        let dir = PathBuf::from(dir);
        assert!(
            !dir.starts_with(dirs_home().join(".linggen")),
            "a copy, never the live store"
        );
        let before = raw_counts(&dir).await;
        {
            let semantic = MemoryStore::open_semantic(&dir).await.unwrap();
            let episodic = MemoryStore::open_episodic(&dir).await.unwrap();
            for store in [&semantic, &episodic] {
                store.settle_summaries_by_flag().await.unwrap();
            }
            schema_version::write_version(&dir, schema_version::STORE_SCHEMA_VERSION).unwrap();
            for store in [&semantic, &episodic] {
                for (old, now) in REWRITE {
                    store.rewrite_status(old, now).await.unwrap();
                }
            }
        }
        let state = crate::hosted::open_quiet_fake(&dir, String::new())
            .await
            .unwrap();
        for store in [&state.store, &state.episodic] {
            assert!(!store.has_v2_columns().await.unwrap());
        }
        drop(state);
        let after = raw_counts(&dir).await;
        println!(
            "REHEARSAL cut short, then opened: sidecar {:?}; after {after:?}",
            schema_version::read_version(&dir)
        );
        for table in ["semantic", "episodic"] {
            assert_eq!(total(&after, table, "todo"), total(&before, table, "solve"));
            assert_eq!(
                total(&after, table, "close"),
                total(&before, table, "solved")
            );
        }
    }

    fn dirs_home() -> PathBuf {
        PathBuf::from(std::env::var("LINGGEN_REAL_HOME").unwrap_or_else(|_| "/nonexistent".into()))
    }
}
