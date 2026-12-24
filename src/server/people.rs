//! The people of this Mac's household: what each person who is not the
//! owner may use here — their level, which apps, which of this Mac's models,
//! and how many tokens a day. Kept in `people.json`, by person (an account's
//! id, or a device's own stamp while its phone is signed out: the strings
//! `person::Person` writes), never by device.
//!
//! This file is the one reader and writer of `people.json` (lock:
//! `the_people_file_is_read_and_written_here_alone`). What it answers, each
//! other place asks and none decides again:
//! - the level a person stands at ([`People::level_of`], asked by
//!   `person::standing_of`);
//! - the ceiling a turn of theirs runs under ([`People::ceiling_of`], asked
//!   by `chat::policy::turn_policy`);
//! - whether they may use an app ([`People::may_use_app`], asked by every
//!   way into an app and every list of apps they are shown);
//! - whether they may read what the owner shares of an app (`people/share.rs`);
//! - whether their next turn may start ([`People::refusal_for`]), counted
//!   against the day's tokens they have used.
//!
//! The owner has no row and no limit. New members inherit the editable
//! guest preset, initially chat, Lingjing and DJ on Linggen Cloud's model.
//! Legacy individual rows retain their previous settings. A room's guest keeps the room's own config as its
//! ceiling (`chat::policy`), the same type, built in the same place.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant, SystemTime};

use serde::{Deserialize, Serialize};

mod roles;
mod share;
pub(crate) use roles::{Role, RoleMode};
pub(crate) use share::NotShared;

use crate::engine::permission::PermissionMode;
use crate::server::person::{Person, DEVICE_DEFAULT, MOST_FOR_ANOTHER};
use crate::state_fs::devices::PairedDevice;

/// What a person's turn is held to besides their level: the apps and the
/// Mac's models it may use (`SessionPolicy::person`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Ceiling {
    pub skills: Vec<String>,
    pub models: Vec<String>,
}

/// Why a person's turn does not start: a fact the companion words
/// (`status` in the chat's reply), never a sentence made here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Refusal {
    /// The owner has shared none of this Mac's models with them.
    NoModel,
    /// They have used the day's tokens (the day turns at UTC midnight, as a
    /// room's budget does).
    OverLimit,
}

impl Refusal {
    /// The word the chat's reply carries.
    pub(crate) fn status(self) -> &'static str {
        match self {
            Refusal::NoModel => "no_model",
            Refusal::OverLimit => "over_limit",
        }
    }
}

/// What happened to a person's settings when their phone signed in
/// (`person_changed`): the People page says it in one line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Arrival {
    /// The account had none: what the owner chose for the signed-out phone
    /// is now the account's.
    Moved,
    /// The account had its own: they stand, and the phone's are dropped.
    Kept,
}

/// One person's settings.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PersonSettings {
    /// The most they may do (chat, read or edit); unset, read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub level: Option<PermissionMode>,
    /// The apps they may use; unset, all (but those the owner keeps).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub apps: Option<Vec<String>>,
    /// The models of this Mac their turns may run on; none, none.
    #[serde(default)]
    pub models: Vec<String>,
    /// The tokens a day they may use on this Mac's models; unset, no limit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub daily_tokens: Option<u64>,
    /// How their settings came to be the account's, when a sign-in did it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arrival: Option<Arrival>,
}

/// What `people.json` stores for one person: either an assigned `role_id`, or
/// legacy individual settings (`role_id: None`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct PersonRecord {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    role_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    level: Option<PermissionMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    apps: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    models: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    daily_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    arrival: Option<Arrival>,
}

impl PersonRecord {
    fn from_settings(settings: PersonSettings) -> Self {
        Self {
            role_id: None,
            level: settings.level,
            apps: settings.apps,
            models: settings.models,
            daily_tokens: settings.daily_tokens,
            arrival: settings.arrival,
        }
    }
}

/// What the owner keeps to themselves.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct OwnerSide {
    /// Apps no one else uses.
    #[serde(default)]
    pub mine_only: Vec<String>,
    /// Apps whose sync folder the household may read (`people/share.rs`).
    #[serde(default, skip_serializing_if = "share::Shares::is_empty")]
    shared: share::Shares,
}

/// The file: the owner's side, configurable roles, and each person's row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct People {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    pub owner: OwnerSide,
    #[serde(default = "roles::default_roles")]
    roles: Vec<Role>,
    /// By the person's kept string (`Person::wire`).
    #[serde(default)]
    people: BTreeMap<String, PersonRecord>,
    /// The file is there and could not be read: until it reads again, no one
    /// but the owner is given anything ([`People::closed`]).
    #[serde(skip)]
    closed: bool,
}

/// 3: a new household's Guest has DJ ([`People::brought_up`]).
const VERSION: u32 = 3;

impl Default for People {
    fn default() -> Self {
        Self {
            version: VERSION,
            owner: OwnerSide::default(),
            roles: roles::default_roles(),
            people: BTreeMap::new(),
            closed: false,
        }
    }
}

fn closed_settings(arrival: Option<Arrival>) -> PersonSettings {
    PersonSettings {
        level: Some(PermissionMode::Chat),
        apps: Some(Vec::new()),
        models: Vec::new(),
        daily_tokens: None,
        arrival,
    }
}

impl People {
    /// A file kept before [`VERSION`] as it is read now: its Guest, when the
    /// owner never edited it, is given what a new household's has. An edited
    /// one is left as it is, and the first write settles it.
    fn brought_up(mut self) -> Self {
        if self.version < VERSION {
            roles::bring_guest_up(&mut self.roles);
        }
        self
    }

    /// All configured roles.
    pub(crate) fn roles(&self) -> &[Role] {
        &self.roles
    }

    /// The role id effective for `person`: their assigned role, `None` for
    /// legacy individual settings (or owner/closed), or the fallback `guest`
    /// preset for a new, unassigned member when that preset exists.
    pub(crate) fn role_id_of(&self, person: &Person) -> Option<&str> {
        if !person.is_another() || self.closed {
            return None;
        }
        match self.people.get(&person.wire()) {
            Some(record) => record.role_id.as_deref(),
            None => self
                .roles
                .iter()
                .find(|r| r.id == roles::DEFAULT_ROLE_ID)
                .map(|r| r.id.as_str()),
        }
    }

    /// Resolve a role by id into effective [`PersonSettings`]; a missing role
    /// fails closed (chat, no apps, no models). Never inspects `role.name`.
    fn resolve_role(&self, id: &str, arrival: Option<Arrival>) -> PersonSettings {
        let Some(role) = self.roles.iter().find(|r| r.id == id) else {
            return closed_settings(arrival);
        };
        PersonSettings {
            level: Some(role.level.min(MOST_FOR_ANOTHER)),
            apps: role.apps.clone(),
            models: role.models.clone(),
            daily_tokens: role.daily_tokens,
            arrival,
        }
    }

    /// The effective settings of `person`: resolved from their assigned role,
    /// their legacy individual settings, or the fallback `guest` role for a
    /// new member. Fails closed when the file is unreadable or a role is
    /// missing. The owner and no one have no row.
    pub(crate) fn settings_of(&self, person: &Person) -> PersonSettings {
        if !person.is_another() {
            return PersonSettings::default();
        }
        if self.closed {
            return closed_settings(None);
        }
        match self.people.get(&person.wire()) {
            Some(record) => match record.role_id.as_deref() {
                Some(id) => self.resolve_role(id, record.arrival),
                None => PersonSettings {
                    level: record.level.map(|l| l.min(MOST_FOR_ANOTHER)),
                    apps: record.apps.clone(),
                    models: record.models.clone(),
                    daily_tokens: record.daily_tokens,
                    arrival: record.arrival,
                },
            },
            None => self.resolve_role(roles::DEFAULT_ROLE_ID, None),
        }
    }

    /// What stands in for a people file that is there and does not read:
    /// everyone but the owner at chat, with no app and no model. What the
    /// owner chose cannot be known, so nothing is given.
    fn closed() -> Self {
        Self {
            closed: true,
            roles: Vec::new(),
            ..Self::default()
        }
    }

    /// The level `person` stands at when they are not the owner.
    pub(crate) fn level_of(&self, person: &Person) -> PermissionMode {
        self.settings_of(person)
            .level
            .unwrap_or(DEVICE_DEFAULT)
            .min(MOST_FOR_ANOTHER)
    }

    /// Whether `person` may use app `app`: only when their account has a
    /// root for the app's data ([`has_root`]) — the Mac's home account for
    /// every app, any other account for an app that keeps its data per
    /// account — and then the owner any; anyone else every app the owner has
    /// not kept, within their own list when they have one. The one answer
    /// every way into an app and every list asks, the owner's included.
    pub(crate) fn may_use_app(&self, person: &Person, app: &str) -> bool {
        has_root(person, app) && self.gives_app(person, app)
    }

    /// What the owner chose: the owner any app; anyone else every app the
    /// owner has not kept, within their own list when they have one.
    fn gives_app(&self, person: &Person, app: &str) -> bool {
        if person.is_owner() {
            return true;
        }
        if self.owner.mine_only.iter().any(|a| a == app) {
            return false;
        }
        self.settings_of(person)
            .apps
            .is_none_or(|list| list.iter().any(|a| a == app))
    }

    /// The ceiling of `person`'s turn: of the apps `installed`, those they
    /// may use; and their models, with each one's successor too.
    pub(crate) fn ceiling_of(&self, person: &Person, installed: &[String]) -> Ceiling {
        Ceiling {
            skills: installed
                .iter()
                .filter(|app| self.may_use_app(person, app))
                .cloned()
                .collect(),
            models: crate::server::rtc::room_config::with_successors(
                self.settings_of(person).models,
            ),
        }
    }

    /// Whether `person`'s turns may run on this Mac's model `model`: the owner
    /// any; anyone else those they were given.
    pub(crate) fn may_run_model(&self, person: &Person, model: &str) -> bool {
        person.is_owner()
            || self
                .ceiling_of(person, &[])
                .models
                .iter()
                .any(|m| m == model)
    }

    /// Why `person`'s next turn must not start, given the tokens `used` they
    /// have used today; `None` for the owner and for a turn that may.
    pub(crate) fn refusal_for(&self, person: &Person, used: u64) -> Option<Refusal> {
        if person.is_owner() {
            return None;
        }
        let settings = self.settings_of(person);
        if settings.models.is_empty() {
            return Some(Refusal::NoModel);
        }
        let over = settings.daily_tokens.is_some_and(|limit| used >= limit);
        over.then_some(Refusal::OverLimit)
    }

    /// Set what `patch` names of `person`'s settings (`role_id` to assign a
    /// role, or individual legacy fields); `Err` words the first thing wrong
    /// with it, and nothing is changed.
    pub(crate) fn set(
        &mut self,
        person: &Person,
        patch: &serde_json::Map<String, serde_json::Value>,
    ) -> Result<(), &'static str> {
        if !person.is_another() {
            return Err("only another person has settings");
        }
        if patch.is_empty() {
            return Ok(());
        }
        if let Some(role_val) = patch.get("role_id") {
            for (key, value) in patch {
                match key.as_str() {
                    "role_id" => {}
                    "arrival" if value.is_null() => {}
                    "level" | "apps" | "models" | "daily_tokens" => {
                        return Err("cannot mix role_id with individual settings");
                    }
                    _ => return Err("not a setting of a person"),
                }
            }
            let role_id = role_val
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or("role_id must be a role id string")?;
            if !self.roles.iter().any(|r| r.id == role_id) {
                return Err("unknown role");
            }
            let arrival = if patch.contains_key("arrival") {
                None
            } else {
                self.people.get(&person.wire()).and_then(|r| r.arrival)
            };
            self.people.insert(
                person.wire(),
                PersonRecord {
                    role_id: Some(role_id.to_string()),
                    arrival,
                    ..PersonRecord::default()
                },
            );
            return Ok(());
        }
        // Clearing `arrival` alone preserves any existing role assignment.
        if patch.len() == 1 && patch.get("arrival").is_some_and(serde_json::Value::is_null) {
            if let Some(existing) = self.people.get_mut(&person.wire()) {
                existing.arrival = None;
            }
            return Ok(());
        }
        if self.people.get(&person.wire()).is_some_and(|row| row.role_id.is_some()) {
            return Err("edit the assigned role or choose another role");
        }
        let mut next = self.settings_of(person);
        next.apply(patch)?;
        self.people
            .insert(person.wire(), PersonRecord::from_settings(next));
        Ok(())
    }

    /// Create (`role.id == ""`) or update (non-empty `role.id`) a role.
    pub(crate) fn save_role(&mut self, role: Role) -> Result<Role, &'static str> {
        roles::save_role(&mut self.roles, role, tidy)
    }

    /// Delete a role by id; rejects unknown ids and roles assigned to any member.
    pub(crate) fn delete_role(&mut self, id: &str) -> Result<(), &'static str> {
        let trimmed = id.trim();
        let assigned = self
            .people
            .values()
            .any(|p| p.role_id.as_deref() == Some(trimmed));
        roles::delete_role(&mut self.roles, id, assigned)
    }

    /// Set the apps the owner keeps to themselves.
    pub(crate) fn keep_for_owner(&mut self, apps: Vec<String>) {
        self.owner.mine_only = tidy(apps);
    }

    /// A person became another (a signed-out phone signed in; a phone paired
    /// again as a new row): what was set for the phone's person goes to the
    /// one it became. Nothing happens unless the person before was a device
    /// that is now someone else — the settings of an account stay the
    /// account's, and a phone that claims this Mac's own account unverified is
    /// still its device. What happened, for an account.
    fn follow(&mut self, before: &Person, after: &Person) -> Option<Arrival> {
        match before.is_device() && before != after {
            true => self.carry(&before.wire(), after),
            false => None,
        }
    }

    /// Move what was set for `from` (a signed-out phone's person) to `to`
    /// (who it became): another phone's stamp, kept as it was; an account,
    /// which keeps its own when it has some and takes the phone's when not.
    /// What happened, for an account.
    fn carry(&mut self, from: &str, to: &Person) -> Option<Arrival> {
        let moved = self.people.remove(from)?;
        if !to.is_another() {
            return None;
        }
        let key = to.wire();
        if to.is_device() {
            self.people.insert(key, moved);
            return None;
        }
        let arrival = match self.people.contains_key(&key) {
            true => Arrival::Kept,
            false => Arrival::Moved,
        };
        let mut settings = self.people.remove(&key).unwrap_or(moved);
        settings.arrival = Some(arrival);
        self.people.insert(key, settings);
        Some(arrival)
    }
}

impl PersonSettings {
    /// Apply the keys of `patch` — `level`, `apps` (null: all), `models`,
    /// `daily_tokens` (null: none), `arrival` (null: seen) — or none of them.
    fn apply(
        &mut self,
        patch: &serde_json::Map<String, serde_json::Value>,
    ) -> Result<(), &'static str> {
        let mut next = self.clone();
        for (key, value) in patch {
            match key.as_str() {
                "level" => next.level = Some(level_of_word(value)?),
                "apps" => next.apps = optional(value, strings)?,
                "models" => next.models = strings(value)?,
                "daily_tokens" => next.daily_tokens = optional(value, count)?,
                "arrival" if value.is_null() => next.arrival = None,
                _ => return Err("not a setting of a person"),
            }
        }
        *self = next;
        Ok(())
    }
}

/// A level the owner may give another person: chat, read or edit.
fn level_of_word(value: &serde_json::Value) -> Result<PermissionMode, &'static str> {
    let level: PermissionMode = serde_json::from_value(value.clone()).map_err(|_| "not a level")?;
    match level > MOST_FOR_ANOTHER {
        true => Err("admin is the owner's own; set chat, read or edit"),
        false => Ok(level),
    }
}

fn optional<T>(
    value: &serde_json::Value,
    read: fn(&serde_json::Value) -> Result<T, &'static str>,
) -> Result<Option<T>, &'static str> {
    match value.is_null() {
        true => Ok(None),
        false => read(value).map(Some),
    }
}

fn strings(value: &serde_json::Value) -> Result<Vec<String>, &'static str> {
    let list = value.as_array().ok_or("a list of names")?;
    let names: Option<Vec<String>> = list
        .iter()
        .map(|v| v.as_str().map(str::to_string))
        .collect();
    names.map(tidy).ok_or("a list of names")
}

fn count(value: &serde_json::Value) -> Result<u64, &'static str> {
    value.as_u64().ok_or("a whole number")
}

/// A list of names without blanks or repeats, in the order given.
fn tidy(names: Vec<String>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    names
        .into_iter()
        .map(|n| n.trim().to_string())
        .filter(|n| !n.is_empty() && seen.insert(n.clone()))
        .collect()
}

/// Whose a row's old level was: the account the row claims — the owner chose
/// it for that account's phone, and it waits for the relay to vouch for it
/// (until then the phone is its device at read) — else who the row is now.
/// Only the first file asks this; nothing after it reads a claim for a person.
fn of_legacy_row(row: &PairedDevice, mac: Option<&str>) -> Person {
    let now = crate::server::person::of_device(row, mac);
    let claimed = row.account.as_ref().map(|a| crate::server::person::asking(Some(&a.id)));
    match (now.is_device(), claimed) {
        (true, Some(account)) if account.is_another() && !account.is_device() => account,
        _ => now,
    }
}

/// The people file as the device rows made it: each person's level is the
/// lowest any of their rows held (a row with none held read), never more
/// than any one of them had. A person none of whose rows held a level, the
/// owner's rows and no one's are not in it.
fn first_people(devices: &[PairedDevice], mac: Option<&str>) -> People {
    // Per person: whether any of their rows held a level, and the lowest.
    let mut held: BTreeMap<String, (bool, PermissionMode)> = BTreeMap::new();
    for row in devices {
        let person = of_legacy_row(row, mac);
        if !person.is_another() {
            continue;
        }
        let level = row
            .legacy_permission
            .unwrap_or(DEVICE_DEFAULT)
            .min(MOST_FOR_ANOTHER);
        let (any, lowest) = held.entry(person.wire()).or_insert((false, level));
        *any |= row.legacy_permission.is_some();
        *lowest = (*lowest).min(level);
    }
    People {
        version: VERSION,
        owner: OwnerSide::default(),
        roles: roles::default_roles(),
        closed: false,
        people: held
            .into_iter()
            .filter(|(_, (any, _))| *any)
            .map(|(key, (_, level))| {
                let record = PersonRecord {
                    level: Some(level),
                    ..PersonRecord::default()
                };
                (key, record)
            })
            .collect(),
    }
}

/// Whether `person`'s account has a root for app `app`'s data
/// (`account::data::app_root`): a device that named no account, and no one,
/// have none.
fn has_root(person: &Person, app: &str) -> bool {
    person
        .data_account()
        .is_some_and(|who| crate::account::data::app_root(app, &who).is_some())
}

// ---- the file ----------------------------------------------------------

/// How long a read is trusted before the file's stamp is looked at again.
const RECHECK: Duration = Duration::from_secs(1);

type Stamp = Option<(SystemTime, u64)>;

struct Cached {
    people: Arc<People>,
    stamp: Stamp,
    checked: Instant,
}

/// The people file, cached; every write goes through [`Store::modify`].
struct Store {
    path: PathBuf,
    cache: Mutex<Option<Cached>>,
}

fn stamp_of(path: &std::path::Path) -> Stamp {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

impl Store {
    fn at(path: PathBuf) -> Self {
        Self {
            path,
            cache: Mutex::new(None),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Option<Cached>> {
        self.cache.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The people as they are: from memory, the file looked at again when it
    /// is older than [`RECHECK`]. A file that does not read gives no one but
    /// the owner anything ([`People::closed`]) and is never written over.
    fn current(&self, origin: &dyn Origin) -> Arc<People> {
        let mut cache = self.lock();
        if let Some(c) = cache.as_ref().filter(|c| c.checked.elapsed() < RECHECK) {
            return c.people.clone();
        }
        let stamp = stamp_of(&self.path);
        if let Some(c) = cache.as_mut().filter(|c| c.stamp == stamp) {
            c.checked = Instant::now();
            return c.people.clone();
        }
        let people = Arc::new(self.read(origin).unwrap_or_else(|e| {
            tracing::error!(
                "[people] {} does not read ({e}): no one but the owner is given anything until it does",
                self.path.display()
            );
            People::closed()
        }));
        let stamp = stamp_of(&self.path);
        *cache = Some(Cached {
            people: people.clone(),
            stamp,
            checked: Instant::now(),
        });
        people
    }

    /// The file's people; a file not there yet is made from `origin`, and
    /// only once it is written is the origin told ([`Origin::made`]).
    fn read(&self, origin: &dyn Origin) -> std::io::Result<People> {
        match std::fs::read_to_string(&self.path) {
            Ok(text) => serde_json::from_str(&text)
                .map(People::brought_up)
                .map_err(std::io::Error::other),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                // What the owner chose is known from the origin whether or
                // not the file can be written: a failed write keeps the
                // origin (it is not told `made`) and is tried again.
                let people = origin.first();
                match self.write(&people) {
                    Ok(()) => origin.made(),
                    Err(e) => tracing::warn!("[people] {} could not be written yet: {e}", self.path.display()),
                }
                Ok(people)
            }
            Err(e) => Err(e),
        }
    }

    fn write(&self, people: &People) -> std::io::Result<()> {
        let bytes = serde_json::to_vec_pretty(people).map_err(std::io::Error::other)?;
        crate::state_fs::devices::write_atomic(&self.path, &bytes)
    }

    /// Read-modify-write under the one lock, written atomically; an
    /// unreadable file is not written over.
    fn modify<R>(
        &self,
        origin: &dyn Origin,
        f: impl FnOnce(&mut People) -> R,
    ) -> std::io::Result<R> {
        let mut cache = self.lock();
        let mut people = self.read(origin)?;
        let result = f(&mut people);
        people.version = VERSION;
        self.write(&people)?;
        *cache = Some(Cached {
            stamp: stamp_of(&self.path),
            people: Arc::new(people),
            checked: Instant::now(),
        });
        Ok(result)
    }
}

static STORE: LazyLock<Store> =
    LazyLock::new(|| Store::at(crate::paths::linggen_home().join("people.json")));

/// Where the first file comes from.
trait Origin {
    /// The people a file not there yet starts with.
    fn first(&self) -> People;
    /// The file is written: what `first` read may be let go.
    fn made(&self) {}
}

/// The device rows, which held each person's level before levels were a
/// person's. Once the file is written the rows' field is cleared, so nothing
/// reads it again.
struct FromDevices;

impl Origin for FromDevices {
    fn first(&self) -> People {
        let devices = crate::state_fs::devices::load_devices();
        first_people(&devices, crate::server::person::mac_account().as_deref())
    }

    fn made(&self) {
        let _ = crate::state_fs::devices::modify_devices(|rows| {
            rows.iter_mut().for_each(|d| d.legacy_permission = None);
        });
    }
}

/// The household's settings as they are.
pub(crate) fn current() -> Arc<People> {
    STORE.current(&FromDevices)
}

/// Change the household's settings, written at once.
pub(crate) fn modify<R>(f: impl FnOnce(&mut People) -> R) -> std::io::Result<R> {
    STORE.modify(&FromDevices, f)
}

/// A person became another (a signed-out phone signed in; a phone paired
/// again as a new row): what was chosen for the phone's person goes to the
/// one it became ([`People::follow`]). The one place this is decided; the
/// sign-in (`rtc::peer::control`) and the pairing (`api::pair`) both ask it.
pub(crate) fn person_changed(before: &Person, after: &Person) {
    if let Err(e) = modify(|people| people.follow(before, after)) {
        tracing::warn!("[people] could not carry a phone's settings to its person: {e}");
    }
}

// ---- turns -------------------------------------------------------------

/// The person under the household policy at the typed door: not the owner
/// or a room consumer. An unnamed peer has no models and cannot run.
pub(crate) fn household_person(user_type: &str, user_id: Option<&str>) -> Option<Person> {
    if matches!(user_type, "owner" | "consumer") {
        return None;
    }
    Some(crate::server::person::asking(user_id)).filter(|person| !person.is_owner())
}

/// The household person a session is kept for, when it is one: whose
/// `user_id` the session was made under. A session of the owner's or one
/// no one made is not.
pub(crate) fn household_person_of_session(
    state: &crate::server::ServerState,
    session_id: &str,
) -> Option<Person> {
    let meta = state
        .manager
        .global_sessions
        .get_session_meta(session_id)
        .ok()
        .flatten()?;
    Some(Person::from_wire(meta.user_id.as_deref())).filter(Person::is_another)
}

/// A skill a person's apps list may hold: the names `may_use_app` is asked
/// about, and whether the skill has an app page (the People page shows
/// apps first, the rest under their own label).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Installed {
    pub name: String,
    pub app: bool,
}

/// Every installed skill, by name — the one list a turn's ceiling is built
/// from (`chat::handler`, as `installed` of `ceiling_of`) and the People page
/// offers (`GET /api/people`), so nothing a person's list can hold is
/// impossible to tick.
pub(crate) async fn installed(skills: &crate::extensions::skills::SkillLoader) -> Vec<Installed> {
    installed_from(skills.list_skills().await)
}

fn installed_from(skills: Vec<crate::engine::skill::Skill>) -> Vec<Installed> {
    let mut list: Vec<Installed> = skills
        .into_iter()
        .map(|s| Installed { app: s.app.is_some(), name: s.name })
        .collect();
    list.sort_by(|a, b| a.name.cmp(&b.name));
    list
}

/// Why `person`'s turn must not start now: the owner's models are not
/// shared with them, or the day's tokens are used (`state.token_usage`, the
/// store the room budgets use, keyed by the person as a room's consumer is).
pub(crate) async fn turn_refusal(
    state: &crate::server::ServerState,
    person: &Person,
) -> Option<Refusal> {
    turn_refusal_with(state, person, &current()).await
}

/// Check the budget against the same reading used to set the turn's ceiling.
pub(crate) async fn turn_refusal_with(
    state: &crate::server::ServerState,
    person: &Person,
    people: &People,
) -> Option<Refusal> {
    let used = state.token_usage.lock().await.used_by(&person.wire());
    people.refusal_for(person, used.max(0) as u64)
}

/// Count what `person`'s turn used on this Mac's models against their day.
pub(crate) async fn record_turn(state: &crate::server::ServerState, person: &Person, tokens: u64) {
    if !person.is_another() || tokens == 0 {
        return;
    }
    state
        .token_usage
        .lock()
        .await
        .record_person(&person.wire(), tokens as i64);
}

#[cfg(test)]
mod tests {
    /// A people file that is there and does not read gives no one but the
    /// owner anything, and is left as it is.
    #[test]
    fn a_file_that_does_not_read_gives_only_the_owner_anything() {
        struct Never;
        impl super::Origin for Never {
            fn first(&self) -> super::People {
                panic!("the file is there: it is never made again")
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("people.json");
        std::fs::write(&path, "{ not json").unwrap();
        let people = super::Store::at(path.clone()).current(&Never);
        let friend = super::Person::for_test(Some("u-friend"));
        assert_eq!(people.level_of(&friend), super::PermissionMode::Chat);
        assert!(!people.may_use_app(&friend, "music"));
        assert!(!people.may_run_model(&friend, "any-model"));
        assert_eq!(people.refusal_for(&friend, 0), Some(super::Refusal::NoModel));
        let owner = super::Person::test_owner();
        assert!(people.may_use_app(&owner, "music") && people.may_run_model(&owner, "any-model"));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{ not json", "never written over");
    }

    use super::*;
    use crate::server::person::stamp_of;
    use crate::state_fs::devices::{AccountRef, DeviceKind};

    fn friend() -> Person {
        Person::for_test(Some("u-friend"))
    }

    /// Apps that keep their data per account, declared for this test.
    fn per_account(names: &[&str]) -> Vec<String> {
        for name in names {
            crate::account::data::declare_for_test(name);
        }
        names.iter().map(|n| n.to_string()).collect()
    }

    fn settings(patch: serde_json::Value) -> serde_json::Map<String, serde_json::Value> {
        patch.as_object().cloned().unwrap()
    }

    /// A phone signed in to `account`, vouched for by the relay.
    fn row(id: &str, account: Option<&str>, level: Option<PermissionMode>) -> PairedDevice {
        PairedDevice {
            verified_account: account.map(str::to_string),
            id: id.into(),
            kind: Some(DeviceKind::Phone),
            account: account.map(|a| AccountRef {
                id: a.into(),
                email: None,
                name: None,
                at: None,
            }),
            legacy_permission: level,
            ..Default::default()
        }
    }

    /// Nobody having set anything: falls back to the `guest` preset (chat,
    /// `["lingjing", "dj"]`, Linggen Cloud's model).
    #[test]
    fn a_person_nobody_set_anything_for_falls_back_to_guest_preset() {
        let people = People::default();
        per_account(&["lingjing", "dj", "pa-music", "pa-cfo"]);
        let installed = vec![
            "lingjing".to_string(),
            "dj".to_string(),
            "pa-music".to_string(),
            "pa-cfo".to_string(),
            "home-only".to_string(),
        ];
        assert_eq!(people.role_id_of(&friend()), Some("guest"));
        assert_eq!(people.level_of(&friend()), PermissionMode::Chat);
        assert_eq!(
            people.ceiling_of(&friend(), &installed),
            Ceiling {
                skills: vec!["lingjing".to_string(), "dj".to_string()],
                models: vec![crate::provider::models::LINGGEN_CLOUD_MODEL_ID.to_string()]
            }
        );
        assert_eq!(people.refusal_for(&friend(), 0), None, "the guest preset starts on Linggen Cloud");
    }

    /// Settings are set by key and read back; a bad one changes nothing.
    #[test]
    fn a_person_is_set_by_key_and_a_bad_setting_changes_nothing() {
        let mut people = People::default();
        let ok = settings(serde_json::json!({
            "level": "edit", "apps": ["music", "music", " "], "models": ["deepseek-flash"], "daily_tokens": 200000
        }));
        people.set(&friend(), &ok).unwrap();
        let got = people.settings_of(&friend());
        assert_eq!(got.level, Some(PermissionMode::Edit));
        assert_eq!(got.apps, Some(vec!["music".to_string()]));
        assert_eq!(got.models, vec!["deepseek-flash".to_string()]);
        assert_eq!(got.daily_tokens, Some(200_000));
        let before = people.clone();
        for bad in [
            serde_json::json!({"level": "admin"}),
            serde_json::json!({"level": "read", "apps": "music"}),
            serde_json::json!({"models": [1]}),
            serde_json::json!({"daily_tokens": -1}),
            serde_json::json!({"colour": "red"}),
        ] {
            assert!(people.set(&friend(), &settings(bad)).is_err());
            assert_eq!(people, before, "a refused setting left a trace");
        }
        assert!(
            people.set(&Person::test_owner(), &ok).is_err(),
            "the owner has no row"
        );
        let all = settings(serde_json::json!({"apps": null, "daily_tokens": null}));
        people.set(&friend(), &all).unwrap();
        assert_eq!(people.settings_of(&friend()).apps, None);
        assert_eq!(people.settings_of(&friend()).daily_tokens, None);
    }

    /// An app is the person's when it is on their list and not the owner's
    /// alone; the owner has every one.
    #[test]
    fn an_app_is_asked_in_one_place_and_the_owner_keeps_theirs() {
        per_account(&["pa-music", "pa-cfo", "pa-dj"]);
        let mut people = People::default();
        people.keep_for_owner(vec!["pa-cfo".into()]);
        people
            .set(
                &friend(),
                &settings(serde_json::json!({"apps": ["pa-music", "pa-cfo"]})),
            )
            .unwrap();
        assert!(people.may_use_app(&friend(), "pa-music"));
        assert!(
            !people.may_use_app(&friend(), "pa-cfo"),
            "kept for the owner, though listed"
        );
        assert!(!people.may_use_app(&friend(), "pa-dj"), "not on their list");
        assert!(people.may_use_app(&Person::test_owner(), "pa-cfo"));
        let stranger = Person::for_test(Some("u-stranger"));
        assert!(
            !people.may_use_app(&stranger, "pa-dj"),
            "new member falls back to guest (only lingjing)"
        );
        assert!(!people.may_use_app(&stranger, "pa-cfo"));
        let all_apps = Person::for_test(Some("u-all-apps"));
        people
            .set(&all_apps, &settings(serde_json::json!({"apps": null})))
            .unwrap();
        assert!(
            people.may_use_app(&all_apps, "pa-dj"),
            "no list: every app of theirs but the owner's"
        );
        assert!(!people.may_use_app(&all_apps, "pa-cfo"));
        let installed = vec!["pa-music".to_string(), "pa-cfo".to_string(), "pa-dj".to_string()];
        assert_eq!(
            people.ceiling_of(&friend(), &installed).skills,
            vec!["pa-music".to_string()]
        );
    }

    /// Another account reaches an app only when the app keeps its data per
    /// account, whatever the owner chose; a signed-out phone reaches none;
    /// the owner at a Mac signed in to its home account reaches every app.
    #[test]
    fn an_app_is_another_accounts_only_when_it_keeps_its_data_per_account() {
        per_account(&["pa-diary"]);
        let mut people = People::default();
        people
            .set(&friend(), &settings(serde_json::json!({"apps": ["pa-diary", "home-only"]})))
            .unwrap();
        assert!(people.may_use_app(&friend(), "pa-diary"));
        assert!(!people.may_use_app(&friend(), "home-only"), "listed, but kept by the home account");
        let phone = Person::for_test(Some(&stamp_of("p1")));
        assert!(!people.may_use_app(&phone, "pa-diary"), "a signed-out phone carries no account");
        assert!(!people.may_use_app(&phone, "home-only"));
        let owner = Person::test_owner();
        assert!(people.may_use_app(&owner, "pa-diary") && people.may_use_app(&owner, "home-only"));
    }

    /// The turn's refusal: no model shared, then the day's tokens.
    #[test]
    fn a_turn_is_refused_with_no_model_and_over_the_limit() {
        let mut people = People::default();
        people
            .set(&friend(), &settings(serde_json::json!({"models": []})))
            .unwrap();
        assert_eq!(people.refusal_for(&friend(), 0), Some(Refusal::NoModel));
        people
            .set(
                &friend(),
                &settings(serde_json::json!({"models": ["m"], "daily_tokens": 100})),
            )
            .unwrap();
        assert_eq!(people.refusal_for(&friend(), 99), None);
        assert_eq!(people.refusal_for(&friend(), 100), Some(Refusal::OverLimit));
        assert_eq!(
            people.refusal_for(&Person::test_owner(), u64::MAX),
            None,
            "the owner is never limited"
        );
        assert_eq!(Refusal::NoModel.status(), "no_model");
        assert_eq!(Refusal::OverLimit.status(), "over_limit");
    }

    /// The first file: a person's level is the lowest any of their rows
    /// held, a row with none holding read; a signed-out phone is its own
    /// person; the owner's rows and rows nobody set are not in it.
    #[test]
    fn the_first_file_gives_a_person_the_lowest_level_their_rows_held() {
        use PermissionMode::{Chat, Edit};
        let mac = Some("u-owner");
        let rows = vec![
            row("a", Some("u-friend"), Some(Edit)),
            row("b", Some("u-friend"), Some(Chat)),
            row("c", Some("u-pal"), Some(Edit)),
            row("d", Some("u-pal"), None),
            row("e", None, Some(Edit)),
            row("f", Some("u-other"), None),
            PairedDevice {
                kind: Some(DeviceKind::Machine),
                ..row("g", None, Some(Chat))
            },
        ];
        let people = first_people(&rows, mac);
        let level = |p: Person| people.settings_of(&p).level;
        assert_eq!(level(Person::for_test(Some("u-friend"))), Some(Chat));
        assert_eq!(
            level(Person::for_test(Some("u-pal"))),
            Some(PermissionMode::Read),
            "one row unset: read"
        );
        assert_eq!(level(Person::for_test(Some(&stamp_of("e")))), Some(Edit));
        assert_eq!(
            level(Person::for_test(Some("u-other"))),
            Some(Chat),
            "unset person falls back to guest preset"
        );
        assert_eq!(
            people.role_id_of(&Person::for_test(Some("u-other"))),
            Some("guest")
        );
        assert_eq!(
            people.people.len(),
            3,
            "the owner's row and unset rows are not kept"
        );
    }

    /// Rows from before levels belonged to a person, of one account the
    /// relay has not vouched for yet: the account gets the lowest level any
    /// of them held, never the higher of two; each phone is its device, at
    /// guest fallback (chat), until the relay vouches for the account.
    #[test]
    fn rows_not_yet_vouched_for_give_their_account_the_lowest_level() {
        use PermissionMode::{Chat, Edit};
        let mac = Some("u-owner");
        let unvouched = |id: &str, level| PairedDevice {
            verified_account: None,
            ..row(id, Some("u-friend"), Some(level))
        };
        let rows = vec![unvouched("a", Edit), unvouched("b", Chat)];
        let people = first_people(&rows, mac);
        assert_eq!(people.settings_of(&friend()).level, Some(Chat));
        assert_eq!(people.role_id_of(&friend()), None, "legacy row kept");
        assert_eq!(
            people.role_id_of(&Person::for_test(Some(&stamp_of("a")))),
            Some("guest")
        );
        for r in &rows {
            let person = crate::server::person::of_device(r, mac);
            assert_eq!(people.level_of(&person), PermissionMode::Chat, "its device, at guest");
        }
        // The first one vouched for stands at the account's level, not its own.
        let vouched = PairedDevice { verified_account: Some("u-friend".into()), ..rows[0].clone() };
        let after = crate::server::person::of_device(&vouched, mac);
        assert_eq!(people.level_of(&after), Chat);
    }

    /// A claim of an account is that account only once the relay vouched
    /// for it: until then the phone is its device, and what was chosen for
    /// the device moves to the account, once, when the vouching lands. An
    /// account no longer vouched for leaves the phone its device again, and
    /// the account keeps its own.
    #[test]
    fn a_phones_settings_reach_its_account_when_the_relay_vouches_for_it() {
        let mac = Some("u-owner");
        let level = |l: &str| settings(serde_json::json!({"level": l}));
        let mut d = PairedDevice {
            verified_account: None,
            ..row("p1", Some("u-friend"), None)
        };
        let unvouched = crate::server::person::of_device(&d, mac);
        assert_eq!(unvouched, Person::for_test(Some(&stamp_of("p1"))));
        let mut people = People::default();
        people.set(&unvouched, &level("edit")).unwrap();
        d.verified_account = Some("u-friend".into());
        let vouched = crate::server::person::of_device(&d, mac);
        assert_eq!(vouched, friend());
        assert_eq!(people.follow(&unvouched, &vouched), Some(Arrival::Moved));
        assert_eq!(people.settings_of(&friend()).level, Some(PermissionMode::Edit));
        assert_eq!(people.follow(&vouched, &vouched), None, "once");
        d.verified_account = None;
        let again = crate::server::person::of_device(&d, mac);
        assert_eq!(again, unvouched);
        assert_eq!(people.follow(&vouched, &again), None);
        assert_eq!(people.settings_of(&friend()).level, Some(PermissionMode::Edit), "the account keeps its own");
        assert_eq!(people.role_id_of(&again), Some("guest"));
        assert_eq!(people.level_of(&again), PermissionMode::Chat);
    }

    /// A phone that signs in: its settings become the account's when the
    /// account has none; the account's stand when it has; both said.
    #[test]
    fn a_phone_signing_in_keeps_what_the_owner_chose_or_the_accounts_own() {
        let phone = Person::for_test(Some(&stamp_of("p1")));
        let level = |l: &str| settings(serde_json::json!({"level": l}));
        // The account has none: the phone's become its own.
        let mut people = People::default();
        people.set(&phone, &level("edit")).unwrap();
        assert_eq!(people.carry(&phone.wire(), &friend()), Some(Arrival::Moved));
        assert_eq!(
            people.settings_of(&friend()).level,
            Some(PermissionMode::Edit)
        );
        assert_eq!(people.settings_of(&friend()).arrival, Some(Arrival::Moved));
        assert!(!people.people.contains_key(&phone.wire()), "the phone's are gone");
        assert_eq!(people.role_id_of(&phone), Some("guest"));
        // The account has its own: they stand, the phone's are dropped.
        let mut people = People::default();
        people.set(&phone, &level("edit")).unwrap();
        people.set(&friend(), &level("chat")).unwrap();
        assert_eq!(people.carry(&phone.wire(), &friend()), Some(Arrival::Kept));
        assert_eq!(
            people.settings_of(&friend()).level,
            Some(PermissionMode::Chat)
        );
        assert_eq!(people.settings_of(&friend()).arrival, Some(Arrival::Kept));
        assert!(!people.people.contains_key(&phone.wire()));
        // Nothing was chosen for the phone: nothing to say.
        assert_eq!(People::default().carry(&phone.wire(), &friend()), None);
        // A phone that claims the Mac's own account, not verified, is still
        // its device: nothing moves, and nothing is put under the owner's id.
        let mut people = People::default();
        people.set(&phone, &level("edit")).unwrap();
        assert_eq!(people.follow(&phone, &phone), None);
        assert_eq!(people.settings_of(&phone).level, Some(PermissionMode::Edit));
        // An account that signs out and in again, or into another, keeps its own.
        people.set(&friend(), &level("chat")).unwrap();
        assert_eq!(
            people.follow(&friend(), &Person::for_test(Some("u-pal"))),
            None
        );
        assert_eq!(
            people.settings_of(&friend()).level,
            Some(PermissionMode::Chat)
        );
        // A phone that became the owner's has no settings.
        assert_eq!(people.follow(&phone, &Person::test_owner()), None);
        assert!(!people.people.contains_key(&phone.wire()));
    }

    /// A phone paired again is a new row of the same device: its settings
    /// go to its new stamp. A phone that became the owner's has no row.
    #[test]
    fn a_phone_paired_again_keeps_its_settings_and_a_phone_that_became_the_owner_has_none() {
        let old = Person::for_test(Some(&stamp_of("p1")));
        let new = Person::for_test(Some(&stamp_of("p2")));
        let mut people = People::default();
        people
            .set(&old, &settings(serde_json::json!({"level": "edit"})))
            .unwrap();
        assert_eq!(people.carry(&old.wire(), &new), None);
        assert_eq!(people.settings_of(&new).level, Some(PermissionMode::Edit));
        assert!(!people.people.contains_key(&old.wire()));
        assert_eq!(people.carry(&new.wire(), &Person::test_owner()), None);
        assert_eq!(people.people.len(), 0, "the owner has no row");
    }

    /// A file's origin for a test: the rows it is given, and whether the
    /// rows were let go once it was written.
    struct Rows(Vec<PairedDevice>, std::cell::Cell<bool>);

    impl Origin for Rows {
        fn first(&self) -> People {
            first_people(&self.0, Some("u-owner"))
        }
        fn made(&self) {
            self.1.set(true);
        }
    }

    struct Nothing;

    impl Origin for Nothing {
        fn first(&self) -> People {
            People::default()
        }
    }

    /// The file is made from the rows when it is not there, written before
    /// the rows are let go, and read back; a file that does not read is not
    /// written over.
    #[test]
    fn the_file_is_made_once_kept_and_never_written_over_unread() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("people.json");
        let store = Store::at(path.clone());
        let rows = Rows(
            vec![row("a", Some("u-friend"), Some(PermissionMode::Chat))],
            Default::default(),
        );
        let people = store.current(&rows);
        assert_eq!(people.level_of(&friend()), PermissionMode::Chat);
        assert!(
            path.exists() && rows.1.get(),
            "written, then the rows let go"
        );
        store
            .modify(&Nothing, |p| {
                p.set(&friend(), &settings(serde_json::json!({"level": "edit"})))
            })
            .unwrap()
            .unwrap();
        let again = Store::at(path.clone()).current(&Nothing);
        assert_eq!(
            again.level_of(&friend()),
            PermissionMode::Edit,
            "the first file was made once"
        );
        std::fs::write(&path, "{ not json").unwrap();
        let broken = Store::at(path.clone());
        assert_eq!(
            broken.current(&Nothing).level_of(&friend()),
            PermissionMode::Chat,
            "what the owner chose cannot be read: nothing is given"
        );
        assert!(broken.modify(&Nothing, |_| ()).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{ not json");
        // A file that cannot be written leaves the rows as they are.
        std::fs::write(dir.path().join("x"), "a file, not a folder").unwrap();
        let unwritable = Store::at(dir.path().join("x").join("people.json"));
        let kept = Rows(
            vec![row("a", Some("u-friend"), Some(PermissionMode::Chat))],
            Default::default(),
        );
        let unwritten = unwritable.current(&kept);
        assert!(
            !kept.1.get(),
            "the rows were let go before the file was written"
        );
        assert_eq!(
            unwritten.level_of(&friend()),
            PermissionMode::Chat,
            "what the rows held stands while the file cannot be written"
        );
    }

    /// What the People page offers is what a turn's ceiling is built from:
    /// the same names, in the same function, apps flagged.
    #[test]
    fn the_names_offered_are_the_names_the_ceiling_is_given() {
        let skill = |name: &str, app: bool| {
            let extra = if app { "app:\n  launcher: web\n  entry: index.html\n" } else { "" };
            crate::extensions::skills::parse_skill_text(
                &format!("---\nname: {name}\ndescription: d\n{extra}---\nb\n"),
                crate::engine::skill::SkillSource::Global,
            )
            .unwrap()
        };
        per_account(&["pa-notes", "pa-dice"]);
        let list = super::installed_from(vec![skill("pa-notes", false), skill("pa-dice", true)]);
        assert_eq!(
            list,
            vec![
                super::Installed { name: "pa-dice".into(), app: true },
                super::Installed { name: "pa-notes".into(), app: false },
            ]
        );
        let names: Vec<String> = list.iter().map(|s| s.name.clone()).collect();
        let mut people = People::default();
        people
            .set(&friend(), &settings(serde_json::json!({"apps": null})))
            .unwrap();
        let given = people.ceiling_of(&friend(), &names);
        assert_eq!(given.skills, names, "a person with apps: null is offered, and may use, each one of theirs");
    }

    #[test]
    fn presets_have_expected_defaults_and_json_shape() {
        let people = People::default();
        let roles = people.roles();
        assert_eq!(roles.len(), 2);
        assert_eq!(
            serde_json::to_value(roles).unwrap(),
            serde_json::json!([
                {
                    "id": "guest",
                    "name": "Guest",
                    "level": "chat",
                    "apps": ["lingjing", "dj"],
                    "models": ["qwen3.8-flash"],
                    "daily_tokens": null,
                    "default_mode": "ask",
                    "maximum_mode": "ask"
                },
                {
                    "id": "family",
                    "name": "Family",
                    "level": "chat",
                    "apps": [],
                    "models": ["qwen3.8-flash"],
                    "daily_tokens": null,
                    "default_mode": "auto",
                    "maximum_mode": "auto"
                }
            ])
        );
    }

    #[test]
    fn role_crud_assignment_enforcement_and_never_authorize_by_name() {
        per_account(&["lingjing", "pa-music", "pa-cfo"]);
        let mut people = People::default();
        people.keep_for_owner(vec!["pa-cfo".into()]);

        // Create a role with id: ""
        let created = people
            .save_role(Role {
                id: String::new(),
                name: "  Trusted  ".into(),
                level: PermissionMode::Edit,
                apps: Some(vec!["pa-music".into(), "pa-cfo".into(), "pa-music".into(), " ".into()]),
                models: vec!["deepseek-flash".into(), "deepseek-flash".into()],
                daily_tokens: Some(1000),
                default_mode: RoleMode::Ask,
                maximum_mode: RoleMode::Auto,
            })
            .unwrap();
        assert!(!created.id.is_empty());
        assert_eq!(created.name, "Trusted");
        assert_eq!(created.apps, Some(vec!["pa-music".into(), "pa-cfo".into()]));
        assert_eq!(created.models, vec!["deepseek-flash".to_string()]);

        // Assign to friend; verify all enforcement paths resolve via settings_of.
        people
            .set(&friend(), &settings(serde_json::json!({"role_id": created.id})))
            .unwrap();
        assert_eq!(people.role_id_of(&friend()), Some(created.id.as_str()));
        assert_eq!(people.level_of(&friend()), PermissionMode::Edit);
        assert!(people.may_use_app(&friend(), "pa-music"));
        assert!(!people.may_use_app(&friend(), "pa-cfo"), "owner mine_only still wins");
        assert!(!people.may_use_app(&friend(), "lingjing"));
        assert!(people.may_run_model(&friend(), "deepseek-flash"));
        assert_eq!(people.settings_of(&friend()).daily_tokens, Some(1000));
        assert_eq!(people.refusal_for(&friend(), 999), None);
        assert_eq!(people.refusal_for(&friend(), 1000), Some(Refusal::OverLimit));

        // Update the assigned role (including renaming to "Admin"):
        // authorization follows fields, never name.
        let renamed = people
            .save_role(Role {
                id: created.id.clone(),
                name: "Admin".into(),
                level: PermissionMode::Read,
                apps: Some(vec!["lingjing".into()]),
                models: vec![],
                daily_tokens: None,
                default_mode: RoleMode::Ask,
                maximum_mode: RoleMode::Ask,
            })
            .unwrap();
        assert_eq!(renamed.name, "Admin");
        assert_eq!(people.level_of(&friend()), PermissionMode::Read);
        assert!(people.may_use_app(&friend(), "lingjing"));
        assert!(!people.may_use_app(&friend(), "pa-music"));
        assert_eq!(people.refusal_for(&friend(), 0), Some(Refusal::NoModel));

        // Edit preset `guest` (rename & grant read): new members follow `guest`'s fields.
        people
            .save_role(Role {
                id: "guest".into(),
                name: "Visitor".into(),
                level: PermissionMode::Read,
                apps: Some(vec!["pa-music".into()]),
                models: vec![],
                daily_tokens: None,
                default_mode: RoleMode::Ask,
                maximum_mode: RoleMode::Auto,
            })
            .unwrap();
        let newcomer = Person::for_test(Some("u-newcomer"));
        assert_eq!(people.role_id_of(&newcomer), Some("guest"));
        assert_eq!(people.level_of(&newcomer), PermissionMode::Read);
        assert!(people.may_use_app(&newcomer, "pa-music"));
        assert!(!people.may_use_app(&newcomer, "lingjing"));

        // Deleting an assigned role is rejected and leaves state intact.
        let before = people.clone();
        assert!(people.delete_role(&created.id).is_err());
        assert_eq!(people, before);

        // Reassign friend to `family`, then delete the custom role.
        people
            .set(&friend(), &settings(serde_json::json!({"role_id": "family"})))
            .unwrap();
        assert_eq!(people.role_id_of(&friend()), Some("family"));
        assert_eq!(people.level_of(&friend()), PermissionMode::Chat);
        assert!(!people.may_use_app(&friend(), "lingjing"));
        assert!(people.set(&friend(), &settings(serde_json::json!({"level":"edit"}))).is_err());
        assert_eq!(people.role_id_of(&friend()), Some("family"));
        people.delete_role(&created.id).unwrap();
        assert!(!people.roles().iter().any(|r| r.id == created.id));
    }

    #[test]
    fn role_validation_rejects_bad_inputs_without_mutating() {
        let mut people = People::default();
        let before = people.clone();

        for bad_role in [
            Role {
                id: String::new(),
                name: "   ".into(),
                level: PermissionMode::Chat,
                apps: Some(vec![]),
                models: vec![],
                daily_tokens: None,
                default_mode: RoleMode::Ask,
                maximum_mode: RoleMode::Ask,
            },
            Role {
                id: String::new(),
                name: "Boss".into(),
                level: PermissionMode::Admin,
                apps: None,
                models: vec![],
                daily_tokens: None,
                default_mode: RoleMode::Ask,
                maximum_mode: RoleMode::Ask,
            },
            Role {
                id: String::new(),
                name: "Inverted".into(),
                level: PermissionMode::Chat,
                apps: None,
                models: vec![],
                daily_tokens: None,
                default_mode: RoleMode::Auto,
                maximum_mode: RoleMode::Ask,
            },
            Role {
                id: "nonexistent".into(),
                name: "Ghost".into(),
                level: PermissionMode::Chat,
                apps: None,
                models: vec![],
                daily_tokens: None,
                default_mode: RoleMode::Ask,
                maximum_mode: RoleMode::Ask,
            },
            Role {
                id: "  ".into(),
                name: "BlankId".into(),
                level: PermissionMode::Chat,
                apps: None,
                models: vec![],
                daily_tokens: None,
                default_mode: RoleMode::Ask,
                maximum_mode: RoleMode::Ask,
            },
        ] {
            assert!(people.save_role(bad_role).is_err());
            assert_eq!(people, before);
        }

        for bad_delete in ["", "   ", "missing"] {
            assert!(people.delete_role(bad_delete).is_err());
            assert_eq!(people, before);
        }

        for bad_assign in [
            serde_json::json!({"role_id": ""}),
            serde_json::json!({"role_id": "missing"}),
            serde_json::json!({"role_id": null}),
            serde_json::json!({"role_id": 42}),
            serde_json::json!({"role_id": "family", "level": "edit"}),
            serde_json::json!({"role_id": "family", "apps": ["lingjing"]}),
            serde_json::json!({"role_id": "family", "unknown": true}),
        ] {
            assert!(people.set(&friend(), &settings(bad_assign)).is_err());
            assert_eq!(people, before);
        }

        assert!(
            people
                .set(&Person::test_owner(), &settings(serde_json::json!({"role_id": "family"})))
                .is_err()
        );
        assert_eq!(people, before);
    }

    #[test]
    fn fail_closed_on_dangling_role_deleted_guest_and_hand_edited_admin() {
        per_account(&["lingjing", "pa-music"]);

        // Dangling role_id in people.json fails closed.
        let dangling_json = r#"{
            "version": 2,
            "owner": { "mine_only": [] },
            "roles": [],
            "people": {
                "u-friend": { "role_id": "deleted-role" }
            }
        }"#;
        let people: People = serde_json::from_str(dangling_json).unwrap();
        assert_eq!(people.role_id_of(&friend()), Some("deleted-role"));
        assert_eq!(people.level_of(&friend()), PermissionMode::Chat);
        assert!(!people.may_use_app(&friend(), "lingjing"));
        assert!(!people.may_use_app(&friend(), "pa-music"));
        assert_eq!(people.refusal_for(&friend(), 0), Some(Refusal::NoModel));

        // New member when `guest` preset was deleted fails closed.
        let newcomer = Person::for_test(Some("u-new"));
        assert_eq!(people.role_id_of(&newcomer), None);
        assert_eq!(people.level_of(&newcomer), PermissionMode::Chat);
        assert!(!people.may_use_app(&newcomer, "lingjing"));
        assert_eq!(people.refusal_for(&newcomer, 0), Some(Refusal::NoModel));

        // Hand-edited role with `level: "admin"` is capped to MOST_FOR_ANOTHER (Edit).
        let admin_json = r#"{
            "version": 2,
            "owner": { "mine_only": [] },
            "roles": [{
                "id": "rogue",
                "name": "Rogue",
                "level": "admin",
                "apps": ["lingjing"],
                "models": [],
                "daily_tokens": null,
                "default_mode": "auto",
                "maximum_mode": "auto"
            }],
            "people": {
                "u-friend": { "role_id": "rogue" }
            }
        }"#;
        let rogue: People = serde_json::from_str(admin_json).unwrap();
        assert_eq!(rogue.level_of(&friend()), PermissionMode::Edit);
    }

    #[test]
    fn legacy_v1_file_preserves_explicit_settings_and_seeds_presets_without_widening() {
        per_account(&["lingjing", "pa-music", "pa-cfo"]);
        let v1_json = r#"{
            "version": 1,
            "owner": { "mine_only": ["pa-cfo"] },
            "people": {
                "u-legacy": {
                    "level": "edit",
                    "apps": ["pa-music"],
                    "models": ["deepseek-flash"],
                    "daily_tokens": 50000
                },
                "u-chat-only": {
                    "level": "chat"
                }
            }
        }"#;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("people.json");
        std::fs::write(&path, v1_json).unwrap();
        let store = Store::at(path.clone());
        let loaded = store.current(&Nothing);

        // Presets seeded
        assert_eq!(loaded.roles().len(), 2);
        assert_eq!(loaded.roles()[0].id, "guest");
        assert_eq!(loaded.roles()[1].id, "family");

        // Explicit legacy settings preserved with role_id: None
        let legacy = Person::for_test(Some("u-legacy"));
        assert_eq!(loaded.role_id_of(&legacy), None);
        assert_eq!(loaded.level_of(&legacy), PermissionMode::Edit);
        assert!(loaded.may_use_app(&legacy, "pa-music"));
        assert!(!loaded.may_use_app(&legacy, "lingjing"));
        assert!(!loaded.may_use_app(&legacy, "pa-cfo"));
        assert!(loaded.may_run_model(&legacy, "deepseek-flash"));
        assert_eq!(loaded.settings_of(&legacy).daily_tokens, Some(50_000));

        let chat_only = Person::for_test(Some("u-chat-only"));
        assert_eq!(loaded.role_id_of(&chat_only), None);
        assert_eq!(loaded.level_of(&chat_only), PermissionMode::Chat);
        assert!(loaded.may_use_app(&chat_only, "pa-music"));
        assert!(!loaded.may_use_app(&chat_only, "pa-cfo"));
        assert_eq!(loaded.refusal_for(&chat_only, 0), Some(Refusal::NoModel));

        // New member not in v1 file falls back to guest (no widening).
        let newcomer = Person::for_test(Some("u-new"));
        assert_eq!(loaded.role_id_of(&newcomer), Some("guest"));
        assert_eq!(loaded.level_of(&newcomer), PermissionMode::Chat);
        assert!(loaded.may_use_app(&newcomer, "lingjing"));
        assert!(!loaded.may_use_app(&newcomer, "pa-music"));
    }

    /// A file kept while the Guest had Lingjing alone: a Guest nobody edited
    /// has DJ now, once — taken away after, it stays away; an edited one is
    /// left as it is.
    #[test]
    fn an_unedited_guest_gains_dj_once_and_an_edited_one_is_left_alone() {
        per_account(&["lingjing", "dj"]);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("people.json");
        let mut guest = roles::default_roles()[0].clone();
        guest.apps = Some(vec!["lingjing".into()]);
        let kept = |guest: &Role| {
            let file = serde_json::json!({"version": 2, "owner": {"mine_only": []}, "roles": [guest], "people": {}});
            std::fs::write(&path, file.to_string()).unwrap();
            Store::at(path.clone())
        };
        let has_dj = |store: &Store| store.current(&Nothing).may_use_app(&friend(), "dj");

        let store = kept(&guest);
        assert!(has_dj(&store));
        let without = guest.clone();
        store.modify(&Nothing, |p| p.save_role(without).unwrap()).unwrap();
        assert!(!has_dj(&Store::at(path.clone())), "the owner took it away: once is once");

        for edited in [
            Role { apps: Some(vec![]), ..guest.clone() },
            Role { apps: Some(vec!["lingjing".into(), "cfo".into()]), ..guest.clone() },
            Role { name: "Visitors".into(), ..guest.clone() },
        ] {
            let store = kept(&edited);
            assert!(!has_dj(&store), "{edited:?}");
            assert_eq!(store.current(&Nothing).roles()[0], edited);
        }
    }

    #[test]
    fn roles_and_assignments_persist_and_deleted_presets_stay_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("people.json");
        let store = Store::at(path.clone());

        let created_id = store
            .modify(&Nothing, |p| {
                let role = p
                    .save_role(Role {
                        id: String::new(),
                        name: "Kid".into(),
                        level: PermissionMode::Chat,
                        apps: Some(vec!["lingjing".into()]),
                        models: vec!["deepseek-flash".into()],
                        daily_tokens: Some(10_000),
                        default_mode: RoleMode::Ask,
                        maximum_mode: RoleMode::Ask,
                    })
                    .unwrap();
                p.set(&friend(), &settings(serde_json::json!({"role_id": role.id})))
                    .unwrap();
                assert!(p.delete_role("guest").is_err());
                p.delete_role("family").unwrap();
                role.id
            })
            .unwrap();

        let reloaded = Store::at(path).current(&Nothing);
        assert_eq!(reloaded.role_id_of(&friend()), Some(created_id.as_str()));
        assert_eq!(reloaded.settings_of(&friend()).daily_tokens, Some(10_000));
        assert!(reloaded.may_run_model(&friend(), "deepseek-flash"));
        assert!(
            !reloaded.roles().iter().any(|r| r.id == "family"),
            "deleted preset is not re-seeded on reload"
        );
        // The fallback remains available after reload.
        let newcomer = Person::for_test(Some("u-new"));
        assert_eq!(reloaded.role_id_of(&newcomer), Some("guest"));
        assert_eq!(reloaded.level_of(&newcomer), PermissionMode::Chat);
        assert_eq!(reloaded.settings_of(&newcomer).apps, Some(vec!["lingjing".into(), "dj".into()]));
    }

    #[test]
    fn account_transfers_preserve_role_assignments_and_arrival_clear_keeps_role() {
        let phone = Person::for_test(Some(&stamp_of("p1")));
        let phone2 = Person::for_test(Some(&stamp_of("p2")));

        // Signed-out phone assigned `family` -> signs into new account -> Moved
        let mut people = People::default();
        people
            .set(&phone, &settings(serde_json::json!({"role_id": "family"})))
            .unwrap();
        assert_eq!(people.follow(&phone, &friend()), Some(Arrival::Moved));
        assert_eq!(people.role_id_of(&friend()), Some("family"));
        assert_eq!(people.settings_of(&friend()).arrival, Some(Arrival::Moved));
        assert!(!people.people.contains_key(&phone.wire()));

        // Clearing arrival alone keeps `role_id` intact.
        people
            .set(&friend(), &settings(serde_json::json!({"arrival": null})))
            .unwrap();
        assert_eq!(people.role_id_of(&friend()), Some("family"));
        assert_eq!(people.settings_of(&friend()).arrival, None);

        // Phone with `guest` signs into account that already has `family` -> Kept
        people
            .set(&phone, &settings(serde_json::json!({"role_id": "guest"})))
            .unwrap();
        assert_eq!(people.follow(&phone, &friend()), Some(Arrival::Kept));
        assert_eq!(people.role_id_of(&friend()), Some("family"));
        assert_eq!(people.settings_of(&friend()).arrival, Some(Arrival::Kept));

        // Phone re-paired -> role follows to new stamp
        people
            .set(&phone, &settings(serde_json::json!({"role_id": "family"})))
            .unwrap();
        assert_eq!(people.follow(&phone, &phone2), None);
        assert_eq!(people.role_id_of(&phone2), Some("family"));
        assert!(!people.people.contains_key(&phone.wire()));

        // Phone becomes owner -> removed, owner has no row
        assert_eq!(people.follow(&phone2, &Person::test_owner()), None);
        assert!(!people.people.contains_key(&phone2.wire()));
    }

    /// Each file's count of `pattern` in its code (its tests left out), this
    /// file aside, against `listed`: a place that asks without being listed,
    /// or a listed one that no longer asks, fails. (The same walk as
    /// `person::who`'s lock, for what is decided here.)
    fn only_here_and(pattern: &str, listed: &[(&str, usize, &str)]) {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut files = Vec::new();
        for dir in ["src", "crates/linggen-engine/src"] {
            crate::server::lock_scan::rust_files(&root.join(dir), &mut files);
        }
        for file in files {
            let rel = file
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .to_string();
            if rel == "src/server/people.rs" {
                continue;
            }
            let text = std::fs::read_to_string(&file).unwrap();
            let code = crate::server::lock_scan::without_tests(&text);
            let want = listed.iter().find(|(f, _, _)| *f == rel).map_or(0, |e| e.1);
            assert_eq!(
                code.matches(pattern).count(),
                want,
                "{rel}: `{pattern}`: ask here, or look at it and list it"
            );
        }
    }

    /// The people file has one reader and writer, the level a row once held
    /// one reader, and each way into an app and each list of apps or models a
    /// person is shown asks `may_use_app` / `may_run_model` — a new one that
    /// does not is not listed, and fails here.
    #[test]
    fn the_people_file_is_read_and_written_here_alone_and_each_way_in_asks_here() {
        only_here_and(
            concat!("people", ".json"),
            &[
                (
                    "crates/linggen-engine/src/engine/permission/sensitive.rs",
                    1,
                    "named, not read: an agent's write to it is refused",
                ),
                ("crates/linggen-engine/src/engine/permission/write_guard_tests.rs", 1, "the refusal's test"),
            ],
        );
        only_here_and(
            "legacy_permission",
            &[(
                "crates/linggen-engine/src/state_fs/devices/mod.rs",
                2,
                "the field, and a new row's none",
            )],
        );
        only_here_and(
            ".may_use_app(",
            &[
                (
                    "src/server/person.rs",
                    1,
                    "the seam: every request that names an app (`judge_app`)",
                ),
                ("src/server/api/skills.rs", 1, "GET /api/skills"),
                ("src/server/people/share.rs", 1, "what the owner shares of an app (`shared_reach`)"),
                ("src/server/rtc/page_state.rs", 1, "the page state's apps"),
                ("src/server/mac_tools.rs", 1, "the phone's tool catalog"),
                ("src/server/mcp/app.rs", 1, "the MCP door's app tool, for the owner at this Mac"),
            ],
        );
        only_here_and(
            ".may_run_model(",
            &[("src/server/model_list.rs", 1, "the shared HTTP and pushed model list")],
        );
        only_here_and(
            "people::installed(",
            &[
                ("src/server/api/people.rs", 1, "GET /api/people"),
                ("src/server/chat/policy.rs", 1, "the shared ceiling for a person's turn"),
            ],
        );
        only_here_and(
            "commit_device(",
            &[
                (
                    "crates/linggen-engine/src/state_fs/devices/mod.rs",
                    1,
                    "its own definition",
                ),
                (
                    "src/server/api/pair/mod.rs",
                    1,
                    "`commit_paired`, which both pairings call",
                ),
            ],
        );
    }
}
