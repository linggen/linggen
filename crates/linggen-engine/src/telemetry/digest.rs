//! Daily activity digest — high-frequency telemetry summarized locally,
//! shipped as one `digest` event per product per day.
//!
//! Counters accumulate in `<data_dir>/telemetry/<product>-digest.json` keyed
//! by UTC day. Nothing leaves the machine during the day; the first activity
//! after a day completes ships that day's counts as a single row (backlog
//! capped at the newest 14 days — a machine parked longer drops the tail).
//! Keys are dotted enum identifiers only (`chat.turn_ok`,
//! `error.model.auth_required`); the receiver rejects anything else, so a
//! content-shaped string cannot reach the database even by accident.
//!
//! Time per app is kept beside the counts in seconds and never sent as such:
//! a shipped day carries one `time.<app>.<bucket>.<surface>` key per app, its
//! count always 1 ([`time_bucket`]).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Completed days older than this many entries are dropped, newest kept.
const MAX_BACKLOG_DAYS: usize = 14;

/// The receiver refuses a row with more keys than this.
const MAX_KEYS: usize = 64;

type DayCounts = BTreeMap<String, u64>;

/// The time buckets, by their upper edge in seconds; the receiver's list is
/// `TIME_BUCKETS` (linggensite `analyticsSchema.ts`).
const TIME_BUCKETS: [(u64, &str); 5] = [
    (300, "lt5m"),
    (900, "lt15m"),
    (1800, "lt30m"),
    (3600, "lt1h"),
    (7200, "lt2h"),
];

fn time_bucket(seconds: u64) -> &'static str {
    TIME_BUCKETS
        .iter()
        .find(|(edge, _)| seconds < *edge)
        .map_or("more", |(_, name)| name)
}

#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
struct DigestFile {
    #[serde(default)]
    days: BTreeMap<String, DayCounts>,
    /// Seconds in front, per day and `<app>.<surface>`. A field of its own, so
    /// an older engine after a rollback drops it instead of sending seconds.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    seconds: BTreeMap<String, DayCounts>,
}

impl DigestFile {
    /// The day as it is sent: the counts, then time as buckets.
    fn row(&self, day: &str) -> DayCounts {
        let mut row = self.days.get(day).cloned().unwrap_or_default();
        for (place, seconds) in self.seconds.get(day).into_iter().flatten() {
            if row.len() >= MAX_KEYS {
                break;
            }
            if let Some((app, surface)) = place.rsplit_once('.') {
                row.insert(format!("time.{app}.{}.{surface}", time_bucket(*seconds)), 1);
            }
        }
        row
    }

    fn drop_day(&mut self, day: &str) -> bool {
        let counts = self.days.remove(day).is_some();
        self.seconds.remove(day).is_some() || counts
    }
}

pub(crate) struct Digest {
    path: PathBuf,
    days: Mutex<DigestFile>,
    /// Days taken for sending and not yet answered. Locked after `days`.
    in_flight: Mutex<std::collections::BTreeSet<String>>,
}

impl Digest {
    pub fn load(data_dir: &Path, product: &str) -> Self {
        let path = data_dir
            .join("telemetry")
            .join(format!("{product}-digest.json"));
        let days = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<DigestFile>(&bytes).ok())
            .unwrap_or_default();
        Self {
            path,
            days: Mutex::new(days),
            in_flight: Mutex::default(),
        }
    }

    /// Increment `key` for today and persist. Cheap enough for per-call use;
    /// the file is a few hundred bytes.
    pub fn bump(&self, key: &str) {
        let mut days = match self.days.lock() {
            Ok(g) => g,
            Err(_) => return,
        };
        *days
            .days
            .entry(today_utc_date())
            .or_default()
            .entry(key.to_string())
            .or_insert(0) += 1;
        save(&self.path, &days);
    }

    /// Add `seconds` of `app` in front today, and persist.
    pub fn spend(&self, app: &str, surface: &str, seconds: u64) {
        self.spend_on(today_utc_date(), app, surface, seconds);
    }

    fn spend_on(&self, day: String, app: &str, surface: &str, seconds: u64) {
        let mut days = match self.days.lock() {
            Ok(g) => g,
            Err(_) => return,
        };
        *days
            .seconds
            .entry(day)
            .or_default()
            .entry(format!("{app}.{surface}"))
            .or_insert(0) += seconds;
        save(&self.path, &days);
    }

    /// Return every completed (strictly before today) day not already being
    /// sent, newest `MAX_BACKLOG_DAYS` only, and mark them in flight — the
    /// double-send guard. A day stays in the file until [`sent`](Self::sent):
    /// a crash before then ships it on the next start instead of losing it.
    pub fn take_completed(&self) -> Vec<(String, DayCounts)> {
        let today = today_utc_date();
        let mut days = match self.days.lock() {
            Ok(g) => g,
            Err(_) => return Vec::new(),
        };
        let mut in_flight = self.in_flight.lock().unwrap_or_else(|e| e.into_inner());
        let known: std::collections::BTreeSet<&String> =
            days.days.keys().chain(days.seconds.keys()).collect();
        let completed: Vec<String> = known
            .into_iter()
            .filter(|d| **d < today && !in_flight.contains(*d))
            .cloned()
            .collect();
        if completed.is_empty() {
            return Vec::new();
        }
        let keep_from = completed.len().saturating_sub(MAX_BACKLOG_DAYS);
        let mut taken = Vec::new();
        let mut dropped = false;
        for (i, day) in completed.iter().enumerate() {
            let counts = days.row(day);
            if i >= keep_from && !counts.is_empty() {
                in_flight.insert(day.clone());
                taken.push((day.clone(), counts));
            } else {
                days.drop_day(day);
                dropped = true;
            }
        }
        if dropped {
            save(&self.path, &days);
        }
        taken
    }

    /// A day was received: now it leaves the file.
    pub fn sent(&self, day: &str) {
        let mut days = match self.days.lock() {
            Ok(g) => g,
            Err(_) => return,
        };
        self.in_flight
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(day);
        if days.drop_day(day) {
            save(&self.path, &days);
        }
    }

    /// A failed shipment: the day, still in the file, is retried on the next
    /// trigger. A day not in flight is merged in — addition is safe against
    /// bumps that landed meanwhile, counts are additive.
    pub fn restore(&self, day: &str, counts: DayCounts) {
        let mut days = match self.days.lock() {
            Ok(g) => g,
            Err(_) => return,
        };
        if self
            .in_flight
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(day)
        {
            return;
        }
        let slot = days.days.entry(day.to_string()).or_default();
        for (key, n) in counts {
            *slot.entry(key).or_insert(0) += n;
        }
        save(&self.path, &days);
    }
}

fn save(path: &Path, file: &DigestFile) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).ok();
    }
    if let Ok(bytes) = serde_json::to_vec(file) {
        let _ = std::fs::write(path, bytes);
    }
}

/// Today as `YYYY-MM-DD` UTC without pulling in chrono: days-since-epoch to
/// civil date (Howard Hinnant's `civil_from_days`).
fn today_utc_date() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let days = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| (d.as_secs() / 86_400) as i64)
        .unwrap_or(0);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_date_is_sane() {
        // 2026-08-17 is day 20 682 since epoch.
        let s = today_utc_date();
        assert_eq!(s.len(), 10);
        assert!(s.starts_with("20"));
    }

    #[test]
    fn bump_take_restore_roundtrip() {
        let dir = std::env::temp_dir().join(format!("digest-test-{}", std::process::id()));
        let digest = Digest::load(&dir, "testprod");
        digest.bump("chat.turn_ok");
        digest.bump("chat.turn_ok");
        digest.bump("error.model.network");
        // Today is not completed, so nothing ships yet.
        assert!(digest.take_completed().is_empty());
        // Simulate a past day.
        digest.restore(
            "2020-01-01",
            BTreeMap::from([("chat.turn_ok".to_string(), 5)]),
        );
        let taken = digest.take_completed();
        assert_eq!(taken.len(), 1);
        assert_eq!(taken[0].0, "2020-01-01");
        assert_eq!(taken[0].1.get("chat.turn_ok"), Some(&5));
        // Taken means gone until restored.
        assert!(digest.take_completed().is_empty());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_days_time_ships_as_one_bucket_per_app_and_never_as_seconds() {
        let dir = tempfile::tempdir().unwrap();
        let digest = Digest::load(dir.path(), "testprod");
        let day = || "2020-01-01".to_string();
        digest.spend_on(day(), "lingjing", "mac_ui", 700);
        digest.spend_on(day(), "lingjing", "mac_ui", 1200);
        digest.spend_on(day(), "dj", "mac_ui", 60);
        digest.spend("cfo", "mac_ui", 4000); // today: stays
        let want = BTreeMap::from([
            ("time.dj.lt5m.mac_ui".to_string(), 1),
            ("time.lingjing.lt1h.mac_ui".to_string(), 1),
        ]);
        // A crash in between, then a failed send: the same row again, once.
        assert_eq!(digest.take_completed(), [(day(), want.clone())]);
        let digest = Digest::load(dir.path(), "testprod");
        assert_eq!(digest.take_completed(), [(day(), want.clone())]);
        digest.restore("2020-01-01", want.clone());
        assert_eq!(digest.take_completed(), [(day(), want)]);
        digest.sent("2020-01-01");
        assert!(Digest::load(dir.path(), "testprod")
            .take_completed()
            .is_empty());
        assert!(
            std::fs::read_to_string(dir.path().join("telemetry/testprod-digest.json"))
                .unwrap()
                .contains("cfo.mac_ui")
        );
    }

    #[test]
    fn the_buckets_are_the_receivers_words() {
        // linggensite analyticsSchema.ts TIME_BUCKETS.
        let names = [0, 299, 300, 899, 900, 1800, 3600, 7199, 7200, 90_000].map(time_bucket);
        assert_eq!(
            names,
            ["lt5m", "lt5m", "lt15m", "lt15m", "lt30m", "lt1h", "lt2h", "lt2h", "more", "more"]
        );
    }

    /// A day taken for sending is still on disk until it was sent: a crash
    /// in between ships it on the next start instead of losing it.
    #[test]
    fn a_day_leaves_the_disk_only_once_sent() {
        let dir = tempfile::tempdir().unwrap();
        let digest = Digest::load(dir.path(), "testprod");
        digest.restore(
            "2020-01-01",
            BTreeMap::from([("chat.turn_ok".to_string(), 5)]),
        );
        assert_eq!(digest.take_completed().len(), 1);
        let after_crash = Digest::load(dir.path(), "testprod");
        let again = after_crash.take_completed();
        assert_eq!(again.len(), 1, "still on disk while in flight");
        assert_eq!(again[0].1.get("chat.turn_ok"), Some(&5));
        // A failed send keeps it, once — never counted twice.
        after_crash.restore("2020-01-01", again[0].1.clone());
        assert_eq!(
            after_crash.take_completed()[0].1.get("chat.turn_ok"),
            Some(&5)
        );
        after_crash.sent("2020-01-01");
        assert!(Digest::load(dir.path(), "testprod")
            .take_completed()
            .is_empty());
    }
}
