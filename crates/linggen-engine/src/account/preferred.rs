//! The account's explicit preferred name: owned by the account, kept in its
//! own identity store, and written through linggen.dev's `/api/auth/me/name`.
//! A local edit is kept as pending until the site accepts it; an empty remote
//! answer never erases a newer explicit local name.
use super::data::{self, DataAccount, Store};
use anyhow::{bail, ensure, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Entry {
    owner: String,
    value: String,
    pending: bool,
}

static SYNC: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
static DISK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn path(who: &DataAccount) -> Option<PathBuf> {
    Some(data::store(Store::Identity, who)?.dir().join("preferred.json"))
}

fn valid(s: &str) -> bool {
    let s = s.trim();
    !s.is_empty() && s.chars().count() <= 40 && !s.chars().any(char::is_control)
}

fn read(file: &Path, owner: &str) -> Option<Entry> {
    let entry: Entry = serde_json::from_slice(&std::fs::read(file).ok()?).ok()?;
    (entry.owner == owner && valid(&entry.value)).then_some(entry)
}

fn write(file: &Path, entry: &Entry) -> Result<()> {
    let parent = file.parent().ok_or_else(|| anyhow::anyhow!("no folder"))?;
    std::fs::create_dir_all(parent)?;
    let aside = file.with_extension(format!("tmp.{}", std::process::id()));
    std::fs::write(&aside, serde_json::to_vec_pretty(entry)?)?;
    std::fs::rename(&aside, file)?;
    Ok(())
}

/// The explicit name kept for `who` on this Mac, if any — no network. Another
/// account's name is never returned.
pub fn known(who: &DataAccount) -> Option<String> {
    let DataAccount::Account(owner) = who else { return None };
    read(&path(who)?, owner).map(|e| e.value)
}

/// Save an explicit name for the account this Mac is signed in to. Empty,
/// control-marked or overlong names are refused; the name is trimmed.
pub fn save(who: &DataAccount, value: &str) -> Result<()> {
    let _guard = DISK.lock().unwrap();
    let DataAccount::Account(owner) = who else { bail!("no account signed in") };
    ensure!(valid(value), "invalid preferred name");
    ensure!(data::this_mac() == *who, "another account is signed in");
    let file = path(who).ok_or_else(|| anyhow::anyhow!("no home account"))?;
    write(&file, &Entry { owner: owner.clone(), value: value.trim().to_string(), pending: true })
}

/// Reconcile the local entry with what the site holds: `remote` is the
/// `preferred_name` the site returned. A pending local edit is never replaced
/// by a remote answer; an empty remote answer never erases a local value.
fn reconcile(local: Option<Entry>, remote: Option<&str>) -> Option<Entry> {
    if let Some(local) = local.as_ref().filter(|e| e.pending) {
        return Some(local.clone());
    }
    if let Some(value) = remote.filter(|v| valid(v)) {
        let owner = local.as_ref().map(|e| e.owner.clone());
        let entry = Entry { owner: owner.unwrap_or_default(), value: value.trim().to_string(), pending: false };
        return Some(entry);
    }
    local
}

async fn exchange(token: &str, pending: Option<&Entry>) -> Option<serde_json::Value> {
    let url = format!("{}/api/auth/me/name", super::site_url());
    let response = match pending {
        Some(entry) => {
            super::http()
                .post(url)
                .bearer_auth(token)
                .json(&serde_json::json!({ "preferred_name": entry.value }))
                .send()
                .await
                .ok()?
        }
        None => super::http().get(format!("{}/api/auth/me", super::site_url())).bearer_auth(token).send().await.ok()?,
    };
    if !response.status().is_success() {
        return None;
    }
    response.json().await.ok()
}

/// The explicit name of `who`, pushed when a local edit is pending and pulled
/// otherwise. Never returns or writes while another account is signed in.
pub async fn sync(who: &DataAccount) -> Option<String> {
    let _guard = SYNC.lock().await;
    let DataAccount::Account(owner) = who else { return None };
    let account = super::load_account()?;
    if account.user_id.as_deref() != Some(owner.as_str()) || data::this_mac() != *who {
        return None;
    }
    let file = path(who)?;
    let before = read(&file, owner);
    let pending = before.as_ref().filter(|e| e.pending);
    let remote = exchange(&account.api_token, pending).await;
    let _disk = DISK.lock().unwrap();
    if data::this_mac() != *who {
        return None;
    }
    let current = read(&file, owner);
    if current != before {
        return current.map(|e| e.value);
    }
    // Both answers carry `preferred_name`: after a write, only when the site
    // accepted it; after a read, what the account holds (or null).
    let remote_name = remote.as_ref().and_then(|v| v.get("preferred_name").and_then(|x| x.as_str()));
    let mut next = reconcile(current.clone(), remote_name);
    if let Some(entry) = next.as_mut() {
        if entry.owner.is_empty() {
            entry.owner = owner.clone();
        }
        if pending.is_some() && remote_name.is_some_and(&valid) {
            entry.pending = false;
        }
        let settled = Some(&*entry);
        if settled != current.as_ref() && settled != before.as_ref() {
            let _ = write(&file, entry);
        }
    }
    next.map(|e| e.value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_explicit_name_is_bounded_and_owned() {
        assert!(!valid("  "));
        assert!(!valid("a\nb"));
        assert!(!valid(&"李".repeat(41)));
        assert!(valid("小 林"));
        assert!(valid("Hanli"));
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("preferred.json");
        let entry = Entry { owner: "a".into(), value: "小 林".into(), pending: true };
        write(&file, &entry).unwrap();
        assert_eq!(read(&file, "a"), Some(entry));
        assert_eq!(read(&file, "b"), None, "another account never reads it");
    }

    #[test]
    fn a_newer_explicit_edit_survives_a_stale_empty_remote() {
        let local = Entry { owner: "a".into(), value: "Lin".into(), pending: false };
        assert_eq!(reconcile(Some(local.clone()), None), Some(local.clone()));
        assert_eq!(reconcile(Some(local.clone()), Some("  ")), Some(local));
        let pending = Entry { owner: "a".into(), value: "Lin".into(), pending: true };
        assert_eq!(
            reconcile(Some(pending.clone()), Some("Old")),
            Some(pending),
            "a pending local edit is never overwritten by the remote value"
        );
        let pulled = reconcile(None, Some(" Mei ")).unwrap();
        assert_eq!((pulled.value.as_str(), pulled.pending), ("Mei", false));
    }
}
