//! Writes that arrive before the embedding model is warm: kept on disk and
//! applied, in order and with their embeddings, once it is.
//!
//! On a new Mac the model is fetched on its first load (about 1.2 GB), so
//! for minutes after install nothing can be embedded — and a newcomer's
//! first talks are when Ling learns the most about them. A write is never
//! refused for that: [`keep_or_run`] is the one place that decides, for
//! every caller of `Memory::run`.
//!
//! - Kept: `add`, `add_batch` and an `update` with new words that come after a warm-up was
//!   started and before it succeeded and everything kept earlier was
//!   applied (a load that failed is tried again; an engine stopped first keeps them for its next start). In the
//!   warm-up's first `WARM_WAIT` a write waits for it first, so after an
//!   ordinary restart it still lands with its id — but it is kept before its
//!   caller stops waiting ([`ANSWER_MARGIN`]): a caller that hears nothing
//!   takes the write for lost and sends it again. A store with no warm-up
//!   (memory's CLI with the engine down) loads lazily and keeps nothing.
//! - Where: `<data_dir>/memory/.kept-writes.json`, in order, as
//!   `{seq, verb, args, kept_at}`. The args are the fitted ones
//!   (`call::who::fit`): the account is the one at the time of the call, and
//!   a sign-in or sign-out before the apply does not move the row.
//! - Applied by [`apply_all`] after the warm-up succeeds, through the same
//!   verbs (dedup, the account rules and every guard run then). A write
//!   refused at that point is moved to `.kept-writes.refused.json` with the
//!   reason, and logged — never dropped unseen, never blocking the rest.
//! - The answer says the write is kept (`action: "kept"`): saved, applied
//!   once memory is ready, with no row id until then.
//!
//! Sibling of the replica outbox (`replica/outbox.rs`), which keeps writes
//! for a primary that is away; this one keeps them for a model not loaded.

use crate::embed::Patience;
use crate::error::MemError;
use crate::handle::Memory;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

/// How long before its caller stops waiting a write is kept, so that the
/// answer still reaches the caller.
const ANSWER_MARGIN: Duration = Duration::from_secs(1);

/// The wait of a caller that sets no bound of its own: the whole warm-up
/// bound.
pub(crate) const FULL_WAIT: Duration = crate::embed::WARM_WAIT.saturating_add(ANSWER_MARGIN);

/// How a call whose caller waits `wait` waits for the warm-up: to the bound
/// counted from the warm-up's start, and answered before the caller stops
/// waiting. A write past it is kept; a search is answered that memory is
/// getting ready (`call::getting_ready`).
pub(super) fn patience_within(wait: Duration) -> Patience {
    Patience::WaitFromStart { at_most: wait.saturating_sub(ANSWER_MARGIN) }
}

/// Whether a write is kept while the model warms: one that brings words to
/// embed. An update that changes no words (status, tier, summary, scope)
/// needs no model and runs at once, warming or not; one with a `log_line`
/// gets new words (`ops::memory::update`) and is kept.
fn brings_words(verb: &str, args: &Value) -> bool {
    match verb {
        "add" | "add_batch" => true,
        "update" => args.get("content").is_some() || args.get("log_line").is_some(),
        _ => false,
    }
}

/// What a kept write answers. The model reads it: it may say it saved it.
pub const KEPT_NOTE: &str = "Saved. Memory is still loading its model; this write is kept on disk and applied, in order, once it is ready. It has no id and is not in search until then.";

/// Whether every kept write has been applied since the model became warm
/// (then writes run at once). Behind one lock with the file, so a write
/// cannot slip between the drain's last look and its end, nor overtake an
/// older kept one.
#[derive(Default)]
pub(crate) struct Kept {
    drained: tokio::sync::Mutex<bool>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Entry {
    seq: u64,
    verb: String,
    args: Value,
    kept_at: DateTime<Utc>,
}

#[derive(Debug, Serialize, Deserialize)]
struct Refused {
    #[serde(flatten)]
    entry: Entry,
    refused_at: DateTime<Utc>,
    why: String,
}

fn path(data_dir: &Path) -> PathBuf {
    data_dir.join("memory").join(".kept-writes.json")
}

fn refused_path(data_dir: &Path) -> PathBuf {
    data_dir.join("memory").join(".kept-writes.refused.json")
}

/// How many writes are kept and not applied yet.
pub fn len(data_dir: &Path) -> usize {
    std::fs::read_to_string(path(data_dir))
        .ok()
        .and_then(|text| serde_json::from_str::<Vec<Entry>>(&text).ok())
        .map_or(0, |q| q.len())
}

/// THE decision for a write: keep it for later (its answer), or let it run
/// now (`None`). `args` are fitted to their caller already; `wait` is how
/// long the caller waits for the answer.
pub(crate) async fn keep_or_run(
    state: &Memory,
    verb: &str,
    args: &Value,
    wait: Duration,
) -> Result<Option<Value>, MemError> {
    if !brings_words(verb, args) || !state.embedder.warmup_started() {
        return Ok(None);
    }
    // In the warm-up's first moments (an ordinary restart warms in about
    // 12 s) a write waits for it and lands with its id, as before.
    let _ = state.embedder.warming(patience_within(wait)).await;
    let mut drained = state.kept.drained.lock().await;
    if *drained {
        return Ok(None);
    }
    let file = path(&state.data_dir);
    // Warm with nothing kept before it: run now, ahead of the drain task.
    if state.embedder.is_ready() && read::<Entry>(&file).is_ok_and(|q| q.is_empty()) {
        *drained = true;
        return Ok(None);
    }
    let entry = |seq| Entry {
        seq,
        verb: verb.to_string(),
        args: args.clone(),
        kept_at: Utc::now(),
    };
    modify(&file, |q: &mut Vec<Entry>| {
        let seq = q.last().map_or(1, |e| e.seq + 1);
        q.push(entry(seq));
    })
    .map_err(|e| MemError::internal(anyhow::anyhow!("could not keep the write: {e}")))?;
    tracing::info!(verb, "memory: a write kept until the model is warm");
    Ok(Some(json!({ "action": "kept", "note": KEPT_NOTE })))
}

/// Apply every kept write in order, then let writes run at once. Called
/// once the warm-up has succeeded; a write kept meanwhile is applied too.
pub(crate) async fn apply_all(state: &Arc<Memory>) {
    let file = path(&state.data_dir);
    loop {
        let next = {
            let mut drained = state.kept.drained.lock().await;
            match read::<Entry>(&file).map(|q| q.into_iter().next()) {
                Ok(Some(entry)) => entry,
                Ok(None) => {
                    *drained = true;
                    return;
                }
                Err(e) => {
                    tracing::warn!(
                        "memory: kept writes not readable, left for the next start: {e}"
                    );
                    return;
                }
            }
        };
        let outcome = state
            .apply_kept(&next.verb, next.args.clone())
            .await
            .and_then(crate::call::Reply::into_result);
        let _drained = state.kept.drained.lock().await;
        if let Err(error) = &outcome {
            set_aside(&state.data_dir, &next, &error.message);
        }
        if let Err(e) = modify(&file, |q: &mut Vec<Entry>| q.retain(|e| e.seq != next.seq)) {
            // Stop rather than apply it again: the rest wait for the next start.
            tracing::warn!("memory: an applied kept write could not be removed: {e}");
            return;
        }
    }
}

fn set_aside(data_dir: &Path, entry: &Entry, why: &str) {
    tracing::warn!(verb = %entry.verb, "memory: a kept write was refused when applied: {why}");
    let refused = Refused {
        entry: entry.clone(),
        refused_at: Utc::now(),
        why: why.to_string(),
    };
    if let Err(e) = modify(&refused_path(data_dir), |q: &mut Vec<Refused>| {
        q.push(refused)
    }) {
        tracing::warn!("memory: the refused kept write could not be recorded: {e}");
    }
}

/// A list file: missing is empty; one that does not parse (cut short by a
/// power loss) is set aside under a new name, said in the log, and the list
/// starts again — never written over, never blocking every write after it.
fn read<T: serde::de::DeserializeOwned>(file: &Path) -> std::io::Result<Vec<T>> {
    let text = match std::fs::read_to_string(file) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    match serde_json::from_str(&text) {
        Ok(list) => Ok(list),
        Err(e) => {
            let stamp = Utc::now().format("%Y%m%dT%H%M%S%.6fZ");
            let aside = file.with_extension(format!("json.unreadable-{stamp}"));
            std::fs::rename(file, &aside)?;
            tracing::warn!(
                "memory: {} did not read ({e}); set aside as {}",
                file.display(),
                aside.display()
            );
            Ok(Vec::new())
        }
    }
}

/// Read, change and save a list file (written to a temporary file, then
/// renamed over: a crash leaves the old list or the new one). The caller
/// holds [`Kept`]'s lock.
fn modify<T: Serialize + serde::de::DeserializeOwned>(
    file: &Path,
    change: impl FnOnce(&mut Vec<T>),
) -> std::io::Result<()> {
    let mut list = read(file)?;
    change(&mut list);
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = file.with_extension("json.tmp");
    let mut out = std::fs::File::create(&tmp)?;
    std::io::Write::write_all(
        &mut out,
        &serde_json::to_vec_pretty(&list).map_err(std::io::Error::other)?,
    )?;
    out.sync_all()?;
    std::fs::rename(tmp, file)
}

#[cfg(test)]
#[path = "kept_tests.rs"]
mod tests;
