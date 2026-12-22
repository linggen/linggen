//! What each version adds (`whats-new.json`, shipped in the build), and
//! whether this start is the first of a newer one on this Mac.

use super::record::write_json;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

const LIST: &str = include_str!("whats-new.json");

/// The version this build is.
pub(super) const THIS: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Deserialize)]
struct Item {
    /// The app the item is of: said only where that app is installed.
    #[serde(default)]
    app: Option<String>,
    en: String,
    zh: String,
}

fn items(version: &str) -> Vec<Item> {
    let list: serde_json::Value = serde_json::from_str(LIST).unwrap_or_default();
    serde_json::from_value(list[version].clone()).unwrap_or_default()
}

/// What `version` adds on a Mac with these apps, in the person's language.
pub(super) fn of(version: &str, apps: &[String], language: &str) -> Vec<String> {
    items(version)
        .into_iter()
        .filter(|i| i.app.as_ref().is_none_or(|a| apps.contains(a)))
        .map(|i| match language.starts_with("zh") {
            true => i.zh,
            false => i.en,
        })
        .collect()
}

// ---- the last version that ran here ------------------------------------------

/// A fact of the machine, no person's: the newest version that started here.
#[derive(Debug, Serialize, Deserialize)]
struct Last {
    version: String,
}

fn last_path() -> PathBuf {
    crate::paths::linggen_home().join("last-version.json")
}

fn number(version: &str) -> Option<(u64, u64, u64)> {
    let core = version.split(['-', '+']).next()?;
    let mut parts = core.split('.').map(|p| p.parse().ok());
    Some((parts.next()??, parts.next()??, parts.next()??))
}

/// Whether this start is the first of a newer version here, noted at once.
/// `used`: with nothing noted yet, whether Linggen was used on this Mac
/// before (an update from a version that kept no note), not installed now.
pub(super) fn first_start(used: bool) -> bool {
    first_start_at(&last_path(), THIS, used)
}

fn first_start_at(file: &Path, this: &str, used: bool) -> bool {
    let last: Option<Last> = std::fs::read(file)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok());
    let newer = match &last {
        Some(last) => number(this) > number(&last.version),
        None => used,
    };
    // The same version again, or an older one put back: nothing to note.
    if last.is_some() && !newer {
        return false;
    }
    match write_json(
        file,
        &Last {
            version: this.to_string(),
        },
    ) {
        Ok(()) => newer,
        Err(e) => {
            tracing::warn!("[ling-events] could not keep {}: {e}", file.display());
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A release without its entry fails here: write what it adds, features
    /// only, in both languages.
    #[test]
    fn this_version_says_what_it_adds() {
        let items = items(THIS);
        assert!(!items.is_empty(), "whats-new.json has no entry for {THIS}");
        assert!(
            items.iter().any(|i| i.app.is_none()),
            "an entry must stand without any one app"
        );
        for i in items {
            assert!(!i.en.trim().is_empty() && !i.zh.trim().is_empty(), "{i:?}");
            assert!(
                !i.en.is_empty() && i.zh.chars().any(|c| c as u32 > 0x2E80),
                "zh is Chinese: {i:?}"
            );
        }
    }

    #[test]
    fn a_newer_version_is_first_started_once() {
        let dir = std::env::temp_dir().join(format!("ling-last-version-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let file = dir.join("last-version.json");
        assert!(
            !first_start_at(&file, "3.2.0", false),
            "an install is no update"
        );
        assert!(
            !first_start_at(&file, "3.2.0", true),
            "a restart, a dev build of the same version"
        );
        assert!(first_start_at(&file, "3.10.0", true));
        assert!(!first_start_at(&file, "3.10.0", true));
        assert!(
            !first_start_at(&file, "3.9.9", true),
            "an older one put back"
        );
        assert!(!first_start_at(&file, "3.10.0", true), "and forward again");
        std::fs::remove_file(&file).unwrap();
        assert!(
            first_start_at(&file, "3.10.0", true),
            "used before any note was kept"
        );
        assert!(
            !first_start_at(&dir.join("last-version.json/x"), "3.10.0", true),
            "what cannot be noted is not said"
        );
        let _ = std::fs::remove_dir_all(dir);
    }
}
