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
//! A use that reaches an app carries its root ([`AppReach`]); a command run
//! for the app is told where that root's folders are in three environment
//! values, set only by [`AppReach::apply_command_env`].
//!
//! Who is asking is resolved elsewhere (`server::person::Person::data_account`);
//! whether a person may use an app asks [`app_root`] (`server::people`).

use std::collections::BTreeSet;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::RwLock;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// The account a piece of data belongs to. Kept on disk as
/// `{"account": "<id>"}` or `"local"`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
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

/// The account this Mac is signed in to now, or [`DataAccount::Local`].
pub fn this_mac() -> DataAccount {
    match signed_in() {
        Some((id, _)) => DataAccount::Account(id),
        None => DataAccount::Local,
    }
}

/// The one read of the account file for whose data this Mac's own use
/// carries: the id signed in here and its display name; `None` signed out.
fn signed_in() -> Option<(String, Option<String>)> {
    let account = crate::account::load_account()?;
    let id = account.user_id.filter(|id| !id.is_empty())?;
    let name = account.user_name.filter(|n| !n.trim().is_empty());
    Some((id, name))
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
/// without asking whose it is. It carries the account asked about and the
/// root [`app_root`] answered for it: the existing places for the home
/// account, an own root for another.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppReach {
    app: String,
    account: DataAccount,
    root: AppRoot,
}

// ---- what a command of an app is told -------------------------------------------

/// The app's data folder as the command's account has it: the app's own
/// `data/` for the home account, `<root>/data` for another.
pub const APP_DATA_ENV: &str = "LINGGEN_APP_DATA";
/// The quests folder of the command's account: the existing `quests/` for
/// the home account, `accounts/<folder>/quests/` for another.
pub const QUESTS_DIR_ENV: &str = "LINGGEN_QUESTS_DIR";
/// The sync folder of the command's account, only for an app that declares
/// `sync`: its declared `sync.dir` for the home account, `<root>/sync` for
/// another.
pub const SYNC_DIR_ENV: &str = "LINGGEN_SYNC_DIR";

impl AppReach {
    /// The app this reach is for.
    pub fn app(&self) -> &str {
        &self.app
    }

    /// The account whose data this use carries.
    pub fn account(&self) -> &DataAccount {
        &self.account
    }

    /// Where this use reaches the app's data.
    pub fn root(&self) -> &AppRoot {
        &self.root
    }

    /// The app's data folder as this use reaches it, for an app whose
    /// folder is `skill_dir`. Creates nothing.
    pub fn data_dir(&self, skill_dir: &Path) -> PathBuf {
        self.root.data_dir(skill_dir)
    }

    /// The app's folder as this use's account has it, for an app whose
    /// folder is `skill_dir`: that folder itself for the home account; the
    /// own root for another, which holds only that account's `data/` and
    /// `sync/`. A path the app declares inside its folder (a save, a state
    /// flag, a world line) is read under it. Creates nothing.
    pub fn folder(&self, skill_dir: &Path) -> PathBuf {
        match &self.root {
            AppRoot::Existing => skill_dir.to_path_buf(),
            AppRoot::Own(root) => root.clone(),
        }
    }

    /// Where this use's account keeps the bookkeeping of the app's cloud
    /// save — the version it last agreed on and the facts last heard
    /// (`cloud_save`): `~/.linggen/sync/` for the home account, as ever;
    /// `<root>/cloud/` for another, apart from its `data/` and `sync/`.
    /// Creates nothing.
    pub fn save_books_dir(&self) -> PathBuf {
        match &self.root {
            AppRoot::Existing => crate::paths::linggen_home().join("sync"),
            AppRoot::Own(root) => root.join("cloud"),
        }
    }

    /// The one place a command run for an app is told where its account's
    /// data is: [`APP_DATA_ENV`], [`QUESTS_DIR_ENV`] and, for an app that
    /// declares `sync` (`declared_sync`, as written), [`SYNC_DIR_ENV`]. A
    /// value that does not apply is removed, never inherited. An own root's
    /// folders are made here on first use, empty — nothing of the home
    /// account's is copied in; the home account's places are only named.
    /// The command's working folder and the app's shipped files do not
    /// change with the account. `skill_dir`: the app's folder (`None`: the
    /// home account is told no data folder).
    pub fn apply_command_env(
        &self,
        command: &mut Command,
        skill_dir: Option<&Path>,
        declared_sync: Option<&str>,
    ) -> io::Result<()> {
        let declared = declared_sync.map(|dir| crate::util::resolve_path(Path::new(dir)));
        let sync = self.root.sync_dir(declared.as_deref());
        let (data, quests) = match &self.root {
            AppRoot::Existing => (
                skill_dir.map(|dir| self.root.data_dir(dir)),
                existing_place(Store::Quests).dir,
            ),
            AppRoot::Own(root) => {
                let data = self.root.data_dir(root);
                let quests = own_quests_dir(root)?;
                for dir in [Some(&data), Some(&quests), sync.as_ref()]
                    .into_iter()
                    .flatten()
                {
                    std::fs::create_dir_all(dir)?;
                }
                (Some(data), quests)
            }
        };
        set_or_remove(command, APP_DATA_ENV, data.as_deref());
        set_or_remove(command, QUESTS_DIR_ENV, Some(&quests));
        set_or_remove(command, SYNC_DIR_ENV, sync.as_deref());
        Ok(())
    }

    /// A reach of `app` at the home account's existing places, for a test
    /// that runs an app's command directly: the account this Mac is signed
    /// in to.
    #[cfg(any(test, feature = "test-support"))]
    pub fn for_test(app: &str) -> Self {
        reach_of(app, &this_mac(), Some(AppRoot::Existing)).unwrap()
    }

    /// A reach of `app` at an own root `root`, for a test: of an account
    /// no Mac is signed in to.
    #[cfg(any(test, feature = "test-support"))]
    pub fn for_test_own(app: &str, root: PathBuf) -> Self {
        let nobody = DataAccount::Account("u-for-test-own".into());
        reach_of(app, &nobody, Some(AppRoot::Own(root))).unwrap()
    }

    /// A reach of `app` by `account` at `root`, for a test.
    #[cfg(any(test, feature = "test-support"))]
    pub fn for_test_as(app: &str, account: DataAccount, root: AppRoot) -> Self {
        reach_of(app, &account, Some(root)).unwrap()
    }
}

fn set_or_remove(command: &mut Command, name: &str, value: Option<&Path>) {
    match value {
        Some(value) => command.env(name, value),
        None => command.env_remove(name),
    };
}

/// The quests folder of the account whose own root is `root`: an own root
/// is always `accounts/<folder>/apps/<skill>` ([`root_in`]), and the
/// account's quests are its own place of [`Store::Quests`], shared by its
/// apps.
fn own_quests_dir(root: &Path) -> io::Result<PathBuf> {
    let account = root.parent().and_then(Path::parent).ok_or_else(|| {
        io::Error::other(format!("{} is not an account's own root", root.display()))
    })?;
    Ok(own_store_dir(account, Store::Quests))
}

/// Whether `who`'s use reaches app `skill`'s data now, and the [`AppReach`]
/// that says so: asked of [`app_root`]. `None`: it does not — nothing of the
/// app is run, read or synced for that use.
pub fn reach_app(skill: &str, who: &DataAccount) -> Option<AppReach> {
    reach_of(skill, who, app_root(skill, who))
}

/// [`reach_app`] from the root [`app_root`] answered for `who`: the reach
/// carries the account and that root, the home account's existing places or
/// another account's own.
fn reach_of(skill: &str, who: &DataAccount, root: Option<AppRoot>) -> Option<AppReach> {
    Some(AppReach {
        app: skill.to_string(),
        account: who.clone(),
        root: root?,
    })
}

/// What a use that does not reach an app is told, in the refusal fact the
/// doors answer with (`not_your_app`): one line, for a turn's tool and a
/// page alike.
pub fn not_your_app(app: &str) -> String {
    format!("not_your_app: {app}'s data belongs to another account on this Mac.")
}

/// Whether `who` is the home account `home` (`None`: no account is home).
/// The one compare [`app_root`], [`store`] and [`is_account_of`] make.
fn is_home(who: &DataAccount, home: Option<&DataAccount>) -> bool {
    home == Some(who)
}

// ---- the engine's own stores ------------------------------------------------

/// The engine's own stores that carry a person's data and name no app's
/// folder: each belongs to an account like an app's data does. A closed set:
/// a door into one asks [`store`] with the asker's account, and reads and
/// writes only under the place it answers.
///
/// The lines waiting to ring a closed phone are not a store with a place:
/// they are kept in one file for every account, each line naming its own
/// ([`named_account`], [`is_account_of`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Store {
    /// The activity log.
    Activity,
    /// Each app's quest facts, the setup quests (`linggen.json`) among them.
    Quests,
    /// The phones' Photos backup: its records, and the originals.
    Media,
    /// What each paired device holds of a skill's `sync` (its ledger).
    SkillSync,
    /// What each paired device last said happened (its facts ledger).
    Facts,
    /// Retained device topics.
    Topics,
    /// Ling's welcome: whether the account is new on this Mac
    /// (`server::welcome`).
    Welcome,
    /// An explicit account preference: the person's own name (`account::preferred`).
    Identity,
    /// The Linggen Cloud purchases Ling has thanked (`account::purchase`).
    Purchases,
    /// App moments waiting for Yinyue to tell, kept past a restart
    /// (`server::yinyue_moments::kept`).
    Moments,
    /// What Ling is still to say of the app and the account, and what she has
    /// said once (`server::ling_events`).
    LingEvents,
    /// What the person asked not to have brought up, and what their phone
    /// promised to ask them (`leave_alone`).
    LeaveAlone,
}

impl Store {
    /// The store's folder: under `~/.linggen/` for the home account (the
    /// Photos records aside), under `accounts/<folder>/` for another.
    fn name(self) -> &'static str {
        match self {
            Store::Activity => "activity",
            Store::Quests => "quests",
            Store::Media => "media",
            Store::SkillSync => "sync",
            Store::Facts => "facts",
            Store::Topics => "topics",
            Store::Welcome => "welcome",
            Store::Identity => "identity",
            Store::Purchases => "purchases",
            Store::Moments => "moments",
            Store::LingEvents => "ling-events",
            Store::LeaveAlone => "leave-alone",
        }
    }
}

/// Where an account's part of one of the engine's own stores lives. Made
/// only here ([`store`], [`existing_place`], [`own_places`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoreRoot {
    kind: Store,
    dir: PathBuf,
    home: bool,
}

/// The app whose own folder keeps the home account's Photos records, and
/// whose pipeline analyses them: the one place the engine names it, until
/// the app declares its media folder itself.
const HOME_MEDIA_APP: &str = "apple-shifu";

impl StoreRoot {
    /// Another account's `kind` at `dir`, for a test.
    #[cfg(any(test, feature = "test-support"))]
    pub fn for_test(kind: Store, dir: PathBuf) -> Self {
        Self { kind, dir, home: false }
    }

    /// Which store this is.
    pub fn kind(&self) -> Store {
        self.kind
    }

    /// The store's folder for this account. Creates nothing.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Whether this is the home account's place: the store where it has
    /// always been.
    pub fn is_home(&self) -> bool {
        self.home
    }

    /// The Photos backup's originals: `~/Pictures/iPhone Backup` for the
    /// home account; `<media>/backup` for another. `None` for any other
    /// store. Creates nothing.
    pub fn originals(&self) -> Option<PathBuf> {
        if self.kind != Store::Media {
            return None;
        }
        Some(match self.home {
            true => dirs::home_dir()
                .unwrap_or_default()
                .join("Pictures")
                .join("iPhone Backup"),
            false => self.dir.join("backup"),
        })
    }

    /// The folder of the app whose pipeline analyses this Photos backup:
    /// the home account's alone. `None` for another account's backup, which
    /// no app's pipeline reads, and for any other store.
    pub fn media_scanner(&self) -> Option<PathBuf> {
        (self.kind == Store::Media && self.home)
            .then(|| crate::paths::global_skills_dir().join(HOME_MEDIA_APP))
    }
}

/// The store `kind` where it has always been: the home account's place.
/// For the engine's own work that is the home account's whoever is signed
/// in (the setup quests' tick, a reading of this Mac given to each person
/// through its own view) and for the files of this Mac's own kept beside a
/// store (perception's). Every caller is listed in the lock
/// `the_existing_places_are_named_by_listed_callers`. Creates nothing.
pub fn existing_place(kind: Store) -> StoreRoot {
    let home = crate::paths::linggen_home();
    let dir = match kind {
        Store::Media => crate::paths::global_skills_dir()
            .join(HOME_MEDIA_APP)
            .join("data")
            .join(Store::Media.name()),
        Store::Activity => home_activity_dir(),
        _ => home.join(kind.name()),
    };
    StoreRoot { kind, dir, home: true }
}

/// The home account's activity log folder.
#[cfg(not(test))]
fn home_activity_dir() -> PathBuf {
    crate::paths::linggen_home().join(Store::Activity.name())
}

/// A test run must never leave rows in the user's own log: a folder per
/// process, as cargo runs test binaries in parallel.
#[cfg(test)]
fn home_activity_dir() -> PathBuf {
    std::env::temp_dir().join(format!("ling-activity-test-{}", std::process::id()))
}

/// Where `who`'s part of the engine's own store `kind` lives: the existing
/// place for the home account; `accounts/<folder>/<store>/` for any other
/// (a signed-out Mac too, once a home is kept), made empty by its first
/// writer — nothing of the home account's is copied in. `None` while no
/// account is home: then no one reaches a store. Creates nothing.
pub fn store(kind: Store, who: &DataAccount) -> Option<StoreRoot> {
    store_with_home(kind, who, home().as_ref())
}

/// [`store`] with the home account `home` (`None`: no account is home): its
/// core, for a test that sets who is home.
pub fn store_with_home(kind: Store, who: &DataAccount, home: Option<&DataAccount>) -> Option<StoreRoot> {
    store_in(&accounts_dir(), kind, who, home)
}

/// [`store_with_home`] with the accounts folder `accounts`.
fn store_in(accounts: &Path, kind: Store, who: &DataAccount, home: Option<&DataAccount>) -> Option<StoreRoot> {
    home?;
    if is_home(who, home) {
        return Some(existing_place(kind));
    }
    Some(StoreRoot {
        kind,
        dir: own_store_dir(&accounts.join(who.folder()), kind),
        home: false,
    })
}

/// An account's own folder of store `kind`, in its folder `account`
/// (`accounts/<folder>`): the one way an own place is named.
fn own_store_dir(account: &Path, kind: Store) -> PathBuf {
    account.join(kind.name())
}

/// Every own place of store `kind` kept on this Mac now — each account's
/// but the home account's — for the engine's work over all of them (a
/// rotation, a watcher). Creates nothing.
pub fn own_places(kind: Store) -> Vec<StoreRoot> {
    let Ok(entries) = std::fs::read_dir(accounts_dir()) else {
        return Vec::new();
    };
    let mut out: Vec<StoreRoot> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .map(|account| own_store_dir(&account, kind))
        .filter(|dir| dir.is_dir())
        .map(|dir| StoreRoot { kind, dir, home: false })
        .collect();
    out.sort_by(|a, b| a.dir.cmp(&b.dir));
    out
}

// ---- records kept in one file for every account --------------------------------

/// How a record kept in one file for every account (a line waiting to ring
/// a phone, a session's `mac_account`) names whose it is: none for the home
/// account — as every record was kept before records named one — and the
/// account for any other. Read back only with [`is_account_of`] or
/// [`named_or_home`].
pub fn named_account(who: &DataAccount) -> Option<DataAccount> {
    (!is_home(who, home().as_ref())).then(|| who.clone())
}

/// Whether a record that names `named` ([`named_account`]) is `who`'s:
/// none named is the home account's; a person with no account (`None`)
/// has none.
pub fn is_account_of(named: Option<&DataAccount>, who: Option<&DataAccount>) -> bool {
    who.is_some_and(|who| named_or_home(named, home().as_ref()).as_ref() == Some(who))
}

/// The account a record that names `named` ([`named_account`]) is of, with
/// the home account `home` (`None`: no account is home): the one it names,
/// else the home account's.
pub fn named_or_home(named: Option<&DataAccount>, home: Option<&DataAccount>) -> Option<DataAccount> {
    named.or(home).cloned()
}

// ---- memory ------------------------------------------------------------------

/// Whose this Mac's own use of memory is now: the account signed in here
/// (with its display name) and this Mac's home account. The one answer
/// memory takes for every row this Mac hands it and every read this Mac
/// asks of it — Linggen's own sessions, the plugin hosts, the CLI — asked
/// at every call (`memory_host` installs it on the store it opens; memory
/// decides from it whose a call is, `ling_mem::call::who`). A self-reported
/// account from a caller is never taken.
pub fn memory_machine() -> ling_mem::Machine {
    let signed_in = signed_in();
    let mac = match &signed_in {
        Some((id, _)) => DataAccount::Account(id.clone()),
        None => DataAccount::Local,
    };
    machine_of(signed_in, home_in(&accounts_dir(), &mac))
}

/// [`memory_machine`] from the account signed in and the home account
/// (`None`: the latch does not read).
fn machine_of(
    signed_in: Option<(String, Option<String>)>,
    home: Option<DataAccount>,
) -> ling_mem::Machine {
    ling_mem::Machine {
        signed_in: signed_in.map(|(id, name)| ling_mem::Person { id, name }),
        home: match home {
            Some(DataAccount::Account(id)) => ling_mem::Home::Account(id),
            Some(DataAccount::Local) => ling_mem::Home::NotYet,
            None => ling_mem::Home::Unknown,
        },
    }
}

/// What a status says of whose memory this Mac writes now: the account's
/// display name (its id when it has none), or that no account is signed in
/// and rows are the home account's.
pub fn memory_account_line(machine: &ling_mem::Machine) -> String {
    match (&machine.signed_in, &machine.home) {
        (Some(p), home) => {
            let name = p.name.clone().unwrap_or_else(|| p.id.clone());
            match home.id() == Some(p.id.as_str()) {
                true => name,
                false => format!("{name} (not this Mac's home account: its own rows only)"),
            }
        }
        (None, ling_mem::Home::Unknown) => {
            "no account signed in; this Mac's home account cannot be read".to_string()
        }
        (None, _) => "no account signed in; rows are this Mac's home account's".to_string(),
    }
}

#[cfg(test)]
mod tests;
