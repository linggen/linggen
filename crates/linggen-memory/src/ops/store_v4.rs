//! The store's step to v4 (2026-12-23, `doc/memory-spec.md` § Fields): the
//! columns the dream fills for facts about the person
//! (`schema::cue_columns`).
//!
//! It runs where v3's does, right after it: [`crate::hosted`]'s open, before
//! anything is served. In order, each part safe to run again after a crash:
//! 1. a copy of the store (`backups/schema-v4-<ts>/`);
//! 2. the sidecar set to 4: from here an older engine refuses the store. It
//!    writes rows whole from the fields it knows, so an edit there would
//!    empty the new ones without a word;
//! 3. on a replica, its cursor set back to 0: it pulls every row once more,
//!    with what the primary's dream filled while this machine could not
//!    keep it;
//! 4. the columns added, empty. No row is read or written: the dream fills
//!    them, some a night (`ops::cues`).
//! An error fails the open: a store half moved is never served.

use crate::memory::{schema_version, MemoryStore};
use crate::replica::state::{ReplicaFile, Role};
use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

/// What this step moves a store to.
const VERSION: u32 = 4;

/// Move the store at `data_dir` to v4 if a table lacks one of its columns.
/// Answers where the copy is; `None` when there was nothing to do.
pub(crate) async fn run(data_dir: &Path, stores: [&MemoryStore; 2]) -> Result<Option<PathBuf>> {
    let mut lacking = false;
    for store in stores {
        lacking |= store.lacks_cue_columns().await?;
    }
    if !lacking {
        schema_version::stamp_current(data_dir)?;
        return Ok(None);
    }
    let copy = crate::ops::migration::backup_store(data_dir, crate::memory::backups::SCHEMA_V4)
        .context("copying the store before its step to v4")?;
    schema_version::write_version(data_dir, VERSION)?;
    pull_again(data_dir)?;
    for store in stores {
        store.add_cue_columns().await?;
    }
    tracing::info!("memory: store moved to v4 (copy in {copy:?})");
    Ok(Some(copy))
}

fn pull_again(data_dir: &Path) -> Result<()> {
    let mut file = ReplicaFile::load(data_dir);
    if file.role() == Role::Primary || file.cursor == 0 {
        return Ok(());
    }
    file.cursor = 0;
    file.save(data_dir)
        .context("setting the replica's cursor back")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::schema_version::{classify, read_version, write_version, Compat};
    use crate::memory::{Memory as Row, MemoryType, Origin, Tier};

    /// A store as a v3 build left it: one row in each table, sidecar 3.
    async fn v3_store(dir: &Path) -> [Row; 2] {
        let semantic = MemoryStore::open_semantic(dir).await.unwrap();
        let episodic = MemoryStore::open_episodic(dir).await.unwrap();
        semantic.as_a_v3_table().await;
        episodic.as_a_v3_table().await;
        let long = Row::new("Alex keeps bees", MemoryType::Fact, Origin::User);
        let mut short = Row::new("Alex moved in June", MemoryType::Fact, Origin::User);
        short.tier = Tier::Episodic;
        semantic.insert(std::slice::from_ref(&long)).await.unwrap();
        episodic.insert(std::slice::from_ref(&short)).await.unwrap();
        write_version(dir, 3).unwrap();
        [long, short]
    }

    fn copies(dir: &Path) -> usize {
        std::fs::read_dir(crate::memory::backups::backups_dir(dir))
            .map(|all| {
                all.flatten()
                    .filter(|e| e.file_name().to_string_lossy().starts_with("schema-v4-"))
                    .count()
            })
            .unwrap_or(0)
    }

    #[tokio::test]
    async fn a_v3_store_moves_to_v4_at_its_open_and_once() {
        let dir = tempfile::tempdir().unwrap();
        let [long, short] = v3_store(dir.path()).await;
        assert_eq!(classify(dir.path()), Compat::Migrate { from: 3 });
        for _ in 0..2 {
            let state = crate::hosted::open_quiet_fake(dir.path(), String::new())
                .await
                .unwrap();
            assert_eq!(read_version(dir.path()), Some(4));
            for (store, row) in [(&state.store, &long), (&state.episodic, &short)] {
                assert!(!store.lacks_cue_columns().await.unwrap());
                assert_eq!(
                    store.get(&row.id).await.unwrap().as_ref(),
                    Some(row),
                    "nothing in a row changes"
                );
            }
            assert_eq!(copies(dir.path()), 1);
        }
    }

    /// Cut short after the sidecar and one table: the next open finishes it.
    #[tokio::test]
    async fn a_step_cut_short_is_finished_by_the_next_open() {
        let dir = tempfile::tempdir().unwrap();
        v3_store(dir.path()).await;
        write_version(dir.path(), VERSION).unwrap();
        MemoryStore::open_semantic(dir.path())
            .await
            .unwrap()
            .add_cue_columns()
            .await
            .unwrap();
        let state = crate::hosted::open_quiet_fake(dir.path(), String::new())
            .await
            .unwrap();
        assert!(!state.episodic.lacks_cue_columns().await.unwrap());
        assert_eq!(read_version(dir.path()), Some(4));
    }

    #[tokio::test]
    async fn a_replica_pulls_everything_once_more() {
        let dir = tempfile::tempdir().unwrap();
        v3_store(dir.path()).await;
        let file = ReplicaFile {
            primary: Some("127.0.0.1:1".into()),
            cursor: 40,
            ..Default::default()
        };
        file.save(dir.path()).unwrap();
        let state = crate::hosted::open_quiet_fake(dir.path(), String::new())
            .await
            .unwrap();
        assert_eq!(state.replica.snapshot().cursor, 0);
    }
}
