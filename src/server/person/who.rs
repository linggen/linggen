//! Who a person is: the owner, another account, a device that named no
//! account, or no one. Made only in `server::person`, which resolves people;
//! anywhere else a person is had from a resolved standing, the owner
//! (`person::owner`), or read back from the string a session, a memory row,
//! a URL or an event keeps ([`Person::from_wire`]).
//!
//! The strings stay what they were before this type: the owner is this
//! Mac's account id (`__local__` while it is signed out, and none or an empty
//! one reads as the owner too); another account is its id; a device that
//! named no account is `device:<id>`; no one is `__paired__` (and
//! `__pairing__`, a peer mid-pairing, reads as no one too). Only this file
//! turns a person into those strings and back, and only this file reads this
//! Mac's account to say who the owner is ([`mac_account`]).

use crate::account::data::{DataAccount, Store, StoreRoot};

/// The id the owner goes by while this Mac is signed out.
const LOCAL: &str = "__local__";
/// A peer that has not said which device it is.
const NO_ONE: &str = "__paired__";
/// A peer that has scanned the QR and is not paired yet: no one as well.
const PAIRING: &str = "__pairing__";
/// What a device that named no account is kept under, before its id.
const DEVICE: &str = "device:";

/// Who a request, a session, a day or a memory row is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Person(Kind);

#[derive(Debug, Clone, PartialEq, Eq)]
enum Kind {
    /// This Mac's owner: this machine, an approved machine, the owner's own
    /// phone.
    Owner,
    /// Another person, by their account's id.
    Account(String),
    /// A device that named no account (a phone signed out, or one claiming
    /// this Mac's account unverified), by its device id.
    Device(String),
    /// A peer that has not said which device it is.
    NoOne,
}

/// This Mac's account id, as its account file keeps it: the one read of the
/// account that says who the owner is (`account::data::this_mac`, which also
/// says whose data this Mac's own use carries).
pub(crate) fn mac_account() -> Option<String> {
    match crate::account::data::this_mac() {
        DataAccount::Account(id) => Some(id),
        DataAccount::Local => None,
    }
}

/// The current account and the local owner stamp accepted by a memory
/// scan. Resolve them on this machine even when no server is running.
pub(crate) fn scan_owner_ids() -> anyhow::Result<(Option<String>, &'static str)> {
    let account = crate::account::read_local_account()?.and_then(|a| a.user_id);
    Ok((account.filter(|id| !id.is_empty()), LOCAL))
}

impl Person {
    pub(super) fn owner() -> Self {
        Person(Kind::Owner)
    }

    pub(super) fn no_one() -> Self {
        Person(Kind::NoOne)
    }

    pub(super) fn device(device_id: &str) -> Self {
        Person(Kind::Device(device_id.to_string()))
    }

    pub(super) fn account(id: &str) -> Self {
        Person(Kind::Account(id.to_string()))
    }

    /// The person a kept string names (a session's `user_id`, a request's,
    /// a stage's), with this Mac's account as it is now.
    pub(crate) fn from_wire(id: Option<&str>) -> Self {
        Self::from_wire_with(id, mac_account().as_deref())
    }

    /// [`Self::from_wire`] with this Mac's account `mac`: none, an empty id,
    /// [`LOCAL`] and `mac` are the owner; [`NO_ONE`] and [`PAIRING`] no one;
    /// `device:<id>` that device; any other id that account.
    pub(super) fn from_wire_with(id: Option<&str>, mac: Option<&str>) -> Self {
        let Some(id) = id.map(str::trim).filter(|id| !id.is_empty()) else {
            return Self::owner();
        };
        if id == LOCAL || mac == Some(id) {
            return Self::owner();
        }
        if id == NO_ONE || id == PAIRING {
            return Self::no_one();
        }
        match id.strip_prefix(DEVICE) {
            Some(device) => Self::device(device),
            None => Self::account(id),
        }
    }

    /// Whether `id` is kept as an account's own id — not none, the owner's,
    /// no one's, a device's, or one written with spaces around it — with
    /// this Mac's account `mac`.
    pub(super) fn names_an_account(id: &str, mac: Option<&str>) -> bool {
        Self::from_wire_with(Some(id), mac) == Self::account(id)
    }

    /// The string this person is kept and sent as, with this Mac's account
    /// as it is now.
    pub(crate) fn wire(&self) -> String {
        match self.0 {
            Kind::Owner => self.wire_with(mac_account().as_deref()),
            _ => self.wire_with(None),
        }
    }

    /// [`Self::wire`] with this Mac's account `mac`.
    pub(super) fn wire_with(&self, mac: Option<&str>) -> String {
        match &self.0 {
            Kind::Owner => mac.unwrap_or(LOCAL).to_string(),
            Kind::Account(id) => id.clone(),
            Kind::Device(id) => stamp_of(id),
            Kind::NoOne => NO_ONE.to_string(),
        }
    }

    /// The owner.
    pub(crate) fn is_owner(&self) -> bool {
        self.0 == Kind::Owner
    }

    /// No one: a peer that has not said which device it is.
    pub(crate) fn is_no_one(&self) -> bool {
        self.0 == Kind::NoOne
    }

    /// A device that named no account.
    pub(crate) fn is_device(&self) -> bool {
        matches!(self.0, Kind::Device(_))
    }

    /// Another person of this Mac's household: another account, or a device
    /// that named none — the people `server::people` keeps settings for.
    pub(crate) fn is_another(&self) -> bool {
        matches!(self.0, Kind::Account(_) | Kind::Device(_))
    }

    /// Whose data this person's use of an app carries: the owner's is the
    /// account this Mac is signed in to (or the Mac itself, signed out);
    /// another account's is its own; a device that named no account, and no
    /// one, carry no account's data (`None`: refused). The one resolver of a
    /// person's account; `account::data::app_root` takes it from here.
    pub(crate) fn data_account(&self) -> Option<DataAccount> {
        self.data_account_with(crate::account::data::this_mac())
    }

    /// This person's use of app `app`'s data now, when it reaches it
    /// (`account::data::reach_app`); none for a person who carries no
    /// account. What a handler holds before it runs, reads or syncs an
    /// app's data for a request (`person::app_reach`).
    pub(crate) fn reach_app(&self, app: &str) -> Option<crate::account::data::AppReach> {
        let who = self.data_account()?;
        crate::account::data::reach_app(app, &who)
    }

    /// [`Self::data_account`] with this Mac at `mac`.
    fn data_account_with(&self, mac: DataAccount) -> Option<DataAccount> {
        match &self.0 {
            Kind::Owner => Some(mac),
            Kind::Account(id) => Some(DataAccount::Account(id.clone())),
            Kind::Device(_) | Kind::NoOne => None,
        }
    }

    /// This person's own place of the engine's store `kind`: the one
    /// question every door of those stores asks — a route
    /// (`routes::classes::store_named`, `person::store_of`), the media
    /// channel, a phone's fact or topic, a sync ledger's device list — and
    /// the place it then reads and writes (`account::data::store`). Refused
    /// `not-identified` for a person who carries no account, `other-account`
    /// while no account is home (then no one has a place).
    pub(crate) fn store(&self, kind: Store) -> Result<StoreRoot, super::AccountRefused> {
        let home = crate::account::data::home();
        self.store_with(kind, crate::account::data::this_mac(), home.as_ref())
    }

    /// [`Self::store`] with this Mac at `mac` and the home account `home`.
    fn store_with(
        &self,
        kind: Store,
        mac: DataAccount,
        home: Option<&DataAccount>,
    ) -> Result<StoreRoot, super::AccountRefused> {
        let who = self.data_account_with(mac).ok_or(super::AccountRefused::NotIdentified)?;
        crate::account::data::store_with_home(kind, &who, home).ok_or(super::AccountRefused::OtherAccount)
    }

    /// The person a day is kept under (`None`: the home account's own day,
    /// the day this Mac's use has always had); `None` for no one, who is
    /// given no day. The owner's day is the account this Mac stands as now:
    /// the home account's own day, or — signed in to another account, or
    /// signed out once a home is kept — that account's (`__local__`'s).
    pub(crate) fn day_key(&self) -> Option<Option<String>> {
        self.day_key_at(crate::account::data::this_mac())
    }

    /// [`Self::day_key`] with this Mac standing as `mac`.
    pub(crate) fn day_key_at(&self, mac: DataAccount) -> Option<Option<String>> {
        let home = crate::account::data::home();
        self.day_key_with(mac, home.as_ref())
    }

    /// [`Self::day_key`] with this Mac at `mac` and the home account `home`.
    fn day_key_with(&self, mac: DataAccount, home: Option<&DataAccount>) -> Option<Option<String>> {
        match &self.0 {
            Kind::Owner if home == Some(&mac) => Some(None),
            Kind::Owner => Some(Some(self.wire_with(account_id(&mac)))),
            Kind::NoOne => None,
            _ => Some(Some(self.wire_with(None))),
        }
    }

    /// Whether this person may enter a kept session that is not a day: the
    /// person rule `day_session::may_enter` asks, with the session's meta
    /// `user_id` (the person it was made for) and `mac_account` (the account
    /// this Mac's use stood as when it was made, none for the home account).
    /// The owner — this Mac's own use — enters only the sessions of the
    /// account it stands as now ([`kept_account`]); anyone else the
    /// sessions made for them; no one none.
    pub(crate) fn enters_kept(&self, user_id: Option<&str>, mac_account: Option<&DataAccount>) -> bool {
        self.enters_kept_at((user_id, mac_account), crate::account::data::this_mac())
    }

    /// [`Self::enters_kept`] with this Mac standing as `mac`.
    pub(crate) fn enters_kept_at(&self, kept: (Option<&str>, Option<&DataAccount>), mac: DataAccount) -> bool {
        let home = crate::account::data::home();
        self.enters_kept_with(kept, mac, home.as_ref())
    }

    /// [`Self::enters_kept`] with this Mac at `mac` and the home account `home`.
    fn enters_kept_with(
        &self,
        (user_id, mac_account): (Option<&str>, Option<&DataAccount>),
        mac: DataAccount,
        home: Option<&DataAccount>,
    ) -> bool {
        match &self.0 {
            Kind::Owner => kept_account(user_id, mac_account, home) == Some(mac),
            Kind::NoOne => false,
            _ => &Self::from_wire_with(user_id, account_id(&mac)) == self,
        }
    }

    /// A person for a test elsewhere, read from its kept string with this
    /// Mac signed in as `u-owner`.
    #[cfg(test)]
    pub(crate) fn for_test(id: Option<&str>) -> Self {
        Self::from_wire_with(id, Some("u-owner"))
    }

    /// The owner, for a test elsewhere.
    #[cfg(test)]
    pub(crate) fn test_owner() -> Self {
        Self::owner()
    }

    /// No one, for a test elsewhere.
    #[cfg(test)]
    pub(crate) fn test_no_one() -> Self {
        Self::no_one()
    }
}

/// The id of account `mac` as a person's string has it: none for this Mac
/// signed out.
fn account_id(mac: &DataAccount) -> Option<&str> {
    match mac {
        DataAccount::Account(id) => Some(id),
        DataAccount::Local => None,
    }
}

/// The account a kept session is of, whatever this Mac stands as now: made
/// for this Mac's own use (no person, or `__local__`), the account its
/// `mac_account` names, else the home account (`home`; `None`: no account
/// is home); made for an account (its id, the owner's of that time among
/// them), that account; made for a device that named no account, or for no
/// one, none.
fn kept_account(
    user_id: Option<&str>,
    mac_account: Option<&DataAccount>,
    home: Option<&DataAccount>,
) -> Option<DataAccount> {
    match user_id.map(str::trim).filter(|id| !id.is_empty()) {
        None | Some(LOCAL) => crate::account::data::named_or_home(mac_account, home),
        Some(NO_ONE | PAIRING) => None,
        Some(id) if id.starts_with(DEVICE) => None,
        Some(id) => Some(DataAccount::Account(id.to_string())),
    }
}

/// The id a device that named no account is kept under: its rows in
/// memory, its day.
pub(crate) fn stamp_of(device_id: &str) -> String {
    format!("{DEVICE}{device_id}")
}

/// The id a peer mid-pairing is given on its channel: no one.
pub(crate) fn pairing_wire() -> &'static str {
    PAIRING
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every string a person is kept as reads as it did before the type, and
    /// each person is written back as the same string.
    #[test]
    fn a_person_reads_and_writes_the_strings_kept_today() {
        let mac = Some("u-owner");
        let read = |id: Option<&str>| Person::from_wire_with(id, mac);
        for owner in [None, Some(""), Some("  "), Some("__local__"), Some("u-owner"), Some(" u-owner ")] {
            assert_eq!(read(owner), Person::owner(), "{owner:?}");
        }
        assert_eq!(read(Some("__paired__")), Person::no_one());
        assert_eq!(read(Some("__pairing__")), Person::no_one());
        assert_eq!(read(Some("device:dev-1")), Person::device("dev-1"));
        assert_eq!(read(Some("u-friend")), Person::account("u-friend"));
        assert_eq!(Person::owner().wire_with(mac), "u-owner");
        assert_eq!(Person::owner().wire_with(None), "__local__");
        assert_eq!(Person::no_one().wire_with(mac), "__paired__");
        assert_eq!(Person::device("dev-1").wire_with(mac), "device:dev-1");
        assert_eq!(Person::account("u-friend").wire_with(mac), "u-friend");
        assert_eq!(pairing_wire(), "__pairing__");
    }

    /// Signed out, the Mac's owner is `__local__` and every account another
    /// person.
    #[test]
    fn signed_out_the_owner_is_this_machine() {
        assert_eq!(Person::from_wire_with(Some("__local__"), None), Person::owner());
        assert_eq!(Person::from_wire_with(Some("u-owner"), None), Person::account("u-owner"));
    }

    fn rust_files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                rust_files(&path, out);
            } else if path.extension().is_some_and(|e| e == "rs") {
                out.push(path);
            }
        }
    }

    /// Each file's count of `patterns` (this file aside), against `listed`.
    fn check(patterns: &[&str], listed: &[(&str, usize, &str)], what: &str) {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut files = Vec::new();
        for dir in ["src", "crates/linggen-engine/src"] {
            rust_files(&root.join(dir), &mut files);
        }
        for file in files {
            let rel = file.strip_prefix(root).unwrap().to_string_lossy().to_string();
            if rel == "src/server/person/who.rs" {
                continue;
            }
            let text = std::fs::read_to_string(&file).unwrap();
            let found: usize = patterns.iter().map(|p| text.matches(p).count()).sum();
            let want = listed.iter().find(|(f, _, _)| *f == rel).map_or(0, |e| e.1);
            assert_eq!(found, want, "{rel} {what}: go through person::Person, or look at it and list it");
        }
    }

    /// The strings a person is kept as, outside this file: tests that pin
    /// what is on the wire and on disk, nothing else. A new comparison of
    /// one fails here — read it with [`Person::from_wire`] instead.
    const KEPT_STRINGS: &[(&str, usize, &str)] = &[
        ("src/server/day_session.rs", 2, "tests: a session kept under this machine's id"),
        ("src/server/rtc/mod.rs", 1, "test: a paired peer's placeholder id"),
        ("src/server/person.rs", 3, "tests: a device's stamp"),
        ("src/server/api/memory.rs", 6, "tests: memory's stamp"),
        ("src/server/api/memory/door_tests.rs", 3, "tests: the door's stamp, through memory"),
    ];

    /// The reads of this Mac's account outside this file: none says who
    /// someone is ([`mac_account`] does, here).
    const ACCOUNT_READS: &[(&str, usize, &str)] = &[
        ("crates/linggen-engine/src/account/mod.rs", 4, "the account module itself"),
        ("crates/linggen-engine/src/account/preferred.rs", 1, "the account's own preferred name, synced for its signed-in account"),
        ("crates/linggen-engine/src/account/data.rs", 1, "this Mac's account, for whose data it carries"),
        ("crates/linggen-engine/src/account/cloud.rs", 1, "a save call's token, only while signed in to the save's account"),
        ("src/server/rtc/mod.rs", 1, "the owner's name and face on its channel"),
        ("src/server/api/account.rs", 1, "the account's own status route"),
        ("src/server/api/pair/identity.rs", 1, "the account's name, told when pairing"),
        ("src/cli/account.rs", 1, "the CLI's account command"),
    ];

    /// Who takes this Mac's account from [`mac_account`], and for what:
    /// each compares it the way `person` resolves people, or hands it there.
    const OWNERS_ACCOUNT: &[(&str, usize, &str)] = &[
        ("src/server/person.rs", 4, "a device's standing, its unverified claim, a device row's person, a room consumer"),
        ("src/server/rtc/peer/control.rs", 1, "the relay's vouching, at identify"),
        ("src/server/api/memory.rs", 2, "memory's stamp, and where a device's rows go"),
        ("src/server/api/pair/manage.rs", 2, "whose each device is in Settings; /api/pair/me"),
        ("src/server/people.rs", 1, "the first people file: which rows were the owner's"),
    ];

    /// Who a person is is written and read in this file alone, and this
    /// Mac's account read for who the owner is here alone.
    #[test]
    fn a_persons_strings_and_the_owners_account_are_read_here_alone() {
        let kept = [
            concat!("__lo", "cal__"),
            concat!("__pai", "red__"),
            concat!("__pai", "ring__"),
            concat!("\"dev", "ice:"),
        ];
        check(&kept, KEPT_STRINGS, "names a person's kept string");
        check(&[concat!("load_", "account(")], ACCOUNT_READS, "reads this Mac's account");
        check(&[concat!("mac_", "account()")], OWNERS_ACCOUNT, "takes this Mac's account");
    }

    /// Whose data a person carries: the owner this Mac's account (or the
    /// Mac itself, signed out), another account its own, a device that
    /// named no account and no one none.
    #[test]
    fn a_persons_data_account() {
        let a = || DataAccount::Account("u-owner".into());
        assert_eq!(Person::owner().data_account_with(a()), Some(a()));
        assert_eq!(Person::owner().data_account_with(DataAccount::Local), Some(DataAccount::Local));
        let friend = Person::account("u-friend").data_account_with(a());
        assert_eq!(friend, Some(DataAccount::Account("u-friend".into())));
        assert_eq!(Person::device("dev-1").data_account_with(a()), None);
        assert_eq!(Person::no_one().data_account_with(a()), None);
    }

    /// The engine's own stores, asked by each person on a Mac that is home
    /// itself (the test home: signed out, no latch): the owner reaches the
    /// home account's place; another account its own; a device that named
    /// no account and no one are refused `not-identified`.
    #[test]
    fn a_persons_store_is_their_accounts_own() {
        use super::super::AccountRefused::NotIdentified;
        let kind = Store::Media;
        assert!(Person::owner().store(kind).is_ok_and(|p| p.is_home()));
        let friends = Person::account("u-friend").store(kind).unwrap();
        assert!(!friends.is_home() && friends.dir().ends_with("accounts/u-friend/media"));
        assert_eq!(Person::device("dev-1").store(kind), Err(NotIdentified));
        assert_eq!(Person::no_one().store(kind), Err(NotIdentified));
    }

    /// Whose the engine's stores are as this Mac signs in and out (the
    /// design's switching table), with A the home account: A at this Mac and
    /// A's phones reach A's (the home account's) place; B signed in here
    /// reaches B's own, while A's phones still reach A's; signed out once A
    /// is home, this Mac reaches `local`'s own; a Mac that never signed in
    /// is home itself; a latch that does not read gives no one a place; a
    /// person with no account never reaches one.
    #[test]
    fn a_persons_store_follows_the_account_as_this_mac_switches() {
        use super::super::AccountRefused::{NotIdentified, OtherAccount};
        let (a, b) = (DataAccount::Account("u-a".into()), DataAccount::Account("u-b".into()));
        let local = DataAccount::Local;
        let kind = Store::Facts;
        let at = |p: &Person, mac: &DataAccount, home: Option<&DataAccount>| p.store_with(kind, mac.clone(), home);
        let home_place = |r: Result<StoreRoot, _>| r.is_ok_and(|p: StoreRoot| p.is_home());
        let own_place = |r: Result<StoreRoot, _>, folder: &str| {
            r.is_ok_and(|p: StoreRoot| !p.is_home() && p.dir().ends_with(format!("accounts/{folder}/facts")))
        };
        let phone_of_a = Person::account("u-a");
        let phone_of_b = Person::account("u-b");
        let signed_out_phone = Person::device("dev-1");
        // A signed in, A home.
        assert!(home_place(at(&Person::owner(), &a, Some(&a))));
        assert!(own_place(at(&phone_of_b, &a, Some(&a)), "u-b"));
        assert_eq!(at(&signed_out_phone, &a, Some(&a)), Err(NotIdentified));
        // B signed in here, A home.
        assert!(own_place(at(&Person::owner(), &b, Some(&a)), "u-b"));
        assert!(home_place(at(&phone_of_a, &b, Some(&a))));
        // Signed out, A home.
        assert!(own_place(at(&Person::owner(), &local, Some(&a)), "local"));
        assert!(home_place(at(&phone_of_a, &local, Some(&a))));
        // Never signed in: the Mac is home; a signed-out phone is not.
        assert!(home_place(at(&Person::owner(), &local, Some(&local))));
        assert_eq!(at(&signed_out_phone, &local, Some(&local)), Err(NotIdentified));
        assert_eq!(at(&Person::no_one(), &local, Some(&local)), Err(NotIdentified));
        // A latch that does not read: no one.
        assert_eq!(at(&Person::owner(), &a, None), Err(OtherAccount));
    }

    /// The day a person is kept under: none for the owner, their string for
    /// another, no day for no one.
    #[test]
    fn a_persons_day() {
        assert_eq!(Person::owner().day_key(), Some(None));
        assert_eq!(Person::account("u-friend").day_key(), Some(Some("u-friend".into())));
        assert_eq!(Person::device("dev-1").day_key(), Some(Some("device:dev-1".into())));
        assert_eq!(Person::no_one().day_key(), None);
    }

    /// Whose a kept session is as this Mac signs in and out, with A the home
    /// account: this Mac's own use enters only the sessions of the account
    /// it stands as now — the unstamped ones (every session from before
    /// stamps) when it stands as A, B's own when B is signed in here,
    /// `local`'s own when signed out — and never a session made for another
    /// person; another person enters the sessions made for them, as before;
    /// no one none. The owner's day is A's own day only while the Mac stands
    /// as A.
    #[test]
    fn a_kept_session_follows_the_account_this_mac_stands_as() {
        let (a, b) = (DataAccount::Account("u-a".into()), DataAccount::Account("u-b".into()));
        let local = DataAccount::Local;
        let owner = Person::owner();
        let enters = |p: &Person, kept: (Option<&str>, Option<&DataAccount>), mac: &DataAccount| {
            p.enters_kept_with(kept, mac.clone(), Some(&a))
        };
        let home_made = (None, None);
        let home_page = (Some("u-a"), None);
        let b_made = (None, Some(&b));
        let b_page = (Some("u-b"), Some(&b));
        let local_made = (Some("__local__"), Some(&local));
        let friends = (Some("u-friend"), None);
        let devices = (Some("device:dev-1"), None);
        for (mac, theirs) in [
            (&a, vec![home_made, home_page]),
            (&b, vec![b_made, b_page]),
            (&local, vec![local_made]),
        ] {
            for kept in [home_made, home_page, b_made, b_page, local_made, friends, devices] {
                assert_eq!(enters(&owner, kept, mac), theirs.contains(&kept), "{mac:?} {kept:?}");
            }
        }
        // Before stamps, and while the latch was not there yet: the home
        // account's, `__local__` too.
        assert!(enters(&owner, (Some("__local__"), None), &a));
        assert!(!enters(&owner, (Some("__local__"), None), &b));
        // Another person: the sessions made for them, wherever this Mac stands.
        let friend = Person::account("u-friend");
        for mac in [&a, &b, &local] {
            assert!(enters(&friend, friends, mac));
            assert!(!enters(&friend, home_made, mac) && !enters(&friend, b_made, mac));
            assert!(!enters(&Person::no_one(), friends, mac));
        }
        assert!(enters(&Person::device("dev-1"), devices, &a));
        // A latch that does not read: no session of this Mac's own is anyone's.
        assert!(!owner.enters_kept_with(home_made, a.clone(), None));
        // Each account its own day; the home account's is the plain one.
        assert_eq!(owner.day_key_with(a.clone(), Some(&a)), Some(None));
        assert_eq!(owner.day_key_with(b.clone(), Some(&a)), Some(Some("u-b".into())));
        assert_eq!(owner.day_key_with(local.clone(), Some(&a)), Some(Some("__local__".into())));
        assert_eq!(owner.day_key_with(local.clone(), Some(&local)), Some(None), "never signed in");
    }
}
