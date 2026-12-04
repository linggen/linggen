//! Writes a replica made while its primary was offline.
//!
//! Each one is applied to the local copy at once (so it is searchable) and
//! queued here — `<data_dir>/memory/.outbox.json`, in order — as `{seq, verb,
//! args, replica_id, created_at, local_ids}`. When the primary answers again
//! the queue is replayed in order, then the replica pulls.
//!
//! The primary wins. A queued write whose target rows the primary changed in
//! the meantime is NOT applied; nor is one the primary refuses (its own
//! guards — the user-voice rule among them — run on every forwarded or
//! replayed write). Either way what the write said is kept on the primary
//! (`ops::memory::lost`: a log line on the row that won, set to `solve`) and
//! the touched rows are restored here from the primary's copy. Rows the local
//! apply created are always dropped after replay; the pull brings the
//! primary's own.

use anyhow::{anyhow, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

use crate::http::state::SharedState;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Queued {
    pub seq: u64,
    /// The route, e.g. `/api/memory/add`.
    pub verb: String,
    pub args: Value,
    pub replica_id: String,
    pub created_at: DateTime<Utc>,
    /// Rows the local apply created — dropped once the primary has the write.
    #[serde(default)]
    pub local_ids: Vec<String>,
}

fn path(data_dir: &Path) -> PathBuf {
    data_dir.join("memory").join(".outbox.json")
}

pub fn load(data_dir: &Path) -> Vec<Queued> {
    std::fs::read_to_string(path(data_dir))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

fn save(data_dir: &Path, q: &[Queued]) -> std::io::Result<()> {
    let p = path(data_dir);
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = p.with_extension("json.tmp");
    std::fs::write(
        &tmp,
        serde_json::to_vec_pretty(q).map_err(std::io::Error::other)?,
    )?;
    std::fs::rename(tmp, p)
}

pub fn len(data_dir: &Path) -> usize {
    load(data_dir).len()
}

/// The one lock around every change to the outbox: a queued write
/// ([`push`]) and a replayed one's removal ([`replay`]). Held for the file
/// work only, never across a call to the primary.
static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Read, change and save the outbox under [`LOCK`]. A file that does not
/// read or parse is set aside under a new name first, never written over.
fn modify<R>(data_dir: &Path, f: impl FnOnce(&mut Vec<Queued>) -> R) -> std::io::Result<R> {
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut q = read_for_change(data_dir)?;
    let out = f(&mut q);
    save(data_dir, &q)?;
    Ok(out)
}

/// The queue as it is on disk: missing is empty; unreadable is moved aside
/// (said in the log) and the queue starts again.
fn read_for_change(data_dir: &Path) -> std::io::Result<Vec<Queued>> {
    let p = path(data_dir);
    let text = match std::fs::read_to_string(&p) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return set_aside(&p, &e.to_string()),
    };
    match serde_json::from_str(&text) {
        Ok(q) => Ok(q),
        Err(e) => set_aside(&p, &e.to_string()),
    }
}

fn set_aside(p: &Path, why: &str) -> std::io::Result<Vec<Queued>> {
    let aside = p.with_extension(format!(
        "json.unreadable-{}",
        Utc::now().format("%Y%m%dT%H%M%S%.6fZ")
    ));
    std::fs::rename(p, &aside)?;
    tracing::warn!(
        "replica: the outbox did not read ({why}); set aside as {}",
        aside.display()
    );
    Ok(Vec::new())
}

/// Queue one write, after its local apply.
pub fn push(state: &SharedState, verb: &str, args: Value, local_ids: Vec<String>) -> Result<()> {
    let replica_id = state.replica.snapshot().device_id.unwrap_or_default();
    modify(&state.data_dir, |q| {
        let seq = q.last().map_or(1, |e| e.seq + 1);
        q.push(Queued {
            seq,
            verb: verb.to_string(),
            args,
            replica_id,
            created_at: Utc::now(),
            local_ids,
        });
    })?;
    Ok(())
}

/// The primary did not answer — stop and keep the rest queued.
#[derive(Debug)]
pub struct Offline;

impl std::fmt::Display for Offline {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("primary offline")
    }
}

impl std::error::Error for Offline {}

/// The primary answered but cannot replay this write yet.
#[derive(Debug)]
pub(super) struct WarmupRefusal(pub crate::call::Reply);

impl std::fmt::Display for WarmupRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("primary memory is warming up")
    }
}

impl std::error::Error for WarmupRefusal {}

/// Replay the queue in order. Stops at the first unanswered or warming call.
pub async fn replay(state: &SharedState) -> Result<()> {
    let Some((base, token)) = state.replica.upstream() else {
        return Ok(());
    };
    loop {
        let q = load(&state.data_dir);
        let Some(first) = q.first().cloned() else {
            return Ok(());
        };
        replay_one(state, &base, &token, &first).await?;
        modify(&state.data_dir, |q| q.retain(|e| e.seq != first.seq))?;
    }
}

async fn replay_one(state: &SharedState, base: &str, token: &str, e: &Queued) -> Result<()> {
    let targets = target_ids(&e.verb, &e.args);
    if changed_since(base, token, &targets, e.created_at).await? {
        let note =
            "changed on the primary while this machine was offline; the primary's version stands";
        return settle_refused(state, base, token, e, &targets, note).await;
    }
    let resp = super::write_http()
        .post(format!("{base}{}", e.verb))
        .header(super::DEVICE_HEADER, token)
        .json(&e.args)
        .send()
        .await
        .map_err(|_| Offline)?;
    let status = resp.status();
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    if status.is_success() {
        drop_local(state, &e.local_ids).await;
        return Ok(());
    }
    let why = body["error"].as_str().unwrap_or("refused");
    if body["code"].as_str() == Some(crate::ErrorCode::WarmingUp.code()) {
        // Temporary refusal: keep the queued write and its local row.
        return Err(WarmupRefusal(crate::call::Reply::Primary {
            status: status.as_u16(),
            body,
        })
        .into());
    }
    let note = format!("the primary refused a write queued offline: {why}");
    settle_refused(state, base, token, e, &targets, &note).await
}

/// Primary wins: what the write said is kept there, and the touched rows
/// are put back here the way the primary has them.
async fn settle_refused(
    state: &SharedState,
    base: &str,
    token: &str,
    e: &Queued,
    targets: &[String],
    why: &str,
) -> Result<()> {
    if let Some(said) = said(&e.verb, &e.args) {
        let note = format!("{why} ({} from replica {}) — it said: {said}", e.verb, e.replica_id);
        keep_there(base, token, &lost(e, targets, &note)).await?;
    } else {
        tracing::info!("replica: {why}: {} had no words to keep", e.verb);
    }
    drop_local(state, &e.local_ids).await;
    restore(state, base, token, targets).await
}

/// Post a lost write. Its words leave this machine's copy next, so a primary
/// that cannot take them now (warming up, failing) leaves the write queued.
async fn keep_there(base: &str, token: &str, lost: &Value) -> Result<()> {
    let resp = super::write_http()
        .post(format!("{base}/api/memory/issue_add"))
        .header(super::DEVICE_HEADER, token)
        .json(lost)
        .send()
        .await
        .map_err(|_| Offline)?;
    let status = resp.status();
    if status.is_success() {
        return Ok(());
    }
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    if body["code"].as_str() == Some(crate::ErrorCode::WarmingUp.code()) {
        return Err(WarmupRefusal(crate::call::Reply::Primary {
            status: status.as_u16(),
            body,
        })
        .into());
    }
    if status.is_server_error() {
        return Err(Offline.into());
    }
    tracing::warn!("replica: the primary did not keep a lost write ({status}): {lost}");
    Ok(())
}

/// A lost write as the primary takes it (`ops::memory::lost`): the rows it
/// named, the line, and its own words as a row — with the account this
/// machine's fitting put on it, which decides whose rows it may touch there.
fn lost(e: &Queued, targets: &[String], note: &str) -> Value {
    const OF_THE_ROW: [&str; 11] = [
        "type", "from", "cwd", "root", "global", "host", "source_session", "account_id",
        "account_name", "account", "home",
    ];
    let mut row = serde_json::Map::new();
    for key in OF_THE_ROW {
        if let Some(v) = e.args.get(key).filter(|v| !v.is_null()) {
            row.insert(key.into(), v.clone());
        }
    }
    if let Some(words) = words(&e.args) {
        row.insert("content".into(), json!(words));
    }
    let mut out = json!({
        "kind": super::forward::CONFLICT_KIND,
        "row_ids": targets,
        "note": note,
    });
    for key in ["account", "home"] {
        if let Some(v) = row.get(key) {
            out[key] = v.clone();
        }
    }
    out["row"] = Value::Object(row);
    out
}

/// The text a write carried: one row's, or every row's of a batch.
fn words(args: &Value) -> Option<String> {
    if let Some(content) = args["content"].as_str() {
        return Some(content.to_string());
    }
    let facts = args["facts"].as_array()?;
    let all: Vec<&str> = facts.iter().filter_map(|f| f["content"].as_str()).collect();
    (!all.is_empty()).then(|| all.join("\n"))
}

/// What a write asked for, in words for its log line: its text, else the
/// fields it set. `None` for one that says nothing about a row (a heat
/// count, a day's stamp).
fn said(verb: &str, args: &Value) -> Option<String> {
    if let Some(words) = words(args) {
        return Some(words);
    }
    match verb {
        "/api/memory/delete" => Some("delete this row".into()),
        "/api/memory/issue_add" => args["note"].as_str().map(str::to_string),
        "/api/memory/update" => {
            const FIELDS: [&str; 10] = [
                "log_line", "status", "tier", "type", "from", "scope", "global", "summary",
                "indexed", "outcome",
            ];
            let set: Vec<String> = FIELDS
                .iter()
                .filter_map(|f| args.get(*f).filter(|v| !v.is_null()).map(|v| format!("{f} = {v}")))
                .collect();
            (!set.is_empty()).then(|| set.join(", "))
        }
        _ => None,
    }
}

/// Rows a write would change on the primary: what it replaces or edits. A
/// heat count edits none: it adds to the row whatever happened to it.
pub fn target_ids(verb: &str, args: &Value) -> Vec<String> {
    let counts = |field: &str| args[field].as_u64().is_some_and(|n| n > 0);
    if counts("bump_recalled") || counts("bump_used") {
        return Vec::new();
    }
    let mut ids: Vec<String> = args["replace_ids"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let by_id = matches!(verb, "/api/memory/update" | "/api/memory/delete");
    if let (true, Some(id)) = (by_id, args["id"].as_str()) {
        ids.push(id.to_string());
    }
    ids
}

/// Did the primary touch any of these rows after `since` (or remove them)?
async fn changed_since(
    base: &str,
    token: &str,
    ids: &[String],
    since: DateTime<Utc>,
) -> Result<bool> {
    if ids.is_empty() {
        return Ok(false);
    }
    let data = fetch_rows(base, token, ids).await?;
    let gone = data["tombstones"].as_array().is_some_and(|t| !t.is_empty());
    let touched = data["rows"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|r| row_time(&r["row"]).is_some_and(|t| t > since));
    Ok(gone || touched)
}

/// The latest of a row's own clocks.
fn row_time(row: &Value) -> Option<DateTime<Utc>> {
    ["updated_at", "expired_at", "created_at"]
        .iter()
        .filter_map(|k| row[*k].as_str())
        .filter_map(|s| s.parse::<DateTime<Utc>>().ok())
        .max()
}

async fn fetch_rows(base: &str, token: &str, ids: &[String]) -> Result<Value> {
    let resp = super::http()
        .get(format!("{base}/api/sync/rows"))
        .query(&[("ids", ids.join(","))])
        .header(super::DEVICE_HEADER, token)
        .send()
        .await
        .map_err(|_| Offline)?;
    let body: Value = resp.json().await?;
    body.get("data")
        .cloned()
        .ok_or_else(|| anyhow!("no data from the primary"))
}

/// Put these rows back exactly as the primary has them.
async fn restore(state: &SharedState, base: &str, token: &str, ids: &[String]) -> Result<()> {
    if ids.is_empty() {
        return Ok(());
    }
    let data = fetch_rows(base, token, ids).await?;
    super::pull::apply_value(state, &data)
        .await
        .map_err(|e| anyhow!(e.message))
}

async fn drop_local(state: &SharedState, ids: &[String]) {
    for id in ids {
        let _ = state.store.delete(id).await;
        let _ = state.episodic.delete(id).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets_are_what_a_write_replaces_or_edits() {
        let add = json!({ "content": "x", "replace_ids": ["a", "b"] });
        assert_eq!(target_ids("/api/memory/add", &add), vec!["a", "b"]);
        let upd = json!({ "id": "c", "content": "y" });
        assert_eq!(target_ids("/api/memory/update", &upd), vec!["c"]);
        assert!(target_ids("/api/memory/add", &json!({ "content": "z" })).is_empty());
        assert!(target_ids("/api/memory/issue_add", &json!({ "id": "q" })).is_empty());
    }

    /// Writes queued at once each take a sequence number of their own and
    /// all stay queued.
    #[tokio::test]
    async fn concurrent_pushes_each_queue_once() {
        let dir = tempfile::tempdir().unwrap();
        let state = crate::hosted::open_quiet_fake(dir.path(), String::new())
            .await
            .unwrap();
        let start = std::sync::Arc::new(std::sync::Barrier::new(16));
        let threads: Vec<_> = (0..16)
            .map(|i| {
                let (state, start) = (state.clone(), std::sync::Arc::clone(&start));
                std::thread::spawn(move || {
                    start.wait();
                    push(&state, "/api/memory/add", json!({ "content": i }), Vec::new())
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap().unwrap();
        }
        let mut seqs: Vec<u64> = load(dir.path()).iter().map(|e| e.seq).collect();
        seqs.sort();
        seqs.dedup();
        assert_eq!(seqs.len(), 16, "{seqs:?}");
    }

    #[test]
    fn a_rows_clock_is_its_latest_stamp() {
        let row = json!({
            "created_at": "2026-10-01T00:00:00Z",
            "updated_at": "2026-10-03T00:00:00Z",
        });
        assert_eq!(
            row_time(&row).unwrap(),
            "2026-10-03T00:00:00Z".parse::<DateTime<Utc>>().unwrap()
        );
    }
}
