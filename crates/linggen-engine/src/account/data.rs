//! Whose an app's data is: the one place that decides it (`doc/product-spec.md`
//! design principle 9, "All data follows the account").
//!
//! Every piece of app data belongs to one linggen.dev account
//! ([`DataAccount`]). This Mac keeps one **home** account: the account it was
//! first signed in to, latched in `~/.linggen/accounts/home.json`
//! (`{"account": "<id>"}`) and never changed after. While no home is kept,
//! a Mac that is signed out stands as home ([`DataAccount::Local`]). The home
//! account keeps every app's existing places, exactly where they are.
//!
//! Any other account reaches an app only when the app declares per-account
//! data (`data: per-account` in its skill frontmatter): then it has a root of
//! its own, `~/.linggen/accounts/<folder>/apps/<skill>/` with `data/` and
//! `sync/`. An app that declares nothing belongs to the home account alone
//! ([`app_root`] answers `None`). The skill registry publishes which apps
//! declare ([`declare`]); the engine names no app.
//!
//! Who is asking is resolved elsewhere (`server::person::Person::data_account`);
//! whether a person may use an app asks [`app_root`] (`server::people`).

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::RwLock;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// The account a piece of data belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DataAccount {
    /// A linggen.dev account, by its id.
    Account(String),
    /// No account: this Mac while it is signed out.
    Local,
}

/// The folder name of a signed-out Mac's data.
const LOCAL_FOLDER: &str = "local";

impl DataAccount {
    /// The name of this account's folder under `~/.linggen/accounts/`: the id
    /// itself when it is 1 to 64 of `[A-Za-z0-9_-]` (and not `local` in any
    /// letter case), else `a-` and the first 16 hex digits (lowercase) of the
    /// SHA-256 of the id's UTF-8 bytes. [`DataAccount::Local`] is `local`.
    pub fn folder(&self) -> String {
        match self {
            DataAccount::Local => LOCAL_FOLDER.to_string(),
            DataAccount::Account(id) if is_plain_folder(id) => id.clone(),
            DataAccount::Account(id) => {
                let digest = Sha256::digest(id.as_bytes());
                let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
                format!("a-{}", &hex[..16])
            }
        }
    }
}

fn is_plain_folder(id: &str) -> bool {
    is_one_name(id) && !id.eq_ignore_ascii_case(LOCAL_FOLDER)
}

/// 1 to 64 of `[A-Za-z0-9_-]`: a name that is one folder and nothing more.
fn is_one_name(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// The account this Mac is signed in to now, or [`DataAccount::Local`]: the
/// one read of the account file for whose data this Mac's own use carries.
pub fn this_mac() -> DataAccount {
    match crate::account::load_account().and_then(|a| a.user_id) {
        Some(id) if !id.is_empty() => DataAccount::Account(id),
        _ => DataAccount::Local,
    }
}

// ---- the home latch ----------------------------------------------------

/// `~/.linggen/accounts/`: every account's own app roots, and the home latch.
fn accounts_dir() -> PathBuf {
    crate::paths::linggen_home().join("accounts")
}

const HOME_FILE: &str = "home.json";

#[derive(Debug, Serialize, Deserialize)]
struct HomeFile {
    account: String,
}

/// This Mac's home account; `None` when the latch is there and does not read
/// (no account is home until it reads again; it is never written over).
/// While no latch is kept, the account this Mac is signed in to is adopted
/// as home and latched ([`adopt_home`]); a signed-out Mac stands as home.
pub fn home() -> Option<DataAccount> {
    home_in(&accounts_dir(), &this_mac())
}

/// Latch the account this Mac is signed in to as home, when no home is kept
/// yet. Asked at engine start and at sign-in; [`home`] asks it too, so a
/// sign-in from anywhere is adopted. A second account never adopts: the
/// latch, once written, stays.
pub fn adopt_home() {
    let _ = home();
}

/// [`home`] with the latch in `dir` and this Mac at `mac`.
fn home_in(dir: &Path, mac: &DataAccount) -> Option<DataAccount> {
    let file = dir.join(HOME_FILE);
    match std::fs::read_to_string(&file) {
        Ok(text) => read_latch(&file, &text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => match mac {
            DataAccount::Local => Some(DataAccount::Local),
            DataAccount::Account(id) => adopt_in(dir, id),
        },
        Err(e) => {
            tracing::error!(
                "[accounts] {} does not read ({e}): no account is home until it does",
                file.display()
            );
            None
        }
    }
}

fn read_latch(file: &Path, text: &str) -> Option<DataAccount> {
    match serde_json::from_str::<HomeFile>(text) {
        Ok(home) if !home.account.is_empty() => Some(DataAccount::Account(home.account)),
        _ => {
            tracing::error!(
                "[accounts] {} is not a home latch: no account is home until it is",
                file.display()
            );
            None
        }
    }
}

/// Write the latch for `id` in `dir` only if none is there: the whole file
/// is written aside and linked into place, so a reader never sees half of
/// it and a second writer loses to the first. What is latched is answered.
fn adopt_in(dir: &Path, id: &str) -> Option<DataAccount> {
    let file = dir.join(HOME_FILE);
    let written = (|| -> std::io::Result<()> {
        std::fs::create_dir_all(dir)?;
        let aside = dir.join(format!(".{HOME_FILE}.{}", std::process::id()));
        let body = serde_json::to_vec_pretty(&HomeFile {
            account: id.to_string(),
        })?;
        std::fs::write(&aside, body)?;
        let linked = std::fs::hard_link(&aside, &file);
        let _ = std::fs::remove_file(&aside);
        linked
    })();
    match written {
        Ok(()) => {
            tracing::info!("[accounts] this Mac's home account is now latched");
            Some(DataAccount::Account(id.to_string()))
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            let text = std::fs::read_to_string(&file).ok()?;
            read_latch(&file, &text)
        }
        Err(e) => {
            // Not latched yet: this account stands as home until a write
            // succeeds, as it would once latched.
            tracing::warn!("[accounts] the home latch could not be written yet: {e}");
            Some(DataAccount::Account(id.to_string()))
        }
    }
}

// ---- the declaration ----------------------------------------------------

/// The apps that keep their data per account, as the skill registry last
/// published them.
static DECLARED: RwLock<BTreeSet<String>> = RwLock::new(BTreeSet::new());

/// Apps a test declared, kept apart from the registry's list so a test that
/// loads skills elsewhere in the process does not drop them.
#[cfg(any(test, feature = "test-support"))]
static DECLARED_FOR_TESTS: RwLock<BTreeSet<String>> = RwLock::new(BTreeSet::new());

/// The skill registry publishes the apps that declare `data: per-account`
/// (the whole set, after every load).
pub fn declare(apps: BTreeSet<String>) {
    *DECLARED.write().unwrap_or_else(|e| e.into_inner()) = apps;
}

/// Declare `app` as keeping its data per account, for a test.
#[cfg(any(test, feature = "test-support"))]
pub fn declare_for_test(app: &str) {
    DECLARED_FOR_TESTS
        .write()
        .unwrap_or_else(|e| e.into_inner())
        .insert(app.to_string());
}

fn is_declared(app: &str) -> bool {
    #[cfg(any(test, feature = "test-support"))]
    if DECLARED_FOR_TESTS
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .contains(app)
    {
        return true;
    }
    DECLARED
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .contains(app)
}

// ---- the root -------------------------------------------------------------

/// Where an account's data of one app lives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppRoot {
    /// The home account: the app's existing places, as they are — its own
    /// folder's `data/` and its declared `sync.dir`.
    Existing,
    /// Another account's own root, `~/.linggen/accounts/<folder>/apps/<skill>/`.
    Own(PathBuf),
}

impl AppRoot {
    /// The app's data folder, for an app whose folder is `skill_dir`.
    pub fn data_dir(&self, skill_dir: &Path) -> PathBuf {
        match self {
            AppRoot::Existing => skill_dir.join("data"),
            AppRoot::Own(root) => root.join("data"),
        }
    }

    /// The app's sync folder, for an app that declares `sync.dir` as
    /// `declared` (resolved); `None` for an app that declares none.
    pub fn sync_dir(&self, declared: Option<&Path>) -> Option<PathBuf> {
        let declared = declared?;
        match self {
            AppRoot::Existing => Some(declared.to_path_buf()),
            AppRoot::Own(root) => Some(root.join("sync")),
        }
    }
}

/// Where `who`'s data of app `skill` lives: the existing places for the home
/// account (every app); an own root for any other account, only for an app
/// that declares per-account data; `None` otherwise — that account does not
/// reach the app. Creates nothing.
pub fn app_root(skill: &str, who: &DataAccount) -> Option<AppRoot> {
    root_in(
        &accounts_dir(),
        skill,
        who,
        home().as_ref(),
        is_declared(skill),
    )
}

/// [`app_root`] with the accounts folder `accounts`, the home account `home`
/// (`None`: no account is home) and whether `skill` declares.
fn root_in(
    accounts: &Path,
    skill: &str,
    who: &DataAccount,
    home: Option<&DataAccount>,
    declared: bool,
) -> Option<AppRoot> {
    if is_home(who, home) {
        return Some(AppRoot::Existing);
    }
    if !declared || !is_one_name(skill) {
        return None;
    }
    Some(AppRoot::Own(
        accounts.join(who.folder()).join("apps").join(skill),
    ))
}

// ---- a use inside the engine --------------------------------------------------

/// An app's data as a use inside the engine may reach it now — a turn's way
/// into the app (its tools, `AppTool`, `RunApp`, the Skill tool, a trigger,
/// a session bound to it), a page's command, a mission, the cloud save. Made
/// only by [`reach_app`]: every command the engine runs for an app takes one
/// (`SkillToolDef::execute_bound`), and so does the app's cloud save
/// (`cloud_save::target`), so nothing runs, reads or syncs an app's data
/// without asking whose it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppReach {
    app: String,
}

impl AppReach {
    /// The app this reach is for.
    pub fn app(&self) -> &str {
        &self.app
    }

    /// A reach of `app` for a test that runs an app's command directly.
    #[cfg(any(test, feature = "test-support"))]
    pub fn for_test(app: &str) -> Self {
        AppReach { app: app.to_string() }
    }
}

/// Whether `who`'s use reaches app `skill`'s data now, and the [`AppReach`]
/// that says so: asked of [`app_root`]. `None`: it does not — nothing of the
/// app is run, read or synced for that use.
pub fn reach_app(skill: &str, who: &DataAccount) -> Option<AppReach> {
    reach_of(skill, app_root(skill, who))
}

/// [`reach_app`] from the root [`app_root`] answered. The home account
/// reaches the app's existing places. An account with a root of its own
/// ([`AppRoot::Own`]) is not handed it yet: until slice E4 gives each
/// command, page and save the account's own root, it is refused as an
/// account with no root is (pinned by `an_own_root_is_not_handed_out_yet`).
fn reach_of(skill: &str, root: Option<AppRoot>) -> Option<AppReach> {
    match root? {
        AppRoot::Existing => Some(AppReach {
            app: skill.to_string(),
        }),
        AppRoot::Own(_) => None,
    }
}

/// What a use that does not reach an app is told, in the refusal fact the
/// doors answer with (`not_your_app`): one line, for a turn's tool and a
/// page alike.
pub fn not_your_app(app: &str) -> String {
    format!("not_your_app: {app}'s data belongs to another account on this Mac.")
}

/// Whether `who` is the home account `home` (`None`: no account is home).
/// The one compare [`app_root`] and [`store`] make.
fn is_home(who: &DataAccount, home: Option<&DataAccount>) -> bool {
    home == Some(who)
}

// ---- the engine's own stores ------------------------------------------------

/// The engine's own stores that carry a person's data and name no app's
/// folder: each belongs to an account like an app's data does. A closed set:
/// a door into one asks [`store`] with the asker's account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Store {
    /// The activity log (`~/.linggen/activity/`).
    Activity,
    /// Each app's quest facts (`~/.linggen/quests/`).
    Quests,
    /// The phones' Photos backup, its records and the backup folder.
    Media,
    /// The files a skill's `sync` serves and its per-device ledger
    /// (`~/.linggen/sync/`).
    SkillSync,
    /// A phone's facts and the quest stamps they make (`~/.linggen/facts/`).
    Facts,
    /// Retained device topics (`~/.linggen/topics/`) and their live delivery.
    Topics,
    /// The lines waiting to ring a closed phone (`~/.linggen/push/`).
    Push,
}

/// Where an account's part of one of the engine's own stores lives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoreRoot {
    /// The home account: the store where it is.
    Existing,
}

/// Where `who`'s part of the engine's own store `kind` lives: the existing
/// place for the home account; `None` for any other account — every store is
/// the home account's until each account has its own. Creates nothing.
pub fn store(kind: Store, who: &DataAccount) -> Option<StoreRoot> {
    store_with_home(kind, who, home().as_ref())
}

/// [`store`] with the home account `home` (`None`: no account is home): its
/// pure core, for a test that sets who is home.
pub fn store_with_home(_kind: Store, who: &DataAccount, home: Option<&DataAccount>) -> Option<StoreRoot> {
    is_home(who, home).then_some(StoreRoot::Existing)
}

#[cfg(test)]
mod tests;
