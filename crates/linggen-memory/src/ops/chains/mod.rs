//! Chain scan — the condense stage's mechanical detector (see
//! `../../linggen/doc/memory-spec.md` §2 Condense).
//!
//! Semantic is append-mostly, so project truths accumulate **chains**:
//! same-subject rows where the newest completes or obsoletes the rest.
//! This endpoint computes them so the condense mission's agent (which is
//! Memory-tools-only and cannot script) never has to page the whole
//! store through its context. Read-only, zero-LLM — judgment and the
//! actual `replace_ids` merges belong to the caller.
//!
//! Five lists, selected by `kind`. Which rows each reads goes by their
//! `status` (`settle`): no scan reads a doubted row (`solve`), and no merge
//! scan one a doubt names (a question about several rows stands on one of
//! them). What a merge scan serves always has a `new` row in it: rows ruled
//! on (`solved`) are not served again by themselves, only beside a newer
//! one. The subject scan reads `new` rows alone.
//!
//! - **`cited`** (tier-1) — rows whose content cites another row's id
//!   verbatim. Citations are provable edges; connected components over
//!   them are auto-accept-quality chains.
//! - **`marker`** (tier-2) — rows carrying provisional-state language
//!   ("OPEN:", "uncommitted", "pending", …), each with its nearest
//!   stored-vector neighbors. Candidates only: the caller must confirm
//!   a real supersession before merging.
//! - **`subject`** (v2) — star clusters over stored vectors: a seed row
//!   plus every row within `SUBJECT_FLOOR` cosine of it, minimum
//!   [`SUBJECT_MIN_ROWS`] members. Feeds the digest pass — N same-subject
//!   rows condensed into one focused per-subject row (never one mega
//!   state row: clusters are seed-anchored and size-capped, not
//!   transitive-closure blobs).
//! - **`due`** — the review worklist: long-term rows that read as true for
//!   a period, then the rest, each the longest untouched first. At most
//!   [`due::DUE_NIGHTLY_CAP`] a call; a ruling moves the row to the back
//!   (`status: solved`), gives it new words, or takes it out (`solve`).
//! - **`solve`** — the old rows to check, whatever directory they are about:
//!   what `/linggen:solve` goes through.
//!
//! Every cluster carries `derived_only` — true when all member rows are
//! the agent's own notes (`from=derived`, `tier=semantic`). The merge
//! law gates on it: derived-only chains may be merged unattended;
//! anything touching the user's voice may not.

use crate::error::MemError;
use crate::handle::Memory;
use crate::memory::Memory as Row;
use crate::memory::{AccountScope, Filters, Origin, SortOrder, Tier};
use crate::ops::memory::settle;
use serde::Deserialize;
use serde_json::{json, Value};

mod cited;
mod due;
mod marker;
mod subject;

use cited::cited_chains;
use due::due_rows;
use marker::marker_candidates;
use subject::subject_clusters;

const DEFAULT_LIMIT: usize = 10;
/// The scan needs every semantic row in memory at once; the table is
/// low-volume by design (hundreds), so a flat fetch is fine.
const SCAN_FETCH_LIMIT: usize = 100_000;

#[derive(Debug, Deserialize)]
pub struct ChainsRequest {
    /// `cited` (default), `marker`, `subject`, `due` or `solve`.
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
    #[serde(default)]
    offset: Option<usize>,
    /// Only clusters mergeable unattended (every row an agent note).
    /// The condense mission passes true so user-voice clusters never
    /// pollute its worklist pages across runs.
    #[serde(default)]
    derived_only: bool,
    /// The rows looked at: the fitted scope (the home account's).
    #[serde(flatten)]
    scope: crate::ops::memory::dto::AccountScopeDTO,
}

pub(in crate::ops) async fn chains(state: &Memory, req: ChainsRequest) -> Result<Value, MemError> {
    let kind = req.kind.as_deref().unwrap_or("cited");
    let limit = req.limit.unwrap_or(DEFAULT_LIMIT).max(1);
    let offset = req.offset.unwrap_or(0);
    let whose = req.scope.scope();
    let own = req.derived_only;

    match kind {
        "cited" => merge_scan(state, whose, |rows| cited_chains(rows, limit, offset, own)).await,
        "marker" => {
            merge_scan(state, whose, |rows| marker_candidates(rows, limit, offset, own)).await
        }
        "subject" => {
            let now = chrono::Utc::now();
            merge_scan(state, whose, |rows| subject_clusters(rows, limit, offset, own, now)).await
        }
        "due" => {
            let rows = read(state, &settle::scanned(whose), SCAN_FETCH_LIMIT, 0).await?;
            Ok(due_rows(&rows, limit, chrono::Utc::now()))
        }
        "solve" => {
            let page = read(state, &settle::to_check(whose.clone()), limit, offset).await?;
            Ok(json!({
                "kind": "solve",
                "total": to_check(state, whose).await?,
                "offset": offset,
                "rows": page.iter().map(public_row).collect::<Vec<_>>(),
            }))
        }
        other => Err(MemError::bad_request(format!(
            "invalid kind {other:?}: expected \"cited\", \"marker\", \"subject\", \"due\", or \"solve\""
        ))),
    }
}

/// How many old rows of `whose` wait to be checked (`settle::to_check`):
/// the count the upkeep line, `days` and `stats` give (as `open_issues`, the
/// name hosts read), of the rows kind `solve` lists.
pub(in crate::ops) async fn to_check(state: &Memory, whose: AccountScope) -> Result<usize, MemError> {
    count(state, &settle::to_check(whose)).await
}

/// A merge scan over the rows it may read, saying how many are doubted or
/// ruled on: a filtered scan never reads as a clean store.
async fn merge_scan(
    state: &Memory,
    whose: AccountScope,
    scan: impl FnOnce(&[Row]) -> Value,
) -> Result<Value, MemError> {
    let mut rows = read(state, &settle::scanned(whose.clone()), SCAN_FETCH_LIMIT, 0).await?;
    let doubted = read(state, &settle::to_check(whose.clone()), SCAN_FETCH_LIMIT, 0).await?;
    rows.retain(|row| !doubted.iter().any(|d| d.content.contains(&row.id)));
    let all = count(state, &Filters::of(whose)).await?;
    let mut out = scan(&rows);
    let fresh = rows.iter().filter(|row| settle::plain(row)).count();
    out["ruled_skipped"] = json!(all.saturating_sub(fresh));
    Ok(out)
}

async fn read(state: &Memory, rows: &Filters, limit: usize, offset: usize) -> Result<Vec<Row>, MemError> {
    state
        .store
        .list(rows, SortOrder::Oldest, limit, offset)
        .await
        .map_err(|e| MemError::internal(e.context("listing semantic rows")))
}

async fn count(state: &Memory, rows: &Filters) -> Result<usize, MemError> {
    state.store.count_filtered(rows).await.map_err(MemError::internal)
}

// ── Shared helpers ──────────────────────────────────────────────────────────

/// The merge law's unattended-merge bar: the agent's own note, not the
/// user's voice, and never a core row.
fn is_derived_note(row: &Row) -> bool {
    row.origin == Origin::Derived && row.tier == Tier::Semantic
}

/// Row as the caller sees it — no vector (1024 floats of context noise).
fn public_row(row: &Row) -> Value {
    json!({
        "id": row.id,
        "content": row.content,
        "type": row.r#type.as_str(),
        "from": row.origin.as_str(),
        "tier": row.tier.as_str(),
        "scope": row.scope,
        "summary": row.summary,
        "indexed": row.indexed,
        "created_at": row.created_at,
        "updated_at": row.updated_at,
        "occurred_at": row.occurred_at,
        "review_at": row.review_at,
    })
}

/// A row fixture for the scans' unit tests.
#[cfg(test)]
fn row(id: &str, content: &str, origin: Origin) -> Row {
    let mut m = Row::new(content, crate::memory::MemoryType::Built, origin);
    m.id = id.to_string();
    m
}
