//! Protected places: what kind of place a path is, decided here once
//! ([`kind_of`]) for the read path ([`protected`]) and the write path
//! ([`on_write`]) alike. No other file lists these names (lock:
//! `write_guard_tests::protected_names_are_listed_in_one_place`).

use super::model::normalize_path;
use std::path::{Path, PathBuf};

/// Linggen's own keys, tokens and account files, under its home: read only
/// by the local owner's typed turn, never written by an agent. A backup
/// beside one (`credentials.json.bak-20261201`, the name and a `.`) is one too.
const SECRET_FILES: &[&str] = &[
    "account.toml", "credentials.json", "codex_auth.json", "remote.toml",
    "paired-devices.json", "push/state.json",
];

/// Files under Linggen's home that only Settings and its routes change: an
/// agent's write is refused in every mode. Their owners: `server::people`
/// (the people file), `account::data` (the home account latch); a
/// session's `permission.json` (`store`) is matched by [`is_session_grants`].
/// `paired-devices.json` is a secret above, refused as one.
const CONTROL_FILES: &[&str] = &["people.json", "accounts/home.json"];

/// Linggen's settings folder under its home: an agent's write is asked once.
const CONFIG_DIR: &str = "config";

/// What a top-level entry of Linggen's home is, for a read (secrets,
/// control files and `config/` are decided before it, above). The one list
/// of the home's entries: an entry it does not name stays a protected place
/// (lock: the system test `home_entries::a_fresh_home_has_no_unlisted_entry`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Part {
    /// The engine's own files: the owner's own turns read them as any folder.
    Engine,
    /// One of an account's stores where the home account keeps them
    /// (`account::data::Store`): read as the engine's own while this Mac
    /// stands as the home account.
    Account,
    /// Another person's, the memory store's, or keys a secret is not named
    /// for: a read needs a grant naming it, as before.
    Asked,
}

/// Each top-level entry by name; `*` at either end of a name stands for any
/// text there (`*.log`).
const HOME_ENTRIES: &[(&str, Part)] = &[
    ("workspace", Part::Engine),
    ("skills", Part::Engine),
    ("agents", Part::Engine),
    ("missions", Part::Engine),
    ("prompts", Part::Engine),
    ("assets", Part::Engine),
    ("models", Part::Engine),
    ("runtime", Part::Engine),
    ("runtimes", Part::Engine),
    ("bin", Part::Engine),
    ("tools", Part::Engine),
    ("cache", Part::Engine),
    ("logs", Part::Engine),
    ("*.log", Part::Engine),
    ("ling.pid", Part::Engine),
    ("restart", Part::Engine),
    ("prev", Part::Engine),
    ("notes", Part::Engine),
    ("met", Part::Engine),
    ("senses", Part::Engine),
    ("hook-state", Part::Engine),
    ("telemetry", Part::Engine),
    ("installation_id", Part::Engine),
    ("instance_id", Part::Engine),
    ("token_usage.json", Part::Engine),
    ("spend.json", Part::Engine),
    ("chatgpt_models.json", Part::Engine),
    ("room_config.toml", Part::Engine),
    ("activity", Part::Account),
    ("quests", Part::Account),
    ("facts", Part::Account),
    ("topics", Part::Account),
    ("welcome", Part::Account),
    ("sync", Part::Account),
    // Every session's record: whose one is, the server knows (`may_enter`).
    ("sessions", Part::Asked),
    // Holds several people's rows; the memory tools are its door. The
    // memory-scan mission reads its own output there with a named grant.
    ("memory", Part::Asked),
    // Other accounts' own folders, and the home latch.
    ("accounts", Part::Asked),
    // A phone's push keys beside other push state.
    ("push", Part::Asked),
    // The local door's token.
    ("client.json", Part::Asked),
    // What an account has bought.
    ("account-entitlement.json", Part::Asked),
];

/// The row of [`HOME_ENTRIES`] naming a top-level entry, if any.
fn home_part(entry: &str) -> Option<Part> {
    let entry = entry.to_ascii_lowercase();
    HOME_ENTRIES.iter().find_map(|(name, part)| {
        let named = match (name.strip_prefix('*'), name.strip_suffix('*')) {
            (Some(end), _) => entry.ends_with(end) && entry.len() > end.len(),
            (_, Some(start)) => entry.starts_with(start) && entry.len() > start.len(),
            _ => entry == *name,
        };
        named.then_some(*part)
    })
}

/// Whether a top-level entry of Linggen's home is classified: a secret, a
/// control file, `config/`, or a row of [`HOME_ENTRIES`]. For the system
/// test that lists a fresh home.
#[cfg(any(test, feature = "test-support"))]
pub(super) fn home_entry_is_listed(entry: &str) -> bool {
    let home = crate::paths::linggen_home();
    let first = Path::new(entry).components().next().map(|c| c.as_os_str().to_string_lossy().into_owned());
    let Some(first) = first.filter(|first| first == entry) else {
        return false;
    };
    home_part(&first).is_some()
        || matches!(kind_of(&home.join(&first)), Some((Kind::Secret | Kind::Control | Kind::Config, _)))
}

/// A declared list of protected places of one kind: folders and files under
/// the home folder, and names that protect a folder wherever it is.
struct Places {
    kind: Kind,
    under_home: &'static [&'static str],
    named: &'static [&'static str],
    name_prefixes: &'static [&'static str],
    name_suffixes: &'static [&'static str],
}

/// Keys and live logins to other machines and sites: a write is a way in
/// (`authorized_keys`), so it is asked once in every mode, whatever the
/// grants.
const CREDENTIAL: Places = Places {
    kind: Kind::Credential,
    under_home: &[
        "Library/Application Support/Google/Chrome",
        "Library/Application Support/Chromium",
        "Library/Application Support/Firefox",
        "Library/Application Support/BraveSoftware",
        "Library/Application Support/Microsoft Edge",
        "Library/Application Support/Arc",
        "Library/Safari", "Library/Containers/com.apple.Safari", "Library/Cookies",
        ".config/google-chrome", ".config/chromium", ".mozilla",
        "Library/Keychains", ".local/share/keyrings",
        "Library/Application Support/1Password", ".config/1Password", ".config/op",
        "Library/Application Support/com.apple.TCC",
        ".config/gcloud", ".config/gh", ".kube", ".docker/config.json", ".terraform.d",
        ".git-credentials", ".netrc", ".npmrc", ".pypirc", ".gem/credentials",
        ".cargo/credentials.toml", ".cargo/credentials",
        ".zsh_history", ".bash_history", ".zsh_sessions",
    ],
    named: &[".ssh", ".gnupg", ".aws", ".azure", "keychains"],
    name_prefixes: &[],
    name_suffixes: &[".keychain", ".keychain-db"],
};

/// The person's own data — mail, messages, photos, other agents'
/// transcripts, `.env` files: a read needs a grant naming it; a write is
/// judged by the grants.
const PRIVATE: Places = Places {
    kind: Kind::Private,
    under_home: &[
        "Library/Mail", "Library/Messages", "Pictures", "Photos", "Mail", "Messages",
        ".thunderbird", "Library/Group Containers", ".claude/projects", ".codex/sessions",
    ],
    named: &[".env"],
    name_prefixes: &[".env."],
    name_suffixes: &[".photoslibrary"],
};

/// Both declared lists, in the order they are matched.
const PLACE_LISTS: [&Places; 2] = [&CREDENTIAL, &PRIVATE];

/// What kind of protected place a path is: one closed set, matched for
/// reads in [`protected`] and for writes in [`on_write`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    /// One of [`SECRET_FILES`], or a backup beside one.
    Secret,
    /// One of [`CONTROL_FILES`], or a session's `permission.json`.
    Control,
    /// Inside Linggen's settings folder.
    Config,
    /// The rest of Linggen's home, by its top-level entry ([`HOME_ENTRIES`];
    /// one it does not name is [`Part::Asked`]).
    LinggenHome(Part),
    /// In a [`CREDENTIAL`] place.
    Credential,
    /// In a [`PRIVATE`] place.
    Private,
    /// In another user's home folder.
    OtherHome,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Protected {
    Place(PathBuf),
    Secret(PathBuf),
}

/// What an agent's write into a protected place gets, whatever the grants.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum OnWrite {
    Refuse(&'static str),
    AskOnce(&'static str),
}

pub(super) fn resolved(path: &Path) -> PathBuf {
    PathBuf::from(normalize_path(&path.to_string_lossy()))
}

/// Existing paths use filesystem identity (including filesystem-specific
/// case and Unicode equivalence). Named policy components also match
/// without regard to case, even on a case-sensitive volume.
pub(super) fn same(a: &Path, b: &Path) -> bool {
    if a == b || a.to_string_lossy().eq_ignore_ascii_case(&b.to_string_lossy()) {
        return true;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if let (Ok(a), Ok(b)) = (a.metadata(), b.metadata()) {
            return (a.dev(), a.ino()) == (b.dev(), b.ino());
        }
    }
    false
}

pub(super) fn within(path: &Path, root: &Path) -> bool {
    path.starts_with(root) || path.ancestors().any(|p| same(p, root))
}

impl Places {
    fn names(&self, component: &str) -> bool {
        let name = component.to_ascii_lowercase();
        self.named.contains(&name.as_str())
            || self.name_prefixes.iter().any(|p| name.starts_with(p))
            || self.name_suffixes.iter().any(|s| name.ends_with(s))
    }

    fn roots(&self) -> impl Iterator<Item = PathBuf> + '_ {
        dirs::home_dir().into_iter().flat_map(|home| self.under_home.iter().map(move |name| home.join(name)))
    }
}

fn engine_roots() -> [PathBuf; 1] {
    [crate::paths::linggen_home().clone()]
}

/// `path` is a backup beside `file`: the same folder, a name that is the
/// file's name and a `.` and more.
fn backs_up(path: &Path, real: &Path, file: &Path) -> bool {
    let (Some(name), Some(folder)) = (file.file_name(), file.parent()) else {
        return false;
    };
    let prefix = format!("{}.", name.to_string_lossy().to_ascii_lowercase());
    [path, real].into_iter().any(|p| {
        p.file_name().is_some_and(|n| n.to_string_lossy().to_ascii_lowercase().starts_with(&prefix))
            && p.parent().is_some_and(|parent| same(parent, folder) || same(parent, &resolved(folder)))
    })
}

/// `<home>/sessions/<id>/permission.json`, for any id.
fn is_session_grants(path: &Path, home: &Path) -> bool {
    let sessions = home.join("sessions");
    path.file_name().is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case("permission.json"))
        && path.parent().and_then(Path::parent).is_some_and(|dir| same(dir, &sessions) || same(dir, &resolved(&sessions)))
}

/// What a path inside Linggen's home is.
fn engine_kind(path: &Path, home: &Path) -> Kind {
    let control = CONTROL_FILES.iter().any(|name| {
        let file = home.join(name);
        same(path, &file) || same(path, &resolved(&file))
    });
    if control || is_session_grants(path, home) {
        return Kind::Control;
    }
    let config = home.join(CONFIG_DIR);
    if within(path, &config) || within(path, &resolved(&config)) {
        return Kind::Config;
    }
    let entry = [home.to_path_buf(), resolved(home)]
        .into_iter()
        .find_map(|root| path.strip_prefix(&root).ok().and_then(|rel| rel.components().next()))
        .map(|first| first.as_os_str().to_string_lossy().into_owned());
    // The home folder itself lists the engine's own entries' names; each
    // entry is judged by its own row.
    match entry {
        None if within(home, path) => Kind::LinggenHome(Part::Engine),
        entry => Kind::LinggenHome(entry.as_deref().and_then(home_part).unwrap_or(Part::Asked)),
    }
}

impl Kind {
    /// How strict a read of this kind is, strictest first: of the path as
    /// written and the path it reaches, the stricter kind stands
    /// ([`kind_of`]), so a link from a free place into a closed one is closed.
    fn strictness(self) -> u8 {
        match self {
            Kind::Secret => 0,
            Kind::Control => 1,
            Kind::Config => 2,
            Kind::Credential => 3,
            Kind::OtherHome => 4,
            Kind::LinggenHome(Part::Asked) => 5,
            Kind::Private => 6,
            Kind::LinggenHome(Part::Account) => 7,
            Kind::LinggenHome(Part::Engine) => 8,
        }
    }
}

/// What kind of protected place `path` is, and the place: a secret's own
/// file, else the root a read grant must name (the folder of a protected
/// name, a listed folder, Linggen's home, another user's home). The path as
/// written and the path it reaches (`..` collapsed, links followed) are
/// both judged; the stricter kind stands. The one place that decides it.
pub(super) fn kind_of(path: &Path) -> Option<(Kind, PathBuf)> {
    let real = resolved(path);
    for home in engine_roots() {
        for name in SECRET_FILES {
            let file = home.join(name);
            if same(path, &file) || same(&real, &resolved(&file)) {
                return Some((Kind::Secret, resolved(&file)));
            }
            if backs_up(path, &real, &file) {
                return Some((Kind::Secret, real));
            }
        }
    }
    [kind_at(path), kind_at(&real)].into_iter().flatten().min_by_key(|(kind, _)| kind.strictness())
}

/// [`kind_of`] for one form of the path.
fn kind_at(candidate: &Path) -> Option<(Kind, PathBuf)> {
    for ancestor in candidate.ancestors() {
        let Some(name) = ancestor.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if let Some(places) = PLACE_LISTS.iter().find(|places| places.names(name)) {
            return Some((places.kind, resolved(ancestor)));
        }
    }
    for root in engine_roots() {
        if within(candidate, &root) || within(candidate, &resolved(&root)) {
            return Some((engine_kind(candidate, &root), resolved(&root)));
        }
    }
    for places in PLACE_LISTS {
        for root in places.roots() {
            if within(candidate, &root) || within(candidate, &resolved(&root)) {
                return Some((places.kind, resolved(&root)));
            }
        }
    }
    for parent in ["/Users", "/home", "/var/root", "/root"] {
        let parent = Path::new(parent);
        if let Some(root) = candidate.ancestors().find(|p| p.parent() == Some(parent)) {
            if dirs::home_dir().is_none_or(|home| !within(&home, root)) {
                return Some((Kind::OtherHome, root.to_path_buf()));
            }
        }
    }
    None
}

/// A protected place, as a read sees it: a secret by its own file, any
/// other kind by the root a grant must name.
pub(super) fn protected(path: &Path) -> Option<Protected> {
    let (kind, place) = kind_of(path)?;
    Some(match kind {
        Kind::Secret => Protected::Secret(place),
        Kind::Control | Kind::Config | Kind::LinggenHome(_) | Kind::Credential | Kind::Private | Kind::OtherHome => {
            Protected::Place(place)
        }
    })
}

/// What an agent's write to `path` gets whatever the grants, if anything:
/// refused for Linggen's secrets and control files, asked once for its
/// config and for credential places. Other places are judged by the grants.
/// The path as written and the path it reaches (`..` collapsed, links
/// followed) are both judged; the stricter answer stands.
pub(super) fn on_write(path: &Path) -> Option<OnWrite> {
    let answers = [path.to_path_buf(), resolved(path)].map(|p| kind_of(&p).and_then(|(kind, _)| write_rule(kind)));
    let refused = answers.iter().flatten().find(|rule| matches!(rule, OnWrite::Refuse(_)));
    refused.or(answers.iter().flatten().next()).copied()
}

fn write_rule(kind: Kind) -> Option<OnWrite> {
    match kind {
        Kind::Secret | Kind::Control => Some(OnWrite::Refuse(
            "It is one of Linggen's own settings or keys: only Settings changes it, never an agent.",
        )),
        Kind::Config => Some(OnWrite::AskOnce("It changes Linggen's config: this is always asked.")),
        Kind::Credential => Some(OnWrite::AskOnce("It changes keys or logins: this is always asked.")),
        Kind::LinggenHome(_) | Kind::Private | Kind::OtherHome => None,
    }
}

#[cfg(test)]
mod tests {
    use super::super::{check_permission_at_turn, PermissionCheckResult, PermissionMode, PromptKind, ReadOrigin, SessionPermissions};
    use super::*;

    /// `perms` with one more grant.
    fn granting(mut perms: SessionPermissions, path: &Path, mode: PermissionMode) -> SessionPermissions {
        perms.set_path_mode(&path.to_string_lossy(), mode);
        perms
    }

    fn whole_computer() -> SessionPermissions {
        granting(SessionPermissions::default(), Path::new("*"), PermissionMode::Admin)
    }

    fn check(tool: &str, file: &Path, perms: &SessionPermissions) -> PermissionCheckResult {
        check_permission_at_turn(tool, None, Some(file.to_str().unwrap()), Path::new("/write-guard/wd"),
            perms, None, false, None, ReadOrigin::LocalOwner, None)
    }

    fn asked_once(result: &PermissionCheckResult) -> bool {
        matches!(result, PermissionCheckResult::NeedsPrompt(PromptKind::ExceedsCeiling { once: Some(_), .. }))
    }

    /// One path in each place of a list: a file under each listed folder,
    /// and a file in a folder of each protected name, prefix and suffix.
    fn samples(places: &Places) -> Vec<(PathBuf, PathBuf)> {
        let home = dirs::home_dir().unwrap();
        let elsewhere = home.join("work/project");
        let named = places.named.iter().chain(places.name_prefixes).map(|name| {
            let name = if name.ends_with('.') { format!("{name}local") } else { name.to_string() };
            elsewhere.join(name)
        });
        let suffixed = places.name_suffixes.iter().map(|suffix| elsewhere.join(format!("login{suffix}")));
        places.roots().chain(named).chain(suffixed).map(|root| (root.clone(), root.join("item"))).collect()
    }

    /// Below full access (`*` at read), a credential place asks for a read
    /// until a grant names it; at `*` at admin the owner reads and writes it.
    fn reads_as_before(root: &Path, file: &Path) {
        let everywhere_read = granting(SessionPermissions::default(), Path::new("*"), PermissionMode::Read);
        assert!(matches!(check("Read", file, &everywhere_read), PermissionCheckResult::NeedsPrompt(_)), "{}", file.display());
        let named = granting(everywhere_read, root, PermissionMode::Read);
        assert!(matches!(check("Read", file, &named), PermissionCheckResult::Allowed), "{}", file.display());
        assert!(matches!(check("Read", file, &whole_computer()), PermissionCheckResult::Allowed), "{}", file.display());
    }

    /// Each credential place: a write is asked once under a grant naming it
    /// (below `*` at admin), and allowed under Whole computer at admin.
    #[test]
    fn every_credential_place_asks_once_for_a_write() {
        for (root, file) in samples(&CREDENTIAL) {
            assert_eq!(kind_of(&file).map(|(kind, _)| kind), Some(Kind::Credential), "{}", file.display());
            let named = granting(SessionPermissions::default(), &root, PermissionMode::Admin);
            assert!(asked_once(&check("Write", &file, &named)), "{}", file.display());
            assert!(matches!(check("Write", &file, &whole_computer()), PermissionCheckResult::Allowed), "{}", file.display());
            reads_as_before(&root, &file);
        }
    }

    /// Each private place: a write is judged by the grants as before; the
    /// owner's read is covered by Whole computer at admin, asked under `*`
    /// at read, and opened by a grant naming it.
    #[test]
    fn every_private_place_writes_by_the_grants() {
        let everywhere_read = || granting(SessionPermissions::default(), Path::new("*"), PermissionMode::Read);
        for (root, file) in samples(&PRIVATE) {
            assert_eq!(kind_of(&file).map(|(kind, _)| kind), Some(Kind::Private), "{}", file.display());
            assert!(matches!(check("Write", &file, &whole_computer()), PermissionCheckResult::Allowed), "{}", file.display());
            assert!(matches!(check("Write", &file, &SessionPermissions::default()), PermissionCheckResult::NeedsPrompt(_)));
            assert!(matches!(check("Read", &file, &whole_computer()), PermissionCheckResult::Allowed), "{}", file.display());
            assert!(matches!(check("Read", &file, &everywhere_read()), PermissionCheckResult::NeedsPrompt(_)), "{}", file.display());
            let named = granting(everywhere_read(), &root, PermissionMode::Read);
            assert!(matches!(check("Read", &file, &named), PermissionCheckResult::Allowed), "{}", file.display());
        }
    }

    /// The source a lock reads: a production file with its `#[cfg(test)]`
    /// items left out.
    fn production_source(path: &Path) -> String {
        let mut source = std::fs::read_to_string(path).unwrap();
        while let Some(at) = source.find("#[cfg(test)]") {
            let rest = &source[at..];
            let end = match (rest.find('{'), rest.find(';')) {
                (_, Some(semi)) if rest.find('{').is_none_or(|open| semi < open) => at + semi + 1,
                (Some(open), _) => {
                    let mut depth = 0;
                    let mut end = source.len();
                    for (i, c) in rest[open..].char_indices() {
                        match c {
                            '{' => depth += 1,
                            '}' => depth -= 1,
                            _ => {}
                        }
                        if depth == 0 {
                            end = at + open + i + 1;
                            break;
                        }
                    }
                    end
                }
                _ => source.len(),
            };
            source.replace_range(at..end, "");
        }
        source
    }

    fn is_test_file(path: &Path) -> bool {
        let name = path.file_name().unwrap().to_string_lossy();
        name.ends_with("tests.rs") || path.components().any(|c| c.as_os_str() == "tests")
    }

    fn naming(dir: &Path, names: &[&str], found: &mut Vec<String>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                naming(&path, names, found);
                continue;
            }
            if path.extension().is_none_or(|ext| ext != "rs") || is_test_file(&path) || path.ends_with("permission/sensitive.rs") {
                continue;
            }
            let source = production_source(&path);
            for name in names.iter().filter(|name| source.contains(&format!("\"{name}\""))) {
                found.push(format!("{}: {name}", path.display()));
            }
        }
    }

    /// No production code but this file lists a protected place: a second
    /// list would let one path drift from the other. Names that are only
    /// policy (a path under the home folder, a folder name with a dot) are
    /// held across the engine and the server; Linggen's own files, whose
    /// stores name them too, across the gate and the tools.
    #[test]
    fn protected_names_are_listed_in_one_place() {
        let policy: Vec<&str> = PLACE_LISTS
            .iter()
            .flat_map(|places| places.under_home.iter().chain(places.named))
            .copied()
            .filter(|name| name.contains(['.', '/']))
            .collect();
        let own: Vec<&str> = SECRET_FILES.iter().chain(CONTROL_FILES).copied().collect();
        let engine = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut found = Vec::new();
        naming(&engine, &policy, &mut found);
        naming(&engine.join("../../../src"), &policy, &mut found);
        naming(&engine.join("engine/permission"), &own, &mut found);
        naming(&engine.join("engine/tools"), &own, &mut found);
        assert!(found.is_empty(), "protected places named outside sensitive.rs: {found:#?}");
    }

    #[test]
    fn the_lock_sees_a_second_list_and_skips_tests() {
        let dir = tempfile::tempdir_in(dirs::home_dir().unwrap()).unwrap();
        std::fs::write(dir.path().join("gate.rs"), "const MINE: &[&str] = &[\".git-credentials\"];\n").unwrap();
        std::fs::write(dir.path().join("other.rs"), "fn f() {}\n#[cfg(test)]\nmod t { fn g() { let _ = \".git-credentials\"; } }\n").unwrap();
        let mut found = Vec::new();
        naming(dir.path(), &[".git-credentials"], &mut found);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].contains("gate.rs"));
    }

    /// The home's table: one row per name, each one top-level entry, none
    /// a secret, a control file or `config/` (those are decided before it);
    /// what it does not name stays asked.
    #[test]
    fn the_linggen_home_table_names_each_entry_once() {
        let home = crate::paths::linggen_home();
        let mut names: Vec<&str> = HOME_ENTRIES.iter().map(|(name, _)| *name).collect();
        let count = names.len();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), count, "a name listed twice");
        for (name, part) in HOME_ENTRIES {
            assert!(!name.contains('/') && !name.is_empty(), "{name}");
            let sample = home.join(name.replace('*', "x"));
            assert_eq!(kind_of(&sample).map(|(kind, _)| kind), Some(Kind::LinggenHome(*part)), "{name}");
            assert!(home_entry_is_listed(&name.replace('*', "x")), "{name}");
        }
        for entry in ["credentials.json", "credentials.json.bak-1", "people.json", "config", "accounts"] {
            assert!(home_entry_is_listed(entry), "{entry}");
        }
        assert_eq!(kind_of(&home.join("something-new/x")).map(|(kind, _)| kind), Some(Kind::LinggenHome(Part::Asked)));
        assert!(!home_entry_is_listed("something-new"));
        assert!(!home_entry_is_listed("skills/x"), "one entry, not a path");
    }

    /// The lists split today's one list without losing or adding a place.
    #[test]
    fn the_two_lists_hold_every_place_once() {
        let mut all: Vec<&str> = PLACE_LISTS.iter().flat_map(|p| p.under_home.iter().chain(p.named)).copied().collect();
        let count = all.len();
        all.sort_unstable();
        all.dedup();
        assert_eq!(all.len(), count, "a place in both lists");
        assert_eq!(count, 43 + 6, "43 folders under home, 6 protected names");
    }
}
