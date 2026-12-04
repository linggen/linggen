//! The store-state summary behind `POST /api/memory/stats`. Purely
//! mechanical — counts are LanceDB metadata reads, disk usage is a
//! directory walk, the rest is config/constants.

use serde::Deserialize;
use serde_json::{json, Value};
use std::path::Path;

use crate::error::MemError;
use crate::handle::Memory;
use crate::memory::store::Filters;
use crate::memory::types::Tier;
use crate::memory::AccountScope;
use crate::ops::memory::dto::AccountScopeDTO;

/// `stats`' body: whose rows are counted, as the call was fitted.
#[derive(Debug, Default, Deserialize)]
pub struct StatsRequest {
    #[serde(flatten)]
    pub scope: AccountScopeDTO,
}

/// Counts per tier and the archive — the asker's own rows — disk bytes, and
/// for the home account its upkeep (dream progress, old rows to check), with the
/// store's constants, in one answer. Another account is told its counts
/// alone: the upkeep records are the home account's.
pub(in crate::ops) async fn stats(state: &Memory, req: StatsRequest) -> Result<Value, MemError> {
    let whose = req.scope.scope();
    let core = count(&state.store, &whose, Some(Tier::Core)).await?;
    let semantic = count(&state.store, &whose, Some(Tier::Semantic)).await?;
    let episodic = count(&state.episodic, &whose, None).await?;
    // The archive: rows a replace_ids merge / digest expired out of live
    // memory. Counted separately — never inside the tier counts — and
    // surfaced so archived state stays visible state.
    let expired = state
        .store
        .count_expired(&whose)
        .await
        .map_err(MemError::internal)?;

    // Disk footprint. Both tables live inside the single LanceDB
    // database dir (`memory.lancedb/<table>.lance/`). Lance is
    // versioned append-only, so table dirs include historical versions
    // until compaction — this is honest "bytes on disk", not live-data
    // size. Total covers the whole memory dir (db + sidecars).
    let mem_dir = state.data_dir.join("memory");
    let db_dir = mem_dir.join("memory.lancedb");
    let semantic_bytes = dir_size(&db_dir.join("semantic.lance"));
    let episodic_bytes = dir_size(&db_dir.join("episodic.lance"));
    let total_bytes = dir_size(&mem_dir);

    // Last completed remember pass across all days — "last dream".
    let upkeep = match whose.is_home() {
        true => Some(upkeep_of(state, whose.clone()).await?),
        false => None,
    };
    let config = crate::ops::config::load(&state.data_dir).await;
    let (remembered_days, last_remembered_at, open_issues) = match upkeep {
        Some((days, last, issues)) => (json!(days), json!(last), json!(issues)),
        None => (Value::Null, Value::Null, Value::Null),
    };

    Ok(json!({
        "total": core + semantic + episodic,
        "per_tier": { "core": core, "semantic": semantic, "episodic": episodic },
        "expired": expired,
        "disk_bytes": {
            "semantic": semantic_bytes,
            "episodic": episodic_bytes,
            "total": total_bytes,
        },
        "remembered_days": remembered_days,
        "last_remembered_at": last_remembered_at,
        "open_issues": open_issues,
        "ttl_days": config.episodic_ttl_days,
        "schema_version": crate::memory::schema_version::STORE_SCHEMA_VERSION,
        "embedding_model": crate::embed::MODEL_REPO,
    }))
}

/// Live rows of `whose` in `store`, of `tier` when one is named.
async fn count(
    store: &crate::memory::MemoryStore,
    whose: &crate::memory::AccountScope,
    tier: Option<Tier>,
) -> Result<usize, MemError> {
    let filters = Filters {
        tier,
        ..Filters::of(whose.clone())
    };
    store
        .count_filtered(&filters)
        .await
        .map_err(MemError::internal)
}

/// The home account's upkeep: days remembered, the last remember pass,
/// old rows to check.
async fn upkeep_of(
    state: &Memory,
    whose: AccountScope,
) -> Result<(usize, Option<String>, usize), MemError> {
    let days = crate::ops::days::load(&state.data_dir).await;
    let last_remembered_at = days
        .days
        .values()
        .filter_map(|r| r.remembered_at)
        .max()
        .map(|t| t.to_rfc3339());
    let remembered_days = days
        .days
        .values()
        .filter(|r| r.remembered_at.is_some())
        .count();
    let open_issues = crate::ops::chains::to_check(state, whose).await?;
    Ok((remembered_days, last_remembered_at, open_issues))
}

/// Recursive on-disk size of a directory tree; 0 for a missing path.
/// Sync std::fs is fine here — the store dir is a few hundred files.
fn dir_size(path: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(path) else {
        return 0;
    };
    entries
        .flatten()
        .map(|e| {
            let p = e.path();
            match e.metadata() {
                Ok(m) if m.is_dir() => dir_size(&p),
                Ok(m) => m.len(),
                Err(_) => 0,
            }
        })
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dir_size_missing_path_is_zero() {
        assert_eq!(dir_size(Path::new("/nonexistent/path/xyz")), 0);
    }

    #[test]
    fn dir_size_counts_nested_files() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a"), b"12345").unwrap();
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        std::fs::write(dir.path().join("sub/b"), b"123").unwrap();
        assert_eq!(dir_size(dir.path()), 8);
    }
}
