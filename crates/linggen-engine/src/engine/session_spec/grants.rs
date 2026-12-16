//! A session's preset grants: what it may do without asking, set when it is
//! made — a skill's declared paths, a mission's, an `agent_run` delegate's
//! posture. One function ([`stamp`]) writes them into the session's grant
//! table; every writer goes through it (`lock_tests.rs`).

use super::SessionSpec;
use crate::engine::permission::{
    effective_mode_for_path, Grants, PathMode, PermissionMode, SessionPermissions,
};
use crate::engine::AgentEngine;
use std::path::{Path, PathBuf};

/// The grants a session is made with, in the order they are written: a
/// later path can narrow or replace an earlier one (`set_path_mode`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PresetGrants {
    pub paths: Vec<(String, PermissionMode)>,
    pub covered: Covered,
}

/// What a path already granted at its level gets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Covered {
    /// Written again, as every other path (a mission's, a delegate's).
    #[default]
    Written,
    /// Left as it is: the session's table keeps what the person set under
    /// it (a skill taken up in a person's session).
    Kept,
}

impl PresetGrants {
    /// A skill's declared `permission.paths`, taken up in a person's session.
    pub fn of_skill(perm: &Grants) -> Self {
        Self {
            paths: owned(perm),
            covered: Covered::Kept,
        }
    }

    /// A mission's declared paths, then its skill's: the skill's — the ones
    /// its tools were written against — can narrow a broader mission grant.
    pub fn of_mission(mission: Option<&Grants>, skill: Option<&Grants>) -> Self {
        Self {
            paths: [mission, skill]
                .into_iter()
                .flatten()
                .flat_map(owned)
                .collect(),
            covered: Covered::Written,
        }
    }
}

fn owned(perm: &Grants) -> Vec<(String, PermissionMode)> {
    perm.iter_grants()
        .map(|(path, mode)| (path.to_string(), mode))
        .collect()
}

/// The most a preset grants on every folder (`*`): Whole computer at admin
/// is the person's own choice (the session's permission route or his
/// answer on a card), never a skill's, a mission's or a delegate's.
const MOST_ON_EVERY_FOLDER: PermissionMode = PermissionMode::Edit;

/// Write `grants` into `perms`: whether a path's grant changed.
fn stamp(grants: &PresetGrants, perms: &mut SessionPermissions) -> bool {
    let mut changed = false;
    for (path, mode) in &grants.paths {
        let mode = &if path == "*" { (*mode).min(MOST_ON_EVERY_FOLDER) } else { *mode };
        let current = effective_mode_for_path(&perms.path_modes, Path::new(path));
        match grants.covered {
            Covered::Kept if current == Some(*mode) => continue,
            // A skill's block, beside what the person set in the same table.
            Covered::Kept => perms.declare_path_mode(path, *mode),
            Covered::Written => perms.set_path_mode(path, *mode),
        }
        changed = true;
    }
    changed
}

/// What `perms` would be with `skill`'s declared `permission.paths` stamped
/// on a copy, as taking the skill up stamps them (`PresetGrants::of_skill`)
/// — for one call into the skill's folder from a session that did not take
/// it up. The session's own table is never changed.
pub(crate) fn with_skill_grants(perms: &SessionPermissions, skill: &crate::engine::skill::Skill) -> SessionPermissions {
    let mut copy = perms.clone();
    if let Some(declared) = skill.permission.as_ref() {
        stamp(&PresetGrants::of_skill(declared), &mut copy);
    }
    copy
}

/// The grants Ling's own tools are judged under at an app's place, where she
/// has them beside the app's (`turn_place::toolset`): what the person gave
/// there, and of the app's own block what it says of the app's folders —
/// at most `reach`, never admin. Outside its folders the block is the app's
/// reach, not hers. The session's own table is never changed.
pub(crate) fn beside_the_apps_grants(
    perms: &SessionPermissions,
    app_folders: &[PathBuf],
    reach: PermissionMode,
) -> SessionPermissions {
    let in_app = |path: &str| app_folders.iter().any(|folder| covers(folder, path));
    let mut hers = perms.clone();
    hers.path_modes.retain(|grant| !grant.declared || in_app(&grant.path));
    for grant in hers.path_modes.iter_mut().filter(|grant| grant.declared) {
        grant.mode = grant.mode.min(reach);
    }
    for folder in app_folders {
        let declared = effective_mode_for_path(&perms.path_modes, folder).map(|mode| mode.min(reach));
        if declared > effective_mode_for_path(&hers.path_modes, folder) {
            hers.path_modes.extend(declared.map(|mode| PathMode {
                path: folder.to_string_lossy().into_owned(),
                mode,
                declared: true,
            }));
        }
    }
    hers
}

/// Whether `path` is `folder` or inside it, as a grant on `folder` covers it.
fn covers(folder: &Path, path: &str) -> bool {
    let grant = PathMode {
        path: folder.to_string_lossy().into_owned(),
        mode: PermissionMode::Read,
        declared: true,
    };
    path != "*" && effective_mode_for_path(&[grant], Path::new(path)).is_some()
}

impl SessionSpec {
    /// A session made before any engine runs it (an `agent_run` delegate):
    /// its preset grants on `base`, saved as its `permission.json`.
    pub fn seed(&self, mut base: SessionPermissions, session_dir: &Path) {
        stamp(&self.grants, &mut base);
        base.save(session_dir);
    }
}

impl AgentEngine {
    /// Stamp `grants` on this engine's session permissions (a skill taken
    /// up, a mission entered): whether any changed. The caller saves.
    pub fn stamp_grants(&mut self, grants: &PresetGrants) -> bool {
        stamp(grants, &mut self.session_permissions)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::permission::{apply_grants, PathGrant};

    fn grants(rows: &[(&str, &str)]) -> Grants {
        Grants {
            paths: rows
                .iter()
                .map(|(path, mode)| PathGrant {
                    path: path.to_string(),
                    mode: mode.to_string(),
                })
                .collect(),
            warning: None,
        }
    }

    fn table(perms: &SessionPermissions) -> Vec<(String, PermissionMode)> {
        perms
            .path_modes
            .iter()
            .map(|pm| (pm.path.clone(), pm.mode))
            .collect()
    }

    /// Today's skill writer, as it was before the seam.
    fn skill_rule(perm: &Grants, perms: &mut SessionPermissions) -> bool {
        let mut changed = false;
        for (path, mode) in perm.iter_grants() {
            if effective_mode_for_path(&perms.path_modes, Path::new(path)) != Some(mode) {
                perms.set_path_mode(path, mode);
                changed = true;
            }
        }
        changed
    }

    fn start(rows: &[(&str, PermissionMode)]) -> SessionPermissions {
        let mut perms = SessionPermissions::default();
        for (path, mode) in rows {
            perms.set_path_mode(path, *mode);
        }
        perms
    }

    const CASES: &[&[(&str, &str)]] = &[
        &[],
        &[("~/a", "edit"), ("~/a/b", "edit")],
        &[("~/a/b", "edit"), ("~/a", "edit")],
        &[("~/a", "admin"), ("~/a/b", "read"), ("~/a", "read")],
        &[("*", "read"), ("/w", "edit")],
        &[("~/p", "edit")],
        &[("~/p/sub", "admin")],
    ];

    fn starts() -> Vec<SessionPermissions> {
        use PermissionMode::*;
        vec![
            start(&[]),
            start(&[("~/p", Edit), ("~/p/sub", Admin)]),
            start(&[("*", Read)]),
        ]
    }

    #[test]
    fn a_skills_grants_are_written_as_before() {
        for case in CASES {
            let perm = grants(case);
            for before in starts() {
                let (mut old, mut new) = (before.clone(), before);
                let was = skill_rule(&perm, &mut old);
                let now = stamp(&PresetGrants::of_skill(&perm), &mut new);
                assert_eq!((table(&new), now), (table(&old), was), "{case:?}");
            }
        }
    }

    #[test]
    fn a_missions_grants_are_written_as_before() {
        for mission in CASES {
            for skill in CASES {
                let (m, s) = (grants(mission), grants(skill));
                for before in starts() {
                    let (mut old, mut new) = (before.clone(), before);
                    apply_grants(&m, &mut old);
                    apply_grants(&s, &mut old);
                    stamp(&PresetGrants::of_mission(Some(&m), Some(&s)), &mut new);
                    assert_eq!(table(&new), table(&old), "{mission:?} then {skill:?}");
                }
            }
        }
        let none = PresetGrants::of_mission(None, None);
        assert!(none.paths.is_empty());
    }

    /// Whole computer at admin is the person's own choice: a skill's or a
    /// mission's `permission:` block, or a delegate's preset, that names
    /// `*` at admin writes it at edit at most.
    #[test]
    fn a_preset_never_writes_whole_computer_at_admin_permission() {
        let block = grants(&[("*", "admin")]);
        let presets = [
            PresetGrants::of_skill(&block),
            PresetGrants::of_mission(Some(&block), None),
            PresetGrants::of_mission(None, Some(&block)),
            PresetGrants { paths: vec![("*".into(), PermissionMode::Admin)], covered: Covered::Written },
        ];
        for preset in presets {
            for before in starts() {
                let mut perms = before;
                stamp(&preset, &mut perms);
                let whole = effective_mode_for_path(&perms.path_modes, Path::new("/anywhere"));
                assert!(whole < Some(PermissionMode::Admin), "{preset:?}: {:?}", table(&perms));
            }
        }
        // A named folder at admin is written as declared.
        let mut perms = SessionPermissions::default();
        stamp(&PresetGrants::of_skill(&grants(&[("/w", "admin")])), &mut perms);
        assert_eq!(table(&perms), vec![("/w".to_string(), PermissionMode::Admin)]);
    }
}
