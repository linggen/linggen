//! A write that lost: queued on another machine while this primary was out
//! of reach, then not taken (the row had changed here, or a guard refused
//! it). Nobody's words are thrown away: what it said is kept as a log line
//! on the row that won, which becomes `todo` (`settle`).
//!
//! The replica sends it (`replica::outbox`), at the path the review queue
//! was filed at, with that queue's fields: a machine one release older
//! still sends `kind`, `row_ids` and `note`, and takes the same from a
//! newer one. `kind` decides nothing here.

use super::dto::{AccountScopeDTO, AddRequest};
use super::{links, settle, stores_for_read, write};
use crate::error::MemError;
use crate::handle::Memory;
use crate::memory::Memory as Row;
use crate::memory::{AccountScope, MemoryStore};
use crate::ops::days::today_local;
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::Arc;

#[derive(Debug, Deserialize)]
pub struct LostWriteRequest {
    /// The rows the write would have changed.
    #[serde(default)]
    row_ids: Vec<String>,
    /// Why it was not taken and what it said: the line.
    note: String,
    /// The write's own words as a row (an `add`'s fields), for when no row
    /// is left to say it on; without `content` when it had none. An older
    /// replica does not send it.
    #[serde(default)]
    row: Option<Value>,
    #[serde(flatten)]
    scope: AccountScopeDTO,
}

/// What an older replica's lost write is called: it sends the note alone.
const NO_WORDS_SENT: &str = "A write made on another machine was not taken here";

pub(in crate::ops) async fn lost_write(
    state: &Memory,
    req: LostWriteRequest,
) -> Result<Value, MemError> {
    let note = settle::one_line(&req.note);
    if note.is_empty() {
        return Err(MemError::bad_request("note is required"));
    }
    let whose = req.scope.scope();
    if let Some((store, won)) = winner(state, &req.row_ids, &whose).await? {
        return on_the_winner(state, &store, &won, &whose, &note).await;
    }
    // No row won (it was deleted here, or the write was a new row): its
    // words are kept as an open short-term row, which nothing sweeps.
    let words = req.row.unwrap_or_else(|| json!({ "content": NO_WORDS_SENT }));
    if words["content"].as_str().is_none_or(|c| c.trim().is_empty()) {
        tracing::info!("memory: a write that lost had no words and no row is left: {note}");
        return Ok(json!({ "action": "none" }));
    }
    on_its_own(state, words, &note).await
}

/// The newest row in use of those the write named, an archived one standing
/// for the row that took its place.
async fn winner(
    state: &Memory,
    ids: &[String],
    whose: &AccountScope,
) -> Result<Option<(Arc<MemoryStore>, Row)>, MemError> {
    let mut won: Option<(Arc<MemoryStore>, Row)> = None;
    for id in ids {
        let Some(found) = in_use(state, id, whose).await? else {
            continue;
        };
        let newer = |(_, w): &(Arc<MemoryStore>, Row)| {
            w.activity_timestamp() < found.1.activity_timestamp()
        };
        if won.as_ref().is_none_or(newer) {
            won = Some(found);
        }
    }
    Ok(won)
}

/// How many times a row may have been replaced since the write was queued.
const MAX_SUCCESSORS: usize = 16;

async fn in_use(
    state: &Memory,
    id: &str,
    whose: &AccountScope,
) -> Result<Option<(Arc<MemoryStore>, Row)>, MemError> {
    let mut id = id.to_string();
    for _ in 0..MAX_SUCCESSORS {
        let mut found = None;
        for store in stores_for_read(state, None) {
            if let Some(row) = store.get(&id).await? {
                found = whose.admits(&row).then_some((store, row));
                break;
            }
        }
        let Some((store, row)) = found else {
            return Ok(None);
        };
        if row.expired_at.is_none() {
            return Ok(Some((store, row)));
        }
        let Some(successor) = row.superseded_by else {
            return Ok(None);
        };
        id = successor;
    }
    Ok(None)
}

/// The line on the row that won. Not an edit of it (`updated_at` stays):
/// another write queued before it was doubted has not lost to this one.
async fn on_the_winner(
    state: &Memory,
    store: &MemoryStore,
    won: &Row,
    whose: &AccountScope,
    note: &str,
) -> Result<Value, MemError> {
    let mut patch = settle::doubt(won, &today_local(), note);
    if let Some(content) = patch.content.clone().filter(|c| *c != won.content) {
        patch.vector = Some(Some(embed(state, &content).await?));
        patch.links = Some(links::derive(state, whose, &content, &won.id).await?);
    }
    store.update_quiet(&won.id, &patch).await?;
    Ok(json!({ "action": "noted", "fact": { "id": won.id } }))
}

/// An open short-term row holding the write's own words, and the note under
/// them. Sent again, it is the row already there.
async fn on_its_own(state: &Memory, words: Value, note: &str) -> Result<Value, MemError> {
    let req: AddRequest =
        serde_json::from_value(words).map_err(|e| MemError::bad_request(format!("row: {e}")))?;
    let Some((mut row, whose)) = write::lost_row(req)? else {
        return Err(MemError::bad_request("row has no content"));
    };
    settle::doubt(&row, &today_local(), note).apply(&mut row);
    let there = state
        .episodic
        .find_exact_content_public(&row.content, row.r#type, &[], &whose)
        .await?;
    if let Some(there) = there {
        return Ok(json!({ "action": "noted", "fact": { "id": there.id } }));
    }
    row.vector = Some(embed(state, &row.content).await?);
    row.links = Some(links::derive(state, &whose, &row.content, &row.id).await?);
    state.episodic.insert(std::slice::from_ref(&row)).await?;
    Ok(json!({ "action": "added", "fact": { "id": row.id } }))
}

async fn embed(state: &Memory, text: &str) -> Result<Vec<f32>, MemError> {
    state
        .embedder()
        .await?
        .embed_passage(text.to_string())
        .await
        .map_err(MemError::internal)
}
