//! One account's list on this Mac's disk: the one place its file is opened.

use super::list::List;
use crate::account::data::{self, DataAccount, Store};
use crate::util::LockExt;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Every read-modify-write holds this.
static DISK: Mutex<()> = Mutex::new(());

fn file(who: &DataAccount) -> Option<PathBuf> {
    Some(data::store(Store::LeaveAlone, who)?.dir().join("list.json"))
}

fn today() -> chrono::NaiveDate {
    chrono::Local::now().date_naive()
}

/// The list in `file`, empty when there is none; why, when it does not read.
fn open(file: &Path) -> Result<List, String> {
    let text = match std::fs::read_to_string(file) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(List::default()),
        read => read.map_err(|e| e.to_string())?,
    };
    // The reason is where it stopped, never what it read.
    let document: Value = serde_json::from_str(&text)
        .map_err(|e| format!("line {} column {}", e.line(), e.column()))?;
    List::read(&document).ok_or_else(|| "no document".to_string())
}

/// `who`'s list now; empty for an account that has no place here, and when
/// its file does not read.
pub(super) fn read(who: &DataAccount) -> List {
    let list = file(who).and_then(|f| open(&f).ok()).unwrap_or_default();
    list.as_of(today())
}

/// `who`'s list as `change` makes it, written when that is another one; and
/// whether it is. A file that did not read is kept aside, never written over.
pub(super) fn change(
    who: &DataAccount,
    change: impl FnOnce(&List) -> List,
) -> std::io::Result<(List, bool)> {
    let file = file(who).ok_or_else(|| std::io::Error::other("this account has no place here"))?;
    let _held = DISK.lock_ok();
    let (kept, unreadable) = match open(&file) {
        Ok(list) => (list.as_of(today()), None),
        Err(why) => (List::default(), Some(why)),
    };
    let next = change(&kept).as_of(today());
    if next == kept {
        return Ok((next, false));
    }
    if let Some(why) = unreadable {
        crate::state_fs::devices::set_aside(&file, &why)?;
    }
    let body = serde_json::to_vec_pretty(&next.document()).map_err(std::io::Error::other)?;
    crate::state_fs::devices::write_atomic(&file, &body)?;
    Ok((next, true))
}
