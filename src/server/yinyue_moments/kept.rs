//! Waiting news that outlives a restart. A moment its app said stays true
//! past the default shelf (`keep` beyond [`STALE_SECS`]: a crop that stays
//! ripe) is mirrored on disk, in the account's own place of the moments
//! store (`account::data`, `moments/moments.json`), as long as it
//! waits in the queue: written when pushed, gone when a wake takes it or it
//! goes stale. Moments that live only minutes stay in memory.
//!
//! The queue is one account's: the account this Mac stands as. When that
//! changes, the queue is the other account's kept moments — the first
//! account's stay in its own file for when it is back. Every change to the
//! queue passes here ([`follow`] before it, [`sync`] after it), through
//! `yinyue_moments::queue_change`, the one place the queue is locked.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use super::{fresh, Moment, MAX_MOMENTS, STALE_SECS};

const FILE: &str = "moments.json";

/// Whether a moment is kept on disk: its app said it stays true longer than
/// the default shelf. Never an ask or a moment shown right now — both are
/// answered at once, or not at all.
pub(super) fn keeps(m: &Moment) -> bool {
    m.keep > STALE_SECS && !m.asked && !m.now
}

/// The account's file, and what it holds.
#[derive(Debug)]
struct Mirror {
    /// `None` while no account is home: then nothing is kept on disk.
    file: Option<PathBuf>,
    /// The kept moments the file holds now.
    written: Vec<Moment>,
}

/// `None` until the queue is first touched this run.
static MIRROR: Mutex<Option<Mirror>> = Mutex::new(None);

#[derive(Serialize, Deserialize)]
struct Kept {
    v: u32,
    moments: Vec<Moment>,
}

/// Make the queue `q` the account's this Mac stands as now: on the first
/// touch this run, and after the account changed, it becomes that account's
/// kept moments still fresh at `now`. Before every change to the queue.
pub(super) fn follow(q: &mut VecDeque<Moment>, now: u64) {
    let mut mirror = MIRROR.lock().unwrap_or_else(|e| e.into_inner());
    follow_to(&mut mirror, q, file_now(), now);
}

/// Bring the file in line with the queue `q`, when its kept moments
/// changed. After every change to the queue.
pub(super) fn sync(q: &VecDeque<Moment>) {
    let mut mirror = MIRROR.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(mirror) = mirror.as_mut() {
        sync_to(mirror, q);
    }
}

/// [`follow`] with the account's file `file`.
fn follow_to(
    mirror: &mut Option<Mirror>,
    q: &mut VecDeque<Moment>,
    file: Option<PathBuf>,
    now: u64,
) {
    if mirror.as_ref().is_some_and(|m| m.file == file) {
        return;
    }
    if mirror.is_some() {
        tracing::info!("[yinyue-moments] another account here: the waiting moments are its own");
    }
    let written = file.as_deref().map(read).unwrap_or_default();
    let loaded: Vec<Moment> = written
        .iter()
        .filter(|m| keeps(m) && fresh(m, now))
        .cloned()
        .collect();
    let skip = loaded.len().saturating_sub(MAX_MOMENTS);
    if !loaded.is_empty() {
        tracing::info!(
            "[yinyue-moments] {} kept moment(s) waiting again",
            loaded.len() - skip
        );
    }
    q.clear();
    q.extend(loaded.into_iter().skip(skip));
    *mirror = Some(Mirror { file, written });
}

/// [`sync`] into `mirror`.
fn sync_to(mirror: &mut Mirror, q: &VecDeque<Moment>) {
    let kept: Vec<Moment> = q.iter().filter(|m| keeps(m)).cloned().collect();
    if kept == mirror.written {
        return;
    }
    if let Some(file) = &mirror.file {
        if let Err(e) = write(file, &kept) {
            tracing::warn!("[yinyue-moments] the kept moments could not be written: {e}");
            return;
        }
    }
    mirror.written = kept;
}

/// The file of the account this Mac stands as: the owner's own place of
/// the store (`Person::store`); `None` while no account is home.
#[cfg(not(test))]
fn file_now() -> Option<PathBuf> {
    use crate::account::data::Store;
    let place = crate::server::person::owner().store(Store::Moments).ok()?;
    Some(place.dir().join(FILE))
}

/// A test run never writes the user's own moments: a folder per process.
#[cfg(test)]
fn file_now() -> Option<PathBuf> {
    let dir = std::env::temp_dir().join(format!("ling-moments-test-{}", std::process::id()));
    Some(dir.join(FILE))
}

/// The moments a file holds; none when it is missing or does not read.
fn read(file: &Path) -> Vec<Moment> {
    let Ok(bytes) = std::fs::read(file) else {
        return Vec::new();
    };
    match serde_json::from_slice::<Kept>(&bytes) {
        Ok(kept) => kept.moments,
        Err(e) => {
            tracing::warn!(
                "[yinyue-moments] {} does not read ({e}): nothing kept is waiting",
                file.display()
            );
            Vec::new()
        }
    }
}

/// The whole file written aside and moved into place; none at all when
/// nothing is kept.
fn write(file: &Path, moments: &[Moment]) -> std::io::Result<()> {
    if moments.is_empty() {
        return match std::fs::remove_file(file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        };
    }
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let body = serde_json::to_vec_pretty(&Kept {
        v: 1,
        moments: moments.to_vec(),
    })?;
    let aside = file.with_extension(format!("json.{}", std::process::id()));
    std::fs::write(&aside, body)?;
    std::fs::rename(&aside, file)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_790_000_000;
    const NIGHT: u64 = 6 * 3600;

    fn moment(text: &str, keep: u64) -> Moment {
        Moment {
            app: "lingjing".into(),
            text: text.into(),
            big: false,
            asked: false,
            now: false,
            mood: None,
            at: NOW,
            session: None,
            converse: false,
            lang: None,
            keep,
            news: true,
            offers: Vec::new(),
        }
    }

    /// One engine run: its own mirror and queue, over the account's file.
    struct Run {
        mirror: Option<Mirror>,
        q: VecDeque<Moment>,
    }

    impl Run {
        fn start(file: &Path, now: u64) -> Self {
            let mut run = Run {
                mirror: None,
                q: VecDeque::new(),
            };
            run.follow(file, now);
            run
        }

        fn follow(&mut self, file: &Path, now: u64) {
            follow_to(&mut self.mirror, &mut self.q, Some(file.to_path_buf()), now);
        }

        /// A change to the queue, as `queue_change` makes it.
        fn change(&mut self, file: &Path, change: impl FnOnce(&mut VecDeque<Moment>)) {
            self.follow(file, NOW);
            change(&mut self.q);
            sync_to(self.mirror.as_mut().unwrap(), &self.q);
        }
    }

    /// The incident of 2026-12-19: the ripe herbs handed over, the engine
    /// restarted five seconds later — the news waits again after it.
    #[test]
    fn a_kept_moment_waits_again_after_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("moments").join(FILE);
        let mut run = Run::start(&file, NOW);
        let herbs = moment("灵草熟了", NIGHT);
        run.change(&file, |q| {
            q.push_back(moment("雷神放出雷霆", STALE_SECS));
            q.push_back(herbs.clone());
        });
        let again = Run::start(&file, NOW + 5);
        assert_eq!(Vec::from(again.q), vec![herbs]);
    }

    /// A file kept before moments named offers (2026-12-20) still reads: its
    /// news waits, offering nothing.
    #[test]
    fn a_file_kept_before_offers_still_reads() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(FILE);
        let old = r#"{"v":1,"moments":[{"app":"lingjing","text":"灵草熟了","big":false,"asked":false,"now":false,
            "mood":null,"at":1790000000,"session":null,"converse":false,"lang":null,"keep":21600,"news":true}]}"#;
        std::fs::write(&file, old).unwrap();
        let read = read(&file);
        assert_eq!(read.len(), 1);
        assert!(read[0].offers.is_empty());
        assert_eq!(read[0], moment("灵草熟了", NIGHT));
    }

    /// Moments that live only minutes are never written, nor an ask, nor a
    /// moment shown right now.
    #[test]
    fn nothing_is_written_for_moments_of_minutes() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(FILE);
        let mut run = Run::start(&file, NOW);
        run.change(&file, |q| {
            q.push_back(moment("a quarter hour", STALE_SECS));
            q.push_back(moment("a minute", 60));
            q.push_back(Moment {
                asked: true,
                ..moment("asked", NIGHT)
            });
            q.push_back(Moment {
                now: true,
                big: true,
                ..moment("shown", NIGHT)
            });
        });
        assert!(!file.exists());
        assert!(
            !dir.path().read_dir().unwrap().any(|_| true),
            "nothing aside either"
        );
    }

    /// Taken by a wake, it is gone from the file; put back (a day wake that
    /// leaves another app's moments for the next), it is there again; past
    /// its shelf it is never read back.
    #[test]
    fn the_file_follows_the_queue() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(FILE);
        let mut run = Run::start(&file, NOW);
        let herbs = moment("灵草熟了", NIGHT);
        run.change(&file, |q| q.push_back(herbs.clone()));
        run.change(&file, |q| q.clear());
        assert!(!file.exists(), "taken: no file is left");
        run.change(&file, |q| q.push_front(herbs.clone()));
        assert_eq!(Vec::from(Run::start(&file, NOW).q), vec![herbs]);
        assert!(Run::start(&file, NOW + NIGHT).q.is_empty(), "stale");
    }

    /// A moment pushed before anything was read this run does not write
    /// over what was kept: the queue is read first.
    #[test]
    fn a_push_at_start_keeps_what_was_waiting() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(FILE);
        let waiting = moment("灵草熟了", NIGHT);
        Run::start(&file, NOW).change(&file, |q| q.push_back(waiting.clone()));
        let mut run = Run {
            mirror: None,
            q: VecDeque::new(),
        };
        let new = moment("山泉满了", NIGHT);
        run.change(&file, |q| q.push_back(new.clone()));
        assert_eq!(Vec::from(Run::start(&file, NOW).q), vec![waiting, new]);
    }

    /// Another account signed in sees only its own waiting news; the first
    /// account's waits in its own file for when it is back.
    #[test]
    fn each_account_hears_only_its_own_news() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a").join(FILE);
        let b = dir.path().join("b").join(FILE);
        let mut run = Run::start(&a, NOW);
        let hers = moment("灵草熟了", NIGHT);
        run.change(&a, |q| q.push_back(hers.clone()));
        run.follow(&b, NOW);
        assert!(run.q.is_empty(), "b hears none of a's");
        let theirs = moment("山泉满了", NIGHT);
        run.change(&b, |q| q.push_back(theirs.clone()));
        run.follow(&a, NOW);
        assert_eq!(Vec::from(run.q.clone()), vec![hers]);
        assert_eq!(Vec::from(Run::start(&b, NOW).q), vec![theirs]);
    }

    /// While no account is home nothing is kept on disk; the queue works on.
    #[test]
    fn with_no_home_the_queue_is_memory_only() {
        let mut mirror = None;
        let mut q = VecDeque::new();
        follow_to(&mut mirror, &mut q, None, NOW);
        q.push_back(moment("灵草熟了", NIGHT));
        sync_to(mirror.as_mut().unwrap(), &q);
        assert_eq!(q.len(), 1);
    }

    /// The queue is locked in one place, which keeps the file in line: a
    /// second lock would change the queue without it.
    #[test]
    fn the_queue_is_changed_only_through_queue_change() {
        let code = crate::server::lock_scan::without_tests(include_str!("../yinyue_moments.rs"));
        assert_eq!(code.matches("MOMENTS.lock(").count(), 1);
        assert_eq!(code.matches("kept::follow(").count(), 1);
        assert_eq!(code.matches("kept::sync(").count(), 1);
    }
}
