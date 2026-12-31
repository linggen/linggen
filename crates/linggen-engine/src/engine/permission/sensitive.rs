//! Protected places: what kind of place a path is, decided here once
//! ([`kind_of`]) for the read path ([`protected`]) and the write path
//! ([`on_write`]) alike. No other file lists these names (lock:
//! `write_guard_tests::protected_names_are_listed_in_one_place`).

use super::model::normalize_path;
use std::borrow::Cow;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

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
    ("last-version.json", Part::Engine),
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

#[cfg(unix)]
type FileId = (u64, u64);

#[cfg(unix)]
fn file_id(path: &Path) -> Option<FileId> {
    use std::os::unix::fs::MetadataExt;
    path.metadata().ok().map(|m| (m.dev(), m.ino()))
}

/// Whether a protected place still has the identity the snapshot kept: ext4
/// gives a deleted folder's number to the next one made, and an ordinary
/// project made in that half second was taken for a folder of keys.
#[cfg(unix)]
fn still_has_id(id: FileId, raw: &Path, resolved: &Path) -> bool {
    file_id(raw) == Some(id) || file_id(resolved) == Some(id)
}

fn starts_with_ascii_ci(text: &str, prefix: &str) -> bool {
    text.len() >= prefix.len()
        && text.is_char_boundary(prefix.len())
        && text[..prefix.len()].eq_ignore_ascii_case(prefix)
}

fn ends_with_ascii_ci(text: &str, suffix: &str) -> bool {
    let Some(start) = text.len().checked_sub(suffix.len()) else {
        return false;
    };
    text.is_char_boundary(start) && text[start..].eq_ignore_ascii_case(suffix)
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
        if let (Some(a), Some(b)) = (file_id(a), file_id(b)) {
            return a == b;
        }
    }
    false
}

pub(super) fn within(path: &Path, root: &Path) -> bool {
    path.starts_with(root) || path.ancestors().any(|p| same(p, root))
}

impl Places {
    fn names(&self, component: &str) -> bool {
        self.named.iter().any(|n| component.eq_ignore_ascii_case(n))
            || self.name_prefixes.iter().any(|p| starts_with_ascii_ci(component, p))
            || self.name_suffixes.iter().any(|s| ends_with_ascii_ci(component, s))
    }

    #[cfg(test)]
    fn roots(&self) -> impl Iterator<Item = PathBuf> + '_ {
        dirs::home_dir().into_iter().flat_map(|home| self.under_home.iter().map(move |name| home.join(name)))
    }
}

fn engine_roots() -> [PathBuf; 1] {
    [crate::paths::linggen_home().clone()]
}

#[derive(Clone, Copy)]
enum RootTarget {
    Engine,
    Place(Kind),
}

struct RootEntry {
    target: RootTarget,
    raw: PathBuf,
    resolved: PathBuf,
}

struct SecretBackup {
    prefix: String,
    folder_raw: PathBuf,
    folder_raw_str: String,
    folder_resolved: PathBuf,
    folder_resolved_str: String,
    #[cfg(unix)]
    folder_id: Option<FileId>,
}

struct SecretEntry {
    raw: PathBuf,
    raw_str: String,
    resolved: PathBuf,
    resolved_str: String,
    #[cfg(unix)]
    id: Option<FileId>,
    backup: Option<SecretBackup>,
}

/// Resolved protected roots and their filesystem identities, cached briefly
/// so a walk over thousands of files does not re-canonicalize and re-stat
/// every listed root on every path. Short TTL ensures a root created later
/// is still picked up by identity (direct and symlink paths already match by
/// string immediately).
struct RootsSnapshot {
    home: Option<PathBuf>,
    secrets: Vec<SecretEntry>,
    #[cfg(unix)]
    has_secret_ids: bool,
    roots: Vec<RootEntry>,
    root_strings_lower: HashMap<String, usize>,
    roots_are_clean: bool,
    #[cfg(unix)]
    root_ids: HashMap<FileId, usize>,
}

const ROOTS_CACHE_TTL: Duration = Duration::from_millis(500);

struct CachedRoots {
    home: Option<PathBuf>,
    linggen_home: PathBuf,
    built_at: Instant,
    snapshot: Arc<RootsSnapshot>,
}

static ROOTS_CACHE: Mutex<Option<CachedRoots>> = Mutex::new(None);

fn roots_snapshot() -> Arc<RootsSnapshot> {
    let home = dirs::home_dir();
    let linggen_home = crate::paths::linggen_home().clone();
    let now = Instant::now();
    {
        let guard = ROOTS_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(cached) = guard.as_ref() {
            if cached.home == home
                && cached.linggen_home == linggen_home
                && now.duration_since(cached.built_at) <= ROOTS_CACHE_TTL
            {
                return Arc::clone(&cached.snapshot);
            }
        }
    }
    let snapshot = Arc::new(RootsSnapshot::build(home.clone()));
    let mut guard = ROOTS_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    *guard = Some(CachedRoots {
        home,
        linggen_home,
        built_at: Instant::now(),
        snapshot: Arc::clone(&snapshot),
    });
    snapshot
}

impl RootsSnapshot {
    fn build(home: Option<PathBuf>) -> Self {
        let mut secrets = Vec::new();
        for engine_home in engine_roots() {
            for name in SECRET_FILES {
                let raw = engine_home.join(name);
                let res = resolved(&raw);
                let raw_str = raw.to_string_lossy().into_owned();
                let resolved_str = res.to_string_lossy().into_owned();
                #[cfg(unix)]
                let id = file_id(&raw).or_else(|| file_id(&res));
                let backup = match (raw.file_name(), raw.parent()) {
                    (Some(fname), Some(folder)) => {
                        let folder_raw = folder.to_path_buf();
                        let folder_res = resolved(folder);
                        let folder_raw_str = folder_raw.to_string_lossy().into_owned();
                        let folder_resolved_str = folder_res.to_string_lossy().into_owned();
                        #[cfg(unix)]
                        let folder_id = file_id(&folder_raw).or_else(|| file_id(&folder_res));
                        Some(SecretBackup {
                            prefix: format!("{}.", fname.to_string_lossy().to_ascii_lowercase()),
                            folder_raw,
                            folder_raw_str,
                            folder_resolved: folder_res,
                            folder_resolved_str,
                            #[cfg(unix)]
                            folder_id,
                        })
                    }
                    _ => None,
                };
                secrets.push(SecretEntry {
                    raw,
                    raw_str,
                    resolved: res,
                    resolved_str,
                    #[cfg(unix)]
                    id,
                    backup,
                });
            }
        }
        #[cfg(unix)]
        let has_secret_ids = secrets.iter().any(|s| s.id.is_some());

        let mut roots = Vec::new();
        let mut root_strings_lower = HashMap::new();
        let mut roots_are_clean = true;
        #[cfg(unix)]
        let mut root_ids = HashMap::new();
        let is_clean = |s: &str| {
            !s.contains("//") && !s.contains("/./") && !s.ends_with("/.") && (s == "/" || !s.ends_with('/'))
        };
        let mut push_root = |target: RootTarget, raw: PathBuf| {
            let idx = roots.len();
            let res = resolved(&raw);
            let raw_str = raw.to_string_lossy().into_owned();
            let resolved_str = res.to_string_lossy().into_owned();
            if !is_clean(&raw_str) || !is_clean(&resolved_str) {
                roots_are_clean = false;
            }
            root_strings_lower.entry(raw_str.to_ascii_lowercase()).or_insert(idx);
            if resolved_str != raw_str {
                root_strings_lower.entry(resolved_str.to_ascii_lowercase()).or_insert(idx);
            }
            #[cfg(unix)]
            {
                if let Some(id) = file_id(&raw) {
                    root_ids.entry(id).or_insert(idx);
                }
                if res != raw {
                    if let Some(id) = file_id(&res) {
                        root_ids.entry(id).or_insert(idx);
                    }
                }
            }
            roots.push(RootEntry {
                target,
                raw,
                resolved: res,
            });
        };

        for root in engine_roots() {
            push_root(RootTarget::Engine, root);
        }
        if let Some(ref home_dir) = home {
            for places in PLACE_LISTS {
                for name in places.under_home {
                    push_root(RootTarget::Place(places.kind), home_dir.join(name));
                }
            }
        }

        Self {
            home,
            secrets,
            #[cfg(unix)]
            has_secret_ids,
            roots,
            root_strings_lower,
            roots_are_clean,
            #[cfg(unix)]
            root_ids,
        }
    }
}

/// `path` is a backup beside `secret`: the same folder, a name that is the
/// file's name and a `.` and more.
fn backs_up_entry(path: &Path, real: &Path, secret: &SecretEntry) -> bool {
    let Some(backup) = secret.backup.as_ref() else {
        return false;
    };
    let matches_form = |p: &Path| {
        p.file_name().is_some_and(|n| starts_with_ascii_ci(&n.to_string_lossy(), &backup.prefix))
            && p.parent().is_some_and(|parent| {
                if parent == backup.folder_raw || parent == backup.folder_resolved {
                    return true;
                }
                let parent_str = parent.to_string_lossy();
                if parent_str.eq_ignore_ascii_case(&backup.folder_raw_str)
                    || parent_str.eq_ignore_ascii_case(&backup.folder_resolved_str)
                {
                    return true;
                }
                #[cfg(unix)]
                if backup.folder_id.is_some() && file_id(parent) == backup.folder_id {
                    return true;
                }
                false
            })
    };
    matches_form(path) || (real != path && matches_form(real))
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
    let snapshot = roots_snapshot();
    let path_str = path.to_string_lossy();
    let same_form = real == path;
    let real_str = (!same_form).then(|| real.to_string_lossy());
    #[cfg(unix)]
    let mut path_id: Option<Option<FileId>> = None;
    #[cfg(unix)]
    let mut real_id: Option<Option<FileId>> = None;
    for secret in &snapshot.secrets {
        let str_match = path == secret.raw
            || path_str.eq_ignore_ascii_case(&secret.raw_str)
            || real == secret.resolved
            || real_str.as_deref().unwrap_or(&path_str).eq_ignore_ascii_case(&secret.resolved_str);
        #[cfg(unix)]
        let id_match = !str_match
            && snapshot.has_secret_ids
            && secret.id.is_some()
            && {
                let p_id = *path_id.get_or_insert_with(|| file_id(path));
                let r_id = if same_form {
                    p_id
                } else {
                    *real_id.get_or_insert_with(|| file_id(&real))
                };
                (p_id == secret.id || r_id == secret.id)
                    && secret.id.is_some_and(|id| still_has_id(id, &secret.raw, &secret.resolved))
            };
        #[cfg(not(unix))]
        let id_match = false;
        if str_match || id_match {
            return Some((Kind::Secret, secret.resolved.clone()));
        }
        if backs_up_entry(path, &real, secret) {
            return Some((Kind::Secret, real));
        }
    }
    let mut best = kind_at(path, &snapshot);
    if !same_form {
        if let Some(other) = kind_at(&real, &snapshot) {
            best = match best {
                Some(cur) if cur.0.strictness() <= other.0.strictness() => Some(cur),
                _ => Some(other),
            };
        }
    }
    best
}

/// [`kind_of`] for one form of the path.
fn kind_at(candidate: &Path, snapshot: &RootsSnapshot) -> Option<(Kind, PathBuf)> {
    let ancestors: Vec<(&Path, Cow<'_, str>)> = candidate
        .ancestors()
        .map(|p| (p, p.to_string_lossy()))
        .collect();
    for &(ancestor, _) in &ancestors {
        let Some(name) = ancestor.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if let Some(places) = PLACE_LISTS.iter().find(|places| places.names(name)) {
            return Some((places.kind, resolved(ancestor)));
        }
    }
    let candidate_str = candidate.to_string_lossy();
    let needs_starts_with = !snapshot.roots_are_clean
        || candidate_str.contains("//")
        || candidate_str.contains("/./")
        || candidate_str.ends_with("/.")
        || (candidate_str != "/" && candidate_str.ends_with('/'));
    let mut string_hit: Option<usize> = None;
    for (_, p_str) in &ancestors {
        if let Some(&idx) = snapshot.root_strings_lower.get(&p_str.to_ascii_lowercase()) {
            if string_hit.is_none_or(|b| idx < b) {
                string_hit = Some(idx);
                if idx == 0 {
                    break;
                }
            }
        }
    }
    if needs_starts_with && string_hit != Some(0) {
        let limit = string_hit.unwrap_or(snapshot.roots.len());
        if let Some(idx) = snapshot.roots[..limit].iter().position(|root| {
            candidate.starts_with(&root.raw) || candidate.starts_with(&root.resolved)
        }) {
            string_hit = Some(idx);
        }
    }
    let id_hit = {
        #[cfg(unix)]
        {
            if string_hit == Some(0) || snapshot.root_ids.is_empty() {
                None
            } else {
                let limit = string_hit.unwrap_or(usize::MAX);
                let mut best: Option<usize> = None;
                for &(ancestor, _) in &ancestors {
                    if let Some(id) = file_id(ancestor) {
                        if let Some(&idx) = snapshot.root_ids.get(&id) {
                            let root = &snapshot.roots[idx];
                            if idx < limit
                                && best.is_none_or(|b| idx < b)
                                && still_has_id(id, &root.raw, &root.resolved)
                            {
                                best = Some(idx);
                                if idx == 0 {
                                    break;
                                }
                            }
                        }
                    }
                }
                best
            }
        }
        #[cfg(not(unix))]
        {
            None
        }
    };
    let hit = match (string_hit, id_hit) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    };
    if let Some(idx) = hit {
        let root = &snapshot.roots[idx];
        let kind = match root.target {
            RootTarget::Engine => engine_kind(candidate, &root.raw),
            RootTarget::Place(kind) => kind,
        };
        return Some((kind, root.resolved.clone()));
    }
    for parent in ["/Users", "/home", "/var/root", "/root"] {
        let parent = Path::new(parent);
        if let Some(root) = ancestors.iter().map(|(p, _)| *p).find(|p| p.parent() == Some(parent)) {
            if snapshot.home.as_ref().is_none_or(|home| !within(home, root)) {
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

    /// A place's kept number counts only while the place still has it.
    #[cfg(unix)]
    #[test]
    fn a_number_a_deleted_place_had_names_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let (keys, project) = (dir.path().join("keys"), dir.path().join("project"));
        std::fs::create_dir(&keys).unwrap();
        let kept = file_id(&keys).unwrap();
        assert!(still_has_id(kept, &keys, &keys));
        // The number moves to an ordinary folder, as ext4 hands it on.
        std::fs::rename(&keys, &project).unwrap();
        assert_eq!(file_id(&project), Some(kept));
        assert!(!still_has_id(kept, &keys, &keys));
    }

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

    /// Reference uncached implementation of `kind_of`, used to lock that the
    /// cached snapshot + single-stat ancestor check returns the exact same
    /// answer for every path shape.
    fn reference_kind_of(path: &Path) -> Option<(Kind, PathBuf)> {
        fn ref_backs_up(path: &Path, real: &Path, file: &Path) -> bool {
            let (Some(name), Some(folder)) = (file.file_name(), file.parent()) else {
                return false;
            };
            let prefix = format!("{}.", name.to_string_lossy().to_ascii_lowercase());
            [path, real].into_iter().any(|p| {
                p.file_name().is_some_and(|n| n.to_string_lossy().to_ascii_lowercase().starts_with(&prefix))
                    && p.parent().is_some_and(|parent| same(parent, folder) || same(parent, &resolved(folder)))
            })
        }
        fn ref_kind_at(candidate: &Path) -> Option<(Kind, PathBuf)> {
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
        let real = resolved(path);
        for home in engine_roots() {
            for name in SECRET_FILES {
                let file = home.join(name);
                if same(path, &file) || same(&real, &resolved(&file)) {
                    return Some((Kind::Secret, resolved(&file)));
                }
                if ref_backs_up(path, &real, &file) {
                    return Some((Kind::Secret, real));
                }
            }
        }
        [ref_kind_at(path), ref_kind_at(&real)].into_iter().flatten().min_by_key(|(kind, _)| kind.strictness())
    }

    #[test]
    fn cached_lookup_matches_uncached_answers() {
        let home = dirs::home_dir().unwrap();
        let linggen = crate::paths::linggen_home();
        let world = tempfile::tempdir_in(&home).unwrap();
        let root = world.path();

        let ordinary = root.join("project/src/main.rs");
        std::fs::create_dir_all(ordinary.parent().unwrap()).unwrap();
        std::fs::write(&ordinary, "fn main() {}\n").unwrap();

        let mail_dir = home.join("Library/Mail");
        let mail_existed = mail_dir.exists();
        std::fs::create_dir_all(&mail_dir).unwrap();
        let mail_file = mail_dir.join("V10/msg.emlx");
        std::fs::create_dir_all(mail_file.parent().unwrap()).unwrap();
        std::fs::write(&mail_file, "mail\n").unwrap();

        let ssh_dir = root.join(".ssh");
        std::fs::create_dir_all(&ssh_dir).unwrap();
        std::fs::write(ssh_dir.join("config"), "Host *\n").unwrap();

        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&mail_dir, root.join("mail-alias")).unwrap();
            std::os::unix::fs::symlink(&ssh_dir, root.join("ssh-alias")).unwrap();
        }

        // Case variant of `/Users/...` (or whatever home starts with) + listed place.
        let lower_mail = PathBuf::from(mail_file.to_string_lossy().to_ascii_lowercase());
        // Missing listed root that does not exist on disk yet.
        let missing_root = home.join("Library/Application Support/Arc");
        assert!(!missing_root.exists(), "fixture assumes Arc root is absent in scratch home");
        let missing_file = missing_root.join("User Data/Cookies");

        let mut cases: Vec<PathBuf> = vec![
            ordinary.clone(),
            mail_file.clone(),
            lower_mail,
            mail_dir.join("./V10/msg.emlx"),
            PathBuf::from(format!("{}/", mail_dir.display())),
            root.join(".SSH/config"),
            root.join(".ENV.local"),
            root.join("project/../.ssh/authorized_keys"),
            linggen.join("workspace/../people.json"),
            linggen.join("workspace/../config/linggen.runtime.toml"),
            linggen.join("workspace/../credentials.json"),
            linggen.join("credentials.json.bak-20261201"),
            linggen.join("account.toml.old"),
            linggen.join("push/state.json.bak"),
            missing_file.clone(),
            PathBuf::from("/Users/someone-else-not-owner/notes.txt"),
        ];
        #[cfg(unix)]
        {
            cases.push(root.join("mail-alias/V10/msg.emlx"));
            cases.push(root.join("ssh-alias/config"));
        }

        for path in &cases {
            let want = reference_kind_of(path);
            let got = kind_of(path);
            assert_eq!(got, want, "kind_of mismatch for {}", path.display());

            let want_protected = want.clone().map(|(kind, place)| match kind {
                Kind::Secret => Protected::Secret(place),
                _ => Protected::Place(place),
            });
            assert_eq!(protected(path), want_protected, "protected mismatch for {}", path.display());

            let want_on_write = {
                let answers = [path.to_path_buf(), resolved(path)]
                    .map(|p| reference_kind_of(&p).and_then(|(kind, _)| write_rule(kind)));
                let refused = answers.iter().flatten().find(|rule| matches!(rule, OnWrite::Refuse(_)));
                refused.or(answers.iter().flatten().next()).copied()
            };
            assert_eq!(on_write(path), want_on_write, "on_write mismatch for {}", path.display());
        }

        // Key concrete sanity assertions on the fixture.
        assert_eq!(kind_of(&ordinary), None);
        assert_eq!(kind_of(&missing_file).map(|(k, _)| k), Some(Kind::Credential));
        assert!(matches!(on_write(&missing_file), Some(OnWrite::AskOnce(_))));
        #[cfg(unix)]
        assert_eq!(kind_of(&root.join("mail-alias/V10/msg.emlx")).map(|(k, _)| k), Some(Kind::Private));

        // A root created after the cache is warm is still caught immediately via
        // direct path and symlink, and via hardlink once the short TTL elapses.
        let late_root = home.join(".pypirc");
        if !late_root.exists() {
            let _ = kind_of(&ordinary); // warm cache while `.pypirc` is absent
            std::fs::write(&late_root, "[pypi]\n").unwrap();
            #[cfg(unix)]
            {
                let sym = root.join("pypirc-sym");
                std::os::unix::fs::symlink(&late_root, &sym).unwrap();
                assert_eq!(kind_of(&late_root).map(|(k, _)| k), Some(Kind::Credential));
                assert_eq!(kind_of(&sym).map(|(k, _)| k), Some(Kind::Credential));

                let hard = root.join("pypirc-hard");
                std::fs::hard_link(&late_root, &hard).unwrap();
                std::thread::sleep(ROOTS_CACHE_TTL + Duration::from_millis(50));
                assert_eq!(kind_of(&hard).map(|(k, _)| k), Some(Kind::Credential));
            }
            let _ = std::fs::remove_file(&late_root);
        }

        if !mail_existed {
            let _ = std::fs::remove_dir_all(&mail_dir);
        }
    }
}
