//! The shared decision for a read target, independent of the tool that names it.

use super::model::{effective_mode_for_path, is_under_temp, reads_own_dir};
use super::sensitive::{self, Kind, Part, Protected};
use super::{PermissionMode, SessionPermissions};
use std::path::Path;

/// What a turn stands as for reads — how freely it may look, and whether a
/// secret file may be asked of its person. Only [`ReadStart::standing`] says
/// which turn stands as which; no other production code names a variant
/// (lock: `turn_start::structure_lock::a_standing_for_reads_is_named_in_one_place`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadOrigin {
    Other,
    LocalOwner,
    LocalDelegate,
    LocalTask,
}

/// A turn that was started for no one in particular reads as nothing more
/// than `ReadStart::NoStanding`.
impl Default for ReadOrigin {
    fn default() -> Self {
        ReadStart::NoStanding.standing()
    }
}

/// Who started a turn, as reading sees it: one closed set, every start made
/// anywhere (the server's `TurnStart` projects onto it) and what it may read
/// without asking decided in [`Self::standing`] alone — a new kind of start
/// does not compile until it says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadStart {
    /// The owner typed it, at this Mac, in their own chat: the only start a
    /// secret file may be asked of its owner for.
    OwnerTyped,
    /// A run a host program at this Mac asked for through the owner's own
    /// door (the MCP door, no token): it looks as freely as the owner's
    /// coding chat, and no one is there to ask about a secret.
    HostAtThisMac,
    /// A turn nobody typed (a person's words from a remote surface, a
    /// follow-up, the engine's own notice, an automatic prompt read) in a
    /// session whose last turn stood as the given one: it keeps how freely
    /// that looked, and the owner's say over a secret file does not carry
    /// into it.
    Unattended(ReadOrigin),
    /// A `Task` child of a turn that stood as the given one: the same.
    TaskChild(ReadOrigin),
    /// No standing: a door that is not this Mac's, a mission or a skill's
    /// page, a session no start has been put on yet.
    NoStanding,
}

impl ReadStart {
    pub fn standing(self) -> ReadOrigin {
        match self {
            Self::OwnerTyped => ReadOrigin::LocalOwner,
            Self::HostAtThisMac => ReadOrigin::LocalDelegate,
            Self::Unattended(was) | Self::TaskChild(was) => was.looks_as_free_but_untyped(),
            Self::NoStanding => ReadOrigin::Other,
        }
    }
}

impl ReadOrigin {
    /// What a turn nobody typed stands as: the same freedom to look, never
    /// the owner's say over a secret file. A host program's run stays its:
    /// its children and later turns are not the owner's work.
    fn looks_as_free_but_untyped(self) -> Self {
        match self {
            Self::Other => Self::Other,
            Self::LocalDelegate => Self::LocalDelegate,
            Self::LocalOwner | Self::LocalTask => Self::LocalTask,
        }
    }

    /// Whether a secret file may be asked of this origin's person: the
    /// owner's own typing only.
    fn may_ask_for_secret(self) -> bool {
        match self {
            Self::LocalOwner => true,
            Self::LocalDelegate | Self::LocalTask | Self::Other => false,
        }
    }

    /// Whether a coding session reads a file it can open without asking.
    fn looks_freely_when_coding(self) -> bool {
        match self {
            Self::Other => false,
            Self::LocalOwner | Self::LocalDelegate | Self::LocalTask => true,
        }
    }

    /// Whether this origin's turn is the owner's own (typed at this Mac,
    /// or his work going on: his phone's words, a task's end, a `Task`
    /// child): it reads Linggen's own files as any folder, and Whole
    /// computer at admin covers his private places. A host program's run
    /// (`agent_run`) is not: Linggen's own folder is never granted to it.
    fn reads_as_owner(self) -> bool {
        match self {
            Self::LocalOwner | Self::LocalTask => true,
            Self::LocalDelegate | Self::Other => false,
        }
    }
}

/// Who reads, as protected places see it: the turn's standing and the
/// session's grants. [`Reader::protection`] is the one place that says
/// which protected places a turn reads without a grant naming them.
pub(super) struct Reader<'a> {
    perms: &'a SessionPermissions,
    owner: bool,
    mac_is_home: std::cell::OnceCell<bool>,
}

impl<'a> Reader<'a> {
    pub(super) fn new(perms: &'a SessionPermissions, origin: ReadOrigin, under_ceiling: bool) -> Self {
        Self { perms, owner: origin.reads_as_owner() && !under_ceiling, mac_is_home: Default::default() }
    }

    /// What `path` is to this reader: `None` when it reads as any path.
    pub(super) fn protection(&self, path: &Path) -> Option<Protected> {
        if self.is_full_access(path) {
            return None;
        }
        let (kind, place) = sensitive::kind_of(path)?;
        let open = match kind {
            Kind::Secret => return Some(Protected::Secret(place)),
            Kind::Private => false,
            Kind::LinggenHome(Part::Engine) => self.owner && self.covered(path),
            Kind::LinggenHome(Part::Account) => self.owner && self.covered(path) && self.mac_is_home(),
            Kind::Control | Kind::Config | Kind::Credential | Kind::OtherHome | Kind::LinggenHome(Part::Asked) => false,
        };
        (!open).then_some(Protected::Place(place))
    }

    /// Full access: the owner's own turn (no device ceiling) with Whole
    /// computer (`*`) at admin, and no more specific grant lowering it at
    /// `path`. One place decides this for reads and writes alike.
    pub(super) fn is_full_access(&self, path: &Path) -> bool {
        self.owner && self.whole_computer_at_admin(path)
    }

    /// A grant covers `path` for a read (`*` at read or more included).
    fn covered(&self, path: &Path) -> bool {
        self.mode_at(path) >= Some(PermissionMode::Read)
    }

    /// The session holds Whole computer (`*`) at admin, and it is what
    /// covers `path`: no more specific grant lowers it there.
    fn whole_computer_at_admin(&self, path: &Path) -> bool {
        self.perms.path_modes.iter().any(|g| g.path == "*" && g.mode == PermissionMode::Admin)
            && self.mode_at(path) == Some(PermissionMode::Admin)
    }

    fn mode_at(&self, path: &Path) -> Option<PermissionMode> {
        effective_mode_for_path(&self.perms.path_modes, &sensitive::resolved(path))
    }

    /// This Mac stands as its home account, whose stores are the top-level
    /// ones (`account::data::store`). Asked once per reader.
    fn mac_is_home(&self) -> bool {
        *self.mac_is_home.get_or_init(|| {
            use crate::account::data;
            data::store(data::Store::Activity, &data::this_mac()).is_some_and(|place| place.is_home())
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ReadDecision {
    Allow,
    Ask,
    Refuse,
}

/// An explicitly granted directory in which the session can edit the target.
pub(super) fn in_edit_folder(target: &Path, perms: &SessionPermissions) -> bool {
    if effective_mode_for_path(&perms.path_modes, target) < Some(PermissionMode::Edit) {
        return false;
    }
    let real = sensitive::resolved(target);
    let home = dirs::home_dir().map(|home| sensitive::resolved(&home));
    perms.path_modes.iter().filter(|g| g.path != "*").any(|g| {
        let grant = sensitive::resolved(Path::new(&g.path));
        g.mode >= PermissionMode::Edit && grant.is_dir() && grant.parent().is_some()
            && home.as_ref().is_none_or(|home| !sensitive::within(home, &grant))
            && real.strip_prefix(&grant).ok().is_some_and(|rel| crate::util::inside(&grant, rel).is_some())
    })
}

/// Whether this exact target can be read. A wildcard is never a named
/// grant. The edit exception also requires an actual directory grant.
pub(super) fn decide(
    target: &Path,
    perms: &SessionPermissions,
    origin: ReadOrigin,
    coding: bool,
    under_ceiling: bool,
) -> ReadDecision {
    let real = sensitive::resolved(target);
    let mode = effective_mode_for_path(&perms.path_modes, &real);
    let protection = Reader::new(perms, origin, under_ceiling).protection(target);
    if let Some(Protected::Secret(file)) = &protection {
        if under_ceiling || !origin.may_ask_for_secret() || !perms.interactive {
            return ReadDecision::Refuse;
        }
        let named = perms.path_modes.iter().filter(|g| g.path != "*").any(|g| {
            let grant = sensitive::resolved(Path::new(&g.path));
            g.mode >= PermissionMode::Read
                && sensitive::same(&grant, file)
        });
        return if named && mode >= Some(PermissionMode::Read) { ReadDecision::Allow } else { ReadDecision::Ask };
    }
    if reads_own_dir(perms, PermissionMode::Read, &real) {
        return ReadDecision::Allow;
    }
    if let Some(Protected::Place(root)) = protection {
        let named = perms.path_modes.iter().filter(|g| g.path != "*").any(|g| {
            let grant = sensitive::resolved(Path::new(&g.path));
            g.mode >= PermissionMode::Read && sensitive::within(&grant, &root)
                && sensitive::within(&real, &grant)
        }) || in_edit_folder(&real, perms);
        return if named && mode >= Some(PermissionMode::Read) { ReadDecision::Allow } else { ReadDecision::Ask };
    }
    if mode >= Some(PermissionMode::Read) || is_under_temp(&real)
        || (coding && origin.looks_freely_when_coding() && !under_ceiling && target.canonicalize().is_ok())
    {
        ReadDecision::Allow
    } else {
        ReadDecision::Ask
    }
}

#[cfg(test)]
mod reader_tests {
    use super::*;

    /// An account's store at the top of Linggen's home is the home
    /// account's: read as the engine's own only while this Mac stands as
    /// the home account; another account's turn asks for it.
    #[test]
    fn the_home_accounts_stores_read_free_only_as_the_home_account_permission() {
        let mut perms = SessionPermissions::default();
        perms.path_modes.push(super::super::PathMode { path: "*".into(), mode: PermissionMode::Read, declared: false });
        let quests = crate::paths::linggen_home().join("quests/linggen.json");
        for (home, want) in [(true, None), (false, Some(Protected::Place(sensitive::resolved(crate::paths::linggen_home()))))] {
            let reader = Reader::new(&perms, ReadOrigin::LocalOwner, false);
            reader.mac_is_home.set(home).unwrap();
            assert_eq!(reader.protection(&quests), want, "home: {home}");
        }
        let stranger = Reader::new(&perms, ReadOrigin::Other, false);
        stranger.mac_is_home.set(true).unwrap();
        assert!(stranger.protection(&quests).is_some());
    }
}

#[cfg(test)]
mod unattended_tests {
    use super::{ReadOrigin, ReadStart};

    /// A turn nobody typed never stands as the owner; a looker stays a looker.
    #[test]
    fn a_turn_nobody_typed_is_never_the_owners() {
        let untyped = |was| ReadStart::Unattended(was).standing();
        assert_eq!(untyped(ReadOrigin::LocalOwner), ReadOrigin::LocalTask);
        assert_eq!(untyped(ReadOrigin::LocalDelegate), ReadOrigin::LocalDelegate);
        assert_eq!(untyped(ReadOrigin::LocalTask), ReadOrigin::LocalTask);
        assert_eq!(untyped(ReadOrigin::Other), ReadOrigin::Other);
    }

    /// Every start, as the table says: the design table, executable.
    #[test]
    fn every_start_stands_as_the_table_says() {
        use ReadOrigin::{LocalDelegate, LocalOwner, LocalTask, Other};
        assert_eq!(ReadStart::OwnerTyped.standing(), LocalOwner);
        assert_eq!(ReadStart::HostAtThisMac.standing(), LocalDelegate);
        assert_eq!(ReadStart::NoStanding.standing(), Other);
        assert_eq!(ReadOrigin::default(), Other);
        for was in [LocalOwner, LocalDelegate, LocalTask, Other] {
            assert_eq!(ReadStart::TaskChild(was).standing(), ReadStart::Unattended(was).standing(), "{was:?}");
        }
    }
}
