//! What an app's news was about, once it was told: the keys a moment named
//! (`Moment::about`) whose wake really said a line. Kept on disk beside the
//! account's waiting moments, so an app that offers the same news again —
//! after a restart, or from a save rolled back to before it was told — hears
//! that it was said, and she never says it twice. Read and written by `kept`,
//! which knows whose account it is.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::Moment;

const FILE: &str = "said.json";
/// The most keys kept of one app; the oldest go first.
const MAX_PER_APP: usize = 256;
/// A key said longer ago than this is forgotten.
const FORGET_SECS: u64 = 180 * 24 * 3600;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Key {
    app: String,
    key: String,
    at: u64,
}

/// One account's said keys, oldest first.
#[derive(Debug, Default)]
pub(super) struct Said {
    keys: Vec<Key>,
}

#[derive(Serialize, Deserialize)]
struct Stored {
    v: u32,
    said: Vec<Key>,
}

/// The said keys' file, beside the kept moments' file `kept`.
fn beside(kept: &Path) -> PathBuf {
    kept.with_file_name(FILE)
}

impl Said {
    /// The said keys kept beside `kept`; none when the file is missing or
    /// does not read.
    pub(super) fn read(kept: &Path) -> Self {
        let file = beside(kept);
        let Ok(bytes) = std::fs::read(&file) else {
            return Self::default();
        };
        match serde_json::from_slice::<Stored>(&bytes) {
            Ok(stored) => Self { keys: stored.said },
            Err(e) => {
                tracing::warn!("[yinyue-moments] {} does not read ({e})", file.display());
                Self::default()
            }
        }
    }

    /// Written whole, beside `kept`.
    pub(super) fn write(&self, kept: &Path) -> std::io::Result<()> {
        let body = serde_json::to_vec_pretty(&Stored {
            v: 1,
            said: self.keys.clone(),
        })?;
        super::kept::write_whole(&beside(kept), &body)
    }

    /// The keys of `m` already said, in its order.
    pub(super) fn of(&self, m: &Moment) -> Vec<String> {
        let said = |key: &&String| self.keys.iter().any(|k| k.app == m.app && k.key == **key);
        m.about.iter().filter(said).cloned().collect()
    }

    /// The keys of `told` were said at `now`. Old ones are pruned here.
    pub(super) fn note(&mut self, told: &[Moment], now: u64) {
        for m in told {
            for key in &m.about {
                self.keys.retain(|k| k.app != m.app || k.key != *key);
                self.keys.push(Key {
                    app: m.app.clone(),
                    key: key.clone(),
                    at: now,
                });
            }
        }
        self.keys.retain(|k| now.saturating_sub(k.at) < FORGET_SECS);
        for m in told {
            let of_app = self.keys.iter().filter(|k| k.app == m.app).count();
            let mut over = of_app.saturating_sub(MAX_PER_APP);
            self.keys.retain(|k| {
                let drop = over > 0 && k.app == m.app;
                over -= usize::from(drop);
                !drop
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn about(app: &str, keys: &[String]) -> Moment {
        Moment {
            app: app.into(),
            about: keys.to_vec(),
            ..super::super::tests::m(0, false)
        }
    }

    #[test]
    fn said_keys_are_an_apps_own_and_bounded() {
        let mut said = Said::default();
        let one = about("garden", &["0".into()]);
        said.note(&[one.clone()], 100);
        assert_eq!(said.of(&one), ["0"]);
        assert!(said.of(&about("orchard", &["0".into()])).is_empty());

        // Another app's many keys push out its own oldest, never the garden's.
        let many: Vec<String> = (0..MAX_PER_APP + 3).map(|i| i.to_string()).collect();
        let many = about("orchard", &many);
        said.note(&[many.clone()], 101);
        assert_eq!(said.of(&many), many.about[3..]);
        assert_eq!(said.of(&one), ["0"]);

        said.note(&[about("dice", &["9".into()])], 100 + FORGET_SECS);
        assert!(said.of(&one).is_empty(), "long ago: forgotten");
    }
}
