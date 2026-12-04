//! The old review queue's way onto the rows, once, beside the engine's first
//! answers after it opened the store (a long queue takes minutes).
//!
//! Until 2026-12 the dream's doubts stood in a file beside the store
//! (`.issues.json`). A doubt is on the row now (`status: solve` and a dated
//! line, `memory::settle`), so what the file still holds is put there:
//!
//! - an **open** item becomes a log line, dated the day it was filed, on the
//!   newest of its living rows, the others named; that row is `solve`. An
//!   item with no living row left is dropped and said in the log;
//! - a row a **closed** item names is `solved`, when it is still `new` and
//!   was not edited after the item was closed.
//!
//! Then the file is renamed to `.issues.json.moved`. Cut short, or with a row
//! that would not write, it stays and the next open starts over: a line
//! already there is not said twice. `updated_at` stays (the move is no edit),
//! and so does the vector: no model is loaded at open. This file is the only
//! code that names the queue's (a test below holds it).

use super::days::local_day;
use super::memory::settle;
use crate::handle::Memory;
use crate::memory::{Memory as Row, MemoryPatch, Status};
use anyhow::Context;
use chrono::{DateTime, Utc};
use serde::Deserialize;
use std::path::{Path, PathBuf};

#[derive(Deserialize)]
struct Queue {
    #[serde(default)]
    issues: Vec<Item>,
}

#[derive(Deserialize)]
struct Item {
    id: String,
    #[serde(default)]
    row_ids: Vec<String>,
    note: String,
    created_at: DateTime<Utc>,
    /// `open`, or how it was closed.
    status: String,
    #[serde(default)]
    resolved_at: Option<DateTime<Utc>>,
}

fn queue_path(data_dir: &Path) -> PathBuf {
    data_dir.join("memory").join(".issues.json")
}

/// Move what the queue's file holds onto the rows. Only for a store that is
/// its own: a replica's file is its old primary's copy, and the rows come
/// with the pull. What fails is said in the log and tried again at the next
/// open.
pub(crate) async fn run(state: &Memory) {
    let path = queue_path(&state.data_dir);
    if !path.exists() || state.replica.role() == crate::replica::state::Role::Replica {
        return;
    }
    if let Err(e) = move_all(state, &path).await {
        tracing::warn!(
            "memory: the old review queue stays in {} until the next open: {e:#}",
            path.display()
        );
    }
}

async fn move_all(state: &Memory, path: &Path) -> anyhow::Result<()> {
    let queue: Queue = serde_json::from_slice(&tokio::fs::read(path).await?).context("reading it")?;
    let (open, closed): (Vec<Item>, Vec<Item>) =
        queue.issues.into_iter().partition(|i| i.status == "open");
    // The open ones first: they are few, and a row named by both is `solve`
    // by then, which a closed item leaves alone.
    for item in &open {
        doubt_newest(state, item).await?;
    }
    for item in &closed {
        settle_rows(state, item).await?;
    }
    tokio::fs::rename(path, path.with_extension("json.moved")).await?;
    tracing::info!(
        "memory: the old review queue is on the rows now ({} open, {} closed)",
        open.len(),
        closed.len()
    );
    Ok(())
}

/// The rows an item names that are still in use.
async fn living(state: &Memory, ids: &[String]) -> anyhow::Result<Vec<Row>> {
    let mut rows = Vec::new();
    for id in ids {
        for store in [&state.store, &state.episodic] {
            if let Some(row) = store.get(id).await? {
                rows.extend(row.expired_at.is_none().then_some(row));
                break;
            }
        }
    }
    Ok(rows)
}

async fn settle_rows(state: &Memory, item: &Item) -> anyhow::Result<()> {
    let closed_at = item.resolved_at.unwrap_or(item.created_at);
    for row in living(state, &item.row_ids).await? {
        if settle::plain(&row) && row.updated_at.is_none_or(|at| at <= closed_at) {
            let patch = MemoryPatch {
                status: Some(Status::Solved),
                ..Default::default()
            };
            write(state, &row, &patch).await?;
        }
    }
    Ok(())
}

async fn doubt_newest(state: &Memory, item: &Item) -> anyhow::Result<()> {
    let rows = living(state, &item.row_ids).await?;
    let day = local_day(item.created_at);
    let doubted = |row: &Row| settle::doubt(row, &day, &line_for(item, &row.id));
    // Put there by a move that was cut short.
    if rows.iter().any(|r| doubted(r).content.as_ref() == Some(&r.content)) {
        return Ok(());
    }
    let Some(newest) = rows.iter().max_by_key(|r| r.activity_timestamp()) else {
        tracing::warn!(
            "memory: review item {} is dropped, none of its rows is left: {}",
            item.id,
            item.note
        );
        return Ok(());
    };
    write(state, newest, &doubted(newest)).await
}

/// The item as one line on row `on`: its whole note, and the other rows.
fn line_for(item: &Item, on: &str) -> String {
    let note = settle::one_line(&item.note);
    let others: Vec<&str> = item.row_ids.iter().map(String::as_str).filter(|id| *id != on).collect();
    if others.is_empty() {
        return note;
    }
    format!("{note} (also: {})", others.join(", "))
}

async fn write(state: &Memory, row: &Row, patch: &MemoryPatch) -> anyhow::Result<()> {
    for store in [&state.store, &state.episodic] {
        if store.update_quiet(&row.id, patch).await?.is_some() {
            return Ok(());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::{MemoryType, Origin, Tier};
    use chrono::{Duration, SubsecRound};
    use serde_json::{json, Value};

    /// The store as the engine has it once the move is through.
    async fn opened(dir: &Path) -> crate::http::state::SharedState {
        let state = crate::hosted::open_quiet_fake(dir, String::new()).await.unwrap();
        run(&state).await;
        state
    }

    fn at(days_ago: i64) -> DateTime<Utc> {
        (Utc::now() - Duration::days(days_ago)).trunc_subsecs(6)
    }

    async fn put(state: &Memory, id: &str, days_ago: i64, edit: impl FnOnce(&mut Row)) {
        let mut row = Row::new(format!("Alex says {id}\nin two lines "), MemoryType::Fact, Origin::User);
        row.id = id.into();
        row.tier = Tier::Semantic;
        row.created_at = at(days_ago);
        row.vector = Some(vec![0.5; 1024]);
        edit(&mut row);
        state.store.insert(&[row]).await.unwrap();
    }

    fn item(id: &str, rows: &[&str], status: &str, note: &str) -> Value {
        json!({"id": id, "kind": "subject", "row_ids": rows, "note": note, "status": status,
            "created_at": at(5), "resolved_at": (status != "open").then(|| at(3))})
    }

    fn file(dir: &Path, items: &[Value]) {
        std::fs::write(queue_path(dir), json!({"issues": items}).to_string()).unwrap();
    }

    async fn row(state: &Memory, id: &str) -> Row {
        state.store.get(id).await.unwrap().unwrap()
    }

    #[tokio::test]
    async fn the_queue_moves_onto_its_rows_once_and_safely_twice() {
        let dir = tempfile::tempdir().unwrap();
        let state = opened(dir.path()).await;
        put(&state, "older", 40, |_| {}).await;
        let touched = at(10);
        put(&state, "newer", 50, |r| r.updated_at = Some(touched)).await;
        put(&state, "gone", 1, |r| r.expired_at = Some(at(1))).await;
        put(&state, "ruled", 40, |_| {}).await;
        put(&state, "edited", 40, |r| r.updated_at = Some(at(1))).await;
        put(&state, "both", 40, |_| {}).await;
        drop(state);
        let long = format!("which one\nholds? {}", "x".repeat(700));
        let items = [
            item("i1", &["older", "newer", "gone"], "open", &long),
            item("i2", &["gone", "never"], "open", "nothing left"),
            item("i3", &["both"], "open", "open again"),
            item("i4", &["ruled", "edited", "both", "never"], "dismissed", "distinct"),
        ];
        let line = format!(
            "\n[{}] which one holds? {} (also: older, gone)",
            local_day(at(5)),
            "x".repeat(700)
        );
        // Thrice: cut before the rename, then with the file back once more.
        for _ in 0..3 {
            file(dir.path(), &items);
            let state = opened(dir.path()).await;
            assert!(!queue_path(dir.path()).exists());
            assert!(dir.path().join("memory/.issues.json.moved").exists());
            let newer = row(&state, "newer").await;
            assert_eq!(newer.content, format!("Alex says newer\nin two lines {line}"));
            assert_eq!((newer.status, newer.updated_at), (Status::Solve, Some(touched)));
            assert!(newer.vector.is_some());
            let older = row(&state, "older").await;
            assert_eq!((older.status, older.content.as_str()), (Status::New, "Alex says older\nin two lines "));
            let ruled = row(&state, "ruled").await;
            assert_eq!((ruled.status, ruled.updated_at), (Status::Solved, None));
            assert_eq!(row(&state, "edited").await.status, Status::New);
            let both = row(&state, "both").await;
            assert_eq!(both.status, Status::Solve);
            assert!(both.content.ends_with("open again"));
        }
    }

    /// The move is a change like any other: a replica that pulls from where
    /// it stood gets each row with its status and its line.
    #[tokio::test]
    async fn a_replica_gets_the_moved_rows_on_its_next_pull() {
        let (dir, there) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let state = opened(dir.path()).await;
        put(&state, "doubted", 40, |_| {}).await;
        put(&state, "ruled", 40, |_| {}).await;
        let stood = state.store.changes().unwrap().head();
        drop(state);
        file(
            dir.path(),
            &[item("i1", &["doubted"], "open", "still so?"), item("i2", &["ruled"], "resolved", "yes")],
        );
        let state = opened(dir.path()).await;
        let since = serde_json::from_value(json!({"since": stood})).unwrap();
        let page = crate::ops::sync::changes(&state, since).await.unwrap();
        assert_eq!(page["rows"].as_array().unwrap().len(), 2, "{page}");

        let replica = opened(there.path()).await;
        assert!(crate::replica::pull::apply_value(&replica, &page).await.is_ok());
        for id in ["doubted", "ruled"] {
            let (here, pulled) = (row(&state, id).await, row(&replica, id).await);
            assert_eq!((&pulled.content, pulled.status), (&here.content, here.status));
        }
        assert_eq!(row(&replica, "doubted").await.status, Status::Solve);
        assert_eq!(row(&replica, "ruled").await.status, Status::Solved);
    }

    /// A row settled after a move that did not finish is not doubted again
    /// by the next open.
    #[tokio::test]
    async fn a_line_already_there_is_left_as_the_person_left_it() {
        let dir = tempfile::tempdir().unwrap();
        let state = opened(dir.path()).await;
        put(&state, "a", 40, |_| {}).await;
        put(&state, "b", 50, |_| {}).await;
        drop(state);
        let items = [item("i", &["a", "b"], "open", "same thing?")];
        file(dir.path(), &items);
        let state = opened(dir.path()).await;
        let solved = MemoryPatch { status: Some(Status::Solved), ..Default::default() };
        state.store.update("a", &solved).await.unwrap();
        // `b` is the newest now.
        state.store.update("b", &MemoryPatch::default()).await.unwrap();
        drop(state);
        file(dir.path(), &items);
        let state = opened(dir.path()).await;
        assert_eq!(row(&state, "a").await.status, Status::Solved);
        assert_eq!(row(&state, "b").await.status, Status::New);
    }

    /// A file that does not read is left for a person, and a replica's copy
    /// is its primary's: neither is moved, and the store opens.
    #[tokio::test]
    async fn an_unreadable_file_and_a_replicas_copy_stay() {
        let dir = tempfile::tempdir().unwrap();
        let state = opened(dir.path()).await;
        std::fs::write(queue_path(dir.path()), "{not json").unwrap();
        run(&state).await;
        assert!(queue_path(dir.path()).exists());

        put(&state, "a", 40, |_| {}).await;
        state.replica.update(|f| f.primary = Some("127.0.0.1:1".into()));
        drop(state);
        file(dir.path(), &[item("i", &["a"], "open", "x")]);
        let state = opened(dir.path()).await;
        assert!(queue_path(dir.path()).exists());
        assert_eq!(row(&state, "a").await.status, Status::New);
    }

    /// No code but this names the queue's file: the three crates, the web
    /// UI, the plugin's and the repo's scripts.
    #[test]
    fn only_the_move_names_the_queues_file() {
        fn scan(dir: &Path, word: &str, found: &mut Vec<PathBuf>, seen: &mut usize) {
            for entry in std::fs::read_dir(dir).unwrap().flatten() {
                let path = entry.path();
                let name = entry.file_name().to_string_lossy().to_string();
                if path.is_dir() {
                    if !matches!(name.as_str(), "node_modules" | "target" | "dist" | "public") {
                        scan(&path, word, found, seen);
                    }
                    continue;
                }
                let code = [".rs", ".ts", ".mts", ".tsx", ".sh"].iter().any(|e| name.ends_with(e));
                if code {
                    *seen += 1;
                    let text = std::fs::read_to_string(&path).unwrap_or_default();
                    found.extend(text.contains(word).then_some(path));
                }
            }
        }
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let (mut found, mut seen) = (Vec::new(), 0);
        for dir in ["crates", "src", "tests", "ui/src", "plugins", "scripts"] {
            scan(&root.join(dir), &format!(".{}.json", "issues"), &mut found, &mut seen);
        }
        assert!(seen > 500, "scanned {seen} files");
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].ends_with("ops/queue_move.rs"), "{found:?}");
    }
}
