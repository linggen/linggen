use super::model::{PathMode, PermissionMode};
use crate::util::default_true;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use tracing::warn;

/// Per-session permission state, persisted to `permission.json`, for one
/// place of the session (`turn_place`): its own place's grants are the
/// file's `path_modes`, as they always were; another place's are under
/// `places.<key>` ([`SessionPermissions::load_at`]).
///
/// `path_modes[]` is the place's entire grant table — only explicit user
/// approvals (mode upgrade prompts), mission frontmatter, and skill
/// frontmatter write to it. `interactive` is metadata: false for mission and
/// proxy-consumer sessions so the engine pauses or fails instead of trying
/// to prompt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionPermissions {
    #[serde(default)]
    pub path_modes: Vec<PathMode>,
    /// True for normal user sessions (prompt on permission-needed). False for
    /// mission and proxy-consumer sessions (pause/fail; never prompt).
    #[serde(default = "default_true")]
    pub interactive: bool,
    /// A non-interactive session whose caller answers permission requests
    /// (an MCP `agent_run` delegate): an action beyond the grants waits for
    /// the caller's decision instead of being refused at once.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ask_caller: bool,
    /// The session's own folder (`sessions/<id>/`): readable without a
    /// grant — its background tasks' logs live there. Never saved; set by
    /// [`SessionPermissions::load`] from where the file lives.
    #[serde(skip)]
    pub own_dir: Option<PathBuf>,
    /// The place these grants are, when it is not the session's own: its key
    /// (`TurnPlace::key`). Never saved as a field; it names the slot of the
    /// file the grants are read from and saved to.
    #[serde(skip)]
    pub place: Option<String>,
}

impl Default for SessionPermissions {
    fn default() -> Self {
        Self {
            path_modes: Vec::new(),
            interactive: true,
            ask_caller: false,
            own_dir: None,
            place: None,
        }
    }
}

/// `permission.json` as it is on disk: the session's own place's state at
/// the top, as before places, and every other place's grants by its key.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct PermissionFile {
    #[serde(flatten)]
    own: SessionPermissions,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    places: BTreeMap<String, Vec<PathMode>>,
}

/// The slot of a run's grants while a person holds its session; like
/// `turn_place::HOME_KEY`, no skill's name.
const RUN_KEY: &str = ":run";
/// The slot of the person's grants while the run goes on again.
const PERSON_KEY: &str = ":person";

/// Rewrite `{session_dir}/permission.json` under its lock: `change` is given
/// the file as it is (`None`: not there yet).
fn rewrite<R>(
    session_dir: &Path,
    change: impl FnOnce(Option<PermissionFile>) -> (PermissionFile, R),
) -> io::Result<R> {
    fs::create_dir_all(session_dir)?;
    // Lock a separate inode: the permission file itself is replaced.
    let lock = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(session_dir.join("permission.lock"))?;
    lock.lock()?;
    let path = session_dir.join("permission.json");
    let file = match fs::read_to_string(&path) {
        Ok(text) => Some(serde_json::from_str(&text).map_err(io::Error::other)?),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    let (file, out) = change(file);
    let mut temp = tempfile::NamedTempFile::new_in(session_dir)?;
    serde_json::to_writer_pretty(&mut temp, &file).map_err(io::Error::other)?;
    temp.flush()?;
    temp.persist(&path)?;
    Ok(out)
}

impl PermissionFile {
    /// `place`'s view of the file: its grants, with the session's flags.
    fn view(mut self, place: Option<&str>) -> SessionPermissions {
        let Some(key) = place else {
            return self.own;
        };
        SessionPermissions {
            path_modes: self.places.remove(key).unwrap_or_default(),
            place: Some(key.to_string()),
            ..self.own
        }
    }

    /// The file with `perms` written into its place's slot; a place other
    /// than the session's own leaves the top as it was.
    fn with(mut self, perms: &SessionPermissions) -> Self {
        match perms.place.as_deref() {
            None => {
                self.own = SessionPermissions {
                    place: None,
                    ..perms.clone()
                }
            }
            Some(key) => {
                self.places
                    .insert(key.to_string(), perms.path_modes.clone());
            }
        }
        self
    }
}

impl SessionPermissions {
    /// Load the session's own place's grants from
    /// `{session_dir}/permission.json`. Returns default if missing.
    /// Tolerates legacy fields (`policy`, `locked`, `allows`, `denied_sigs`)
    /// — they're ignored, which is the migration.
    pub fn load(session_dir: &Path) -> Self {
        Self::load_at(session_dir, None)
    }

    /// Load the grants of `place` (a key, `None` for the session's own
    /// place). A file written before places holds only the session's own.
    pub fn load_at(session_dir: &Path, place: Option<&str>) -> Self {
        Self {
            own_dir: Some(session_dir.to_path_buf()),
            ..Self::read_file(session_dir).view(place)
        }
    }

    fn read_file(session_dir: &Path) -> PermissionFile {
        let file = session_dir.join("permission.json");
        if !file.exists() {
            return PermissionFile::default();
        }
        match fs::read_to_string(&file) {
            Ok(content) => Self::parse(&content).unwrap_or_default(),
            Err(e) => {
                warn!("Failed to read session permission.json: {}", e);
                PermissionFile::default()
            }
        }
    }

    fn parse(content: &str) -> Option<PermissionFile> {
        serde_json::from_str::<PermissionFile>(content)
            .map_err(|e| warn!("Failed to parse session permission.json: {}", e))
            .ok()
    }

    /// The grant table of `place` saved in `{session_dir}/permission.json`,
    /// or `None` when there is no readable file — a caller keeps what it
    /// holds rather than mistaking a missing or broken file for "no grants".
    pub fn read_path_modes(session_dir: &Path, place: Option<&str>) -> Option<Vec<PathMode>> {
        let content = fs::read_to_string(session_dir.join("permission.json")).ok()?;
        Self::parse(&content).map(|file| file.view(place).path_modes)
    }

    /// Save to `{session_dir}/permission.json`, into this place's slot: the
    /// other places' grants in the file are kept.
    pub fn save(&self, session_dir: &Path) {
        if let Err(e) = self.try_save(session_dir) {
            warn!("Failed to write session permission.json: {}", e);
        }
    }

    /// Persist an approval, reporting failure to the caller before it is used.
    pub fn try_save(&self, session_dir: &Path) -> io::Result<()> {
        self.edit_saved(session_dir, |saved| *saved = self.clone())
            .map(drop)
    }

    /// Apply a change to the latest grants of this place, returning them only
    /// once the new file is in place. A new file starts with this view.
    pub fn edit_saved(&self, session_dir: &Path, edit: impl FnOnce(&mut Self)) -> io::Result<Self> {
        rewrite(session_dir, |file| {
            let (file, mut saved) = match file {
                Some(file) => {
                    let saved = file.clone().view(self.place.as_deref());
                    (file, saved)
                }
                None => (PermissionFile::default(), self.clone()),
            };
            saved.own_dir = Some(session_dir.to_path_buf());
            edit(&mut saved);
            (file.with(&saved), saved)
        })
    }

    /// The person takes a run's session over (`session_spec::hands`): the
    /// run's grants are laid aside under [`RUN_KEY`], and the session's own
    /// are the person's — theirs from before, or none yet — and ask them.
    pub fn lay_the_runs_aside(session_dir: &Path) -> io::Result<()> {
        rewrite(session_dir, |file| {
            let mut file = file.unwrap_or_default();
            if !file.places.contains_key(RUN_KEY) {
                let theirs = file.places.remove(PERSON_KEY).unwrap_or_default();
                let runs = std::mem::replace(&mut file.own.path_modes, theirs);
                file.places.insert(RUN_KEY.into(), runs);
                file.own.interactive = true;
                file.own.ask_caller = false;
            }
            (file, ())
        })
    }

    /// A delegated run goes on in its session: its own grants again, and its
    /// caller answers beyond them. What the person allowed waits for them
    /// under [`PERSON_KEY`]; none of it reaches the run.
    pub fn take_the_runs_up(session_dir: &Path) -> io::Result<()> {
        rewrite(session_dir, |file| {
            let mut file = file.unwrap_or_default();
            if let Some(runs) = file.places.remove(RUN_KEY) {
                let theirs = std::mem::replace(&mut file.own.path_modes, runs);
                file.places.insert(PERSON_KEY.into(), theirs);
                file.own.interactive = false;
                file.own.ask_caller = true;
            }
            (file, ())
        })
    }

    /// [`Self::set_path_mode`] from a skill's `permission:` block
    /// (`PathMode::declared`).
    pub(crate) fn declare_path_mode(&mut self, path: &str, mode: PermissionMode) {
        self.set_path_mode(path, mode);
        if let Some(written) = self.path_modes.last_mut() {
            written.declared = true;
        }
    }

    /// Add or update a path-mode grant. If a grant for the exact path exists, update it.
    /// Prunes child entries that are now redundant or that conflict with a downgrade.
    pub fn set_path_mode(&mut self, path: &str, mode: PermissionMode) {
        // A session-wide change replaces all prior, more-specific grants.
        // Later concrete grants may still override this baseline.
        if path == "*" {
            self.path_modes.clear();
            self.path_modes.push(PathMode {
                path: path.to_string(),
                mode,
                declared: false,
            });
            return;
        }
        let path = super::model::normalize_path(path);
        self.path_modes.retain(|pm| {
            pm.path == "*" || !Path::new(&super::model::normalize_path(&pm.path)).starts_with(&path)
        });
        self.path_modes.push(PathMode {
            path,
            mode,
            declared: false,
        });
    }

    /// Take back the grant written for exactly `path` (as it is kept: the
    /// person removes a row of the list they were shown). Nothing else
    /// changes: a narrower grant it had replaced stays gone, and what the
    /// path falls back to is the next grant that covers it, else chat.
    /// True when a grant was removed.
    pub fn remove_path_mode(&mut self, path: &str) -> bool {
        let before = self.path_modes.len();
        self.path_modes.retain(|pm| pm.path != path);
        self.path_modes.len() != before
    }

    /// A grant a person gives in answer to a question: written like any grant, but it never lowers the folder the
    /// session works in. A read grant on a folder holding it (`~/.linggen` holds a chat's `~/.linggen/workspace`)
    /// would otherwise be more specific than a wider grant (`*` at admin) and pull the session's own folder down to
    /// read. The folder keeps the mode it had, as its own grant.
    pub fn grant_from_answer(&mut self, path: &str, mode: PermissionMode, own_folder: &Path) {
        let before = super::model::effective_mode_for_path(&self.path_modes, own_folder);
        self.set_path_mode(path, mode);
        let Some(before) = before else { return };
        let now = super::model::effective_mode_for_path(&self.path_modes, own_folder);
        if now.is_none_or(|now| now < before) {
            self.set_path_mode(&own_folder.to_string_lossy(), before);
        }
    }
}

#[cfg(test)]
mod changing_hands_tests {
    use super::*;

    /// A run's grants and its caller are laid aside while the person holds the
    /// session, and come back as they were; neither side gets the other's.
    #[test]
    fn a_runs_grants_and_the_persons_never_mix() {
        let dir = tempfile::tempdir().unwrap();
        let mut run = SessionPermissions {
            interactive: false,
            ask_caller: true,
            ..Default::default()
        };
        run.set_path_mode("/run", PermissionMode::Edit);
        run.save(dir.path());
        let paths = |p: &SessionPermissions| {
            p.path_modes
                .iter()
                .map(|m| m.path.clone())
                .collect::<Vec<_>>()
        };

        // Twice: a crash between this file and the session's record repeats it.
        for _ in 0..2 {
            SessionPermissions::lay_the_runs_aside(dir.path()).unwrap();
            let theirs = SessionPermissions::load(dir.path());
            assert!(theirs.interactive && !theirs.ask_caller && theirs.path_modes.is_empty());
        }
        SessionPermissions::default()
            .edit_saved(dir.path(), |p| {
                p.set_path_mode("/theirs", PermissionMode::Admin)
            })
            .unwrap();
        for _ in 0..2 {
            SessionPermissions::take_the_runs_up(dir.path()).unwrap();
            let again = SessionPermissions::load(dir.path());
            assert!(!again.interactive && again.ask_caller);
            assert_eq!(paths(&again), ["/run"]);
        }
        SessionPermissions::lay_the_runs_aside(dir.path()).unwrap();
        assert_eq!(paths(&SessionPermissions::load(dir.path())), ["/theirs"]);
    }
}

#[cfg(test)]
mod answer_grant_tests {
    use super::*;

    #[test]
    fn a_removed_grant_is_gone_and_the_rest_stand() {
        let mut perms = SessionPermissions::default();
        perms.set_path_mode("*", PermissionMode::Admin);
        perms.set_path_mode("/w", PermissionMode::Edit);
        let at = |p: &SessionPermissions, path: &str| {
            super::super::model::effective_mode_for_path(&p.path_modes, Path::new(path))
        };
        assert!(!perms.remove_path_mode("/nowhere"));
        assert!(perms.remove_path_mode("*"));
        assert_eq!(perms.path_modes.len(), 1);
        assert_eq!(at(&perms, "/elsewhere"), None);
        assert_eq!(at(&perms, "/w/x"), Some(PermissionMode::Edit));
        assert!(perms.remove_path_mode("/w"));
        assert!(perms.path_modes.is_empty());
    }

    #[test]
    fn an_answer_on_a_holding_folder_never_lowers_the_sessions_own_folder() {
        let own = Path::new("/home/u/.linggen/workspace");
        let mut perms = SessionPermissions::default();
        perms.set_path_mode("*", PermissionMode::Admin);
        perms.grant_from_answer("/home/u/.linggen", PermissionMode::Read, own);
        let at =
            |p: &str| super::super::model::effective_mode_for_path(&perms.path_modes, Path::new(p));
        assert_eq!(
            at("/home/u/.linggen/workspace/notes.md"),
            Some(PermissionMode::Admin)
        );
        assert_eq!(at("/home/u/.linggen/memory"), Some(PermissionMode::Read));
        assert_eq!(at("/elsewhere"), Some(PermissionMode::Admin));
    }

    #[test]
    fn an_answer_that_raises_is_written_as_asked() {
        let own = Path::new("/w");
        let mut perms = SessionPermissions::default();
        perms.set_path_mode("/w", PermissionMode::Read);
        perms.grant_from_answer("/w", PermissionMode::Edit, own);
        assert_eq!(
            super::super::model::effective_mode_for_path(&perms.path_modes, own),
            Some(PermissionMode::Edit)
        );
    }
}
