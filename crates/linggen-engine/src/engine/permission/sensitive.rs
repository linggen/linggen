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
    /// The rest of Linggen's home.
    LinggenHome,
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
    Kind::LinggenHome
}

/// What kind of protected place `path` is, and the place: a secret's own
/// file, else the root a read grant must name (the folder of a protected
/// name, a listed folder, Linggen's home, another user's home). The one
/// place that decides it.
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
    for candidate in [path, real.as_path()] {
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
    }
    None
}

/// A protected place, as a read sees it: a secret by its own file, any
/// other kind by the root a grant must name.
pub(super) fn protected(path: &Path) -> Option<Protected> {
    let (kind, place) = kind_of(path)?;
    Some(match kind {
        Kind::Secret => Protected::Secret(place),
        Kind::Control | Kind::Config | Kind::LinggenHome | Kind::Credential | Kind::Private | Kind::OtherHome => {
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
        Kind::LinggenHome | Kind::Private | Kind::OtherHome => None,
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

    /// Reads as before: `*` does not open a protected place, a grant naming it does.
    fn reads_as_before(root: &Path, file: &Path) {
        assert!(matches!(check("Read", file, &whole_computer()), PermissionCheckResult::NeedsPrompt(_)), "{}", file.display());
        let named = granting(whole_computer(), root, PermissionMode::Read);
        assert!(matches!(check("Read", file, &named), PermissionCheckResult::Allowed), "{}", file.display());
    }

    /// Each credential place: a write is asked once under admin on all
    /// directories and under a grant naming it; a read is as before.
    #[test]
    fn every_credential_place_asks_once_for_a_write() {
        for (root, file) in samples(&CREDENTIAL) {
            assert_eq!(kind_of(&file).map(|(kind, _)| kind), Some(Kind::Credential), "{}", file.display());
            let named = granting(whole_computer(), &root, PermissionMode::Admin);
            for perms in [whole_computer(), named] {
                assert!(asked_once(&check("Write", &file, &perms)), "{}", file.display());
            }
            reads_as_before(&root, &file);
        }
    }

    /// Each private place: a write is judged by the grants as before; a
    /// read is as before.
    #[test]
    fn every_private_place_writes_by_the_grants() {
        for (root, file) in samples(&PRIVATE) {
            assert_eq!(kind_of(&file).map(|(kind, _)| kind), Some(Kind::Private), "{}", file.display());
            assert!(matches!(check("Write", &file, &whole_computer()), PermissionCheckResult::Allowed), "{}", file.display());
            assert!(matches!(check("Write", &file, &SessionPermissions::default()), PermissionCheckResult::NeedsPrompt(_)));
            reads_as_before(&root, &file);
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
