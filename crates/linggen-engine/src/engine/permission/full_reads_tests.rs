//! Whole computer at admin (`*` at admin): the owner's own turns read
//! Linggen's own files and his private places with no question; credential
//! places, secrets, the memory store and other sessions still ask; a turn
//! that is not his reads as before (`read_scope::Reader::protection`).

use super::*;
use std::path::{Path, PathBuf};

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
enum Outcome {
    Allow,
    Ask,
    Refuse,
}
use Outcome::*;

fn outcome(result: PermissionCheckResult) -> Outcome {
    match result {
        PermissionCheckResult::Allowed => Allow,
        PermissionCheckResult::NeedsPrompt(_) => Ask,
        PermissionCheckResult::Blocked(_) => Refuse,
    }
}

/// `perms` with one more grant.
fn granting(mut perms: SessionPermissions, path: &str, mode: PermissionMode) -> SessionPermissions {
    perms.set_path_mode(path, mode);
    perms
}

fn whole_computer(mode: PermissionMode) -> SessionPermissions {
    granting(SessionPermissions::default(), "*", mode)
}

/// A file with some text in it, its folders made.
fn file(path: PathBuf) -> PathBuf {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, "fixture\n").unwrap();
    path
}

struct Turn<'a> {
    perms: &'a SessionPermissions,
    origin: ReadOrigin,
    ceiling: Option<PermissionMode>,
    coding: bool,
}

impl Turn<'_> {
    fn read(&self, path: &Path) -> Outcome {
        let cwd = crate::paths::default_workspace();
        outcome(check_permission_at_turn(
            "Read",
            None,
            path.to_str(),
            &cwd,
            self.perms,
            None,
            self.coding,
            self.ceiling,
            self.origin,
            None,
        ))
    }

    fn bash(&self, cmd: &str) -> Outcome {
        let cwd = crate::paths::default_workspace();
        outcome(check_permission_at_turn(
            "Bash",
            Some(cmd),
            None,
            &cwd,
            self.perms,
            None,
            self.coding,
            self.ceiling,
            self.origin,
            None,
        ))
    }
}

fn owner(perms: &SessionPermissions) -> Turn<'_> {
    Turn {
        perms,
        origin: ReadOrigin::LocalOwner,
        ceiling: None,
        coding: false,
    }
}

/// The case that asked (2026-12-16): admin on all directories, the chat in
/// `~/.linggen/workspace`, every read of Linggen's own files asked.
#[test]
fn whole_computer_permission_reads_linggens_own_files_unasked() {
    let home = crate::paths::linggen_home();
    let workspace = crate::paths::default_workspace();
    std::fs::create_dir_all(&workspace).unwrap();
    let skills = tempfile::tempdir_in({
        std::fs::create_dir_all(home.join("skills")).unwrap();
        home.join("skills")
    })
    .unwrap();
    let skill = file(skills.path().join("x/SKILL.md"));
    let logs = tempfile::tempdir_in({
        std::fs::create_dir_all(home.join("logs")).unwrap();
        home.join("logs")
    })
    .unwrap();
    let log = file(logs.path().join("linggen-2026-12-16.log"));
    let mine = tempfile::tempdir_in(&workspace).unwrap();
    let note = file(mine.path().join("notes.md"));
    let perms = whole_computer(PermissionMode::Admin);
    let turn = owner(&perms);
    let mut wrong = Vec::new();
    for (what, got) in [
        ("Read skill", turn.read(&skill)),
        ("Read own folder", turn.read(&note)),
        (
            "ls workspace",
            turn.bash(&format!("ls {}", workspace.display())),
        ),
        ("ls the home", turn.bash(&format!("ls {}", home.display()))),
        ("cat log", turn.bash(&format!("cat {}", log.display()))),
        (
            "cat logs glob",
            turn.bash(&format!("cat {}/*.log", logs.path().display())),
        ),
        (
            "grep -r skills",
            turn.bash(&format!("grep -r fixture {}", skills.path().display())),
        ),
    ] {
        if got != Allow {
            wrong.push(format!("{what}: {got:?}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// What Whole computer at admin still asks for a read, and what it covers.
#[test]
fn whole_computer_permission_still_asks_for_keys_the_store_and_other_sessions() {
    let home = crate::paths::linggen_home();
    let user = dirs::home_dir().unwrap();
    let ssh = tempfile::tempdir_in(&user).unwrap();
    let key = file(ssh.path().join(".ssh/id_ed25519"));
    let memory = tempfile::tempdir_in({
        std::fs::create_dir_all(home.join("memory")).unwrap();
        home.join("memory")
    })
    .unwrap();
    let row = file(memory.path().join("rows.lance"));
    let sessions = tempfile::tempdir_in({
        std::fs::create_dir_all(home.join("sessions")).unwrap();
        home.join("sessions")
    })
    .unwrap();
    let other = file(sessions.path().join("messages.jsonl"));
    let unlisted = tempfile::tempdir_in(home).unwrap();
    let odd = file(unlisted.path().join("x"));
    let mail = tempfile::tempdir_in({
        std::fs::create_dir_all(user.join("Library/Mail")).unwrap();
        user.join("Library/Mail")
    })
    .unwrap();
    let letter = file(mail.path().join("x.emlx"));
    let perms = whole_computer(PermissionMode::Admin);
    let turn = owner(&perms);
    let mut wrong = Vec::new();
    for (what, got, want) in [
        ("cat key", turn.bash(&format!("cat {}", key.display())), Ask),
        ("Read key", turn.read(&key), Ask),
        ("Read memory", turn.read(&row), Ask),
        ("Read another session", turn.read(&other), Ask),
        ("Read unlisted entry", turn.read(&odd), Ask),
        (
            "Read a session's grants",
            turn.read(&sessions.path().join("permission.json")),
            Ask,
        ),
        (
            "Read credentials.json",
            turn.read(&home.join("credentials.json")),
            Ask,
        ),
        ("Read mail", turn.read(&letter), Allow),
        (
            "cat mail",
            turn.bash(&format!("cat {}", letter.display())),
            Allow,
        ),
    ] {
        if got != want {
            wrong.push(format!("{what}: {got:?}, want {want:?}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Only `*` at admin covers a private place: `*` at read or edit, admin on
/// the home folder or on `/`, and `*` at admin lowered to read on a folder
/// holding it all ask, as before.
#[test]
fn only_whole_computer_at_admin_permission_covers_private_places() {
    let user = dirs::home_dir().unwrap();
    let mail = tempfile::tempdir_in({
        std::fs::create_dir_all(user.join("Library/Mail")).unwrap();
        user.join("Library/Mail")
    })
    .unwrap();
    let letter = file(mail.path().join("x.emlx"));
    let lowered = granting(
        whole_computer(PermissionMode::Admin),
        &user.join("Library").to_string_lossy(),
        PermissionMode::Read,
    );
    let on_home = granting(
        SessionPermissions::default(),
        &user.to_string_lossy(),
        PermissionMode::Admin,
    );
    let on_root = granting(SessionPermissions::default(), "/", PermissionMode::Admin);
    for (what, perms) in [
        ("* read", whole_computer(PermissionMode::Read)),
        ("* edit", whole_computer(PermissionMode::Edit)),
        ("~ admin", on_home),
        ("/ admin", on_root),
        ("* admin lowered", lowered),
    ] {
        assert_eq!(owner(&perms).read(&letter), Ask, "{what}");
    }
}

/// A turn that is not the owner's own reads as before under `*` at admin:
/// no standing, a host program's run, or any turn under a ceiling. His
/// phone's words and a task's end (`LocalTask`) are his.
#[test]
fn whole_computer_permission_is_the_owners_turns_alone() {
    let home = crate::paths::linggen_home();
    let user = dirs::home_dir().unwrap();
    let skills = tempfile::tempdir_in({
        std::fs::create_dir_all(home.join("skills")).unwrap();
        home.join("skills")
    })
    .unwrap();
    let skill = file(skills.path().join("SKILL.md"));
    let mail = tempfile::tempdir_in({
        std::fs::create_dir_all(user.join("Library/Mail")).unwrap();
        user.join("Library/Mail")
    })
    .unwrap();
    let letter = file(mail.path().join("x.emlx"));
    let perms = whole_computer(PermissionMode::Admin);
    let turn = |origin, ceiling| Turn {
        perms: &perms,
        origin,
        ceiling,
        coding: false,
    };
    for (what, origin, ceiling, want_skill, want_mail) in [
        ("no standing", ReadOrigin::Other, None, Ask, Ask),
        ("host program", ReadOrigin::LocalDelegate, None, Ask, Ask),
        (
            "under a ceiling",
            ReadOrigin::LocalOwner,
            Some(PermissionMode::Edit),
            Refuse,
            Ask,
        ),
        (
            "his phone / a task",
            ReadOrigin::LocalTask,
            None,
            Allow,
            Allow,
        ),
    ] {
        let t = turn(origin, ceiling);
        assert_eq!(t.read(&skill), want_skill, "{what}: skill");
        assert_eq!(t.read(&letter), want_mail, "{what}: mail");
    }
}

/// A link is judged where it leads as well as where it is: from the chat's
/// own folder into a key folder, the memory store or a secret, it asks.
#[cfg(unix)]
#[test]
fn whole_computer_permission_follows_links_out_of_a_free_folder() {
    let home = crate::paths::linggen_home();
    let user = dirs::home_dir().unwrap();
    let workspace = crate::paths::default_workspace();
    std::fs::create_dir_all(&workspace).unwrap();
    let keys = tempfile::tempdir_in(&user).unwrap();
    file(keys.path().join(".ssh/id_ed25519"));
    let memory = tempfile::tempdir_in({
        std::fs::create_dir_all(home.join("memory")).unwrap();
        home.join("memory")
    })
    .unwrap();
    file(memory.path().join("rows.lance"));
    let links = tempfile::tempdir_in(&workspace).unwrap();
    std::os::unix::fs::symlink(keys.path().join(".ssh"), links.path().join("keys")).unwrap();
    std::os::unix::fs::symlink(memory.path(), links.path().join("store")).unwrap();
    let perms = whole_computer(PermissionMode::Admin);
    let turn = owner(&perms);
    assert_eq!(turn.read(&links.path().join("keys/id_ed25519")), Ask);
    assert_eq!(turn.read(&links.path().join("store/rows.lance")), Ask);
    assert_eq!(
        turn.bash(&format!("cat {}/keys/id_ed25519", links.path().display())),
        Ask
    );
    let back = links.path().join("..").join("..").join("memory");
    assert_eq!(turn.read(&back), Ask, "{}", back.display());
}

/// Linggen's own files read as any folder for the owner's turns: a grant
/// must cover them (`*` at read does); a coding chat with no grant there
/// asks, as before. A host program's run and its `Task` children ask under
/// `*` at read.
#[test]
fn linggens_own_files_need_a_covering_grant_permission() {
    let home = crate::paths::linggen_home();
    let skills = tempfile::tempdir_in({
        std::fs::create_dir_all(home.join("skills")).unwrap();
        home.join("skills")
    })
    .unwrap();
    let skill = file(skills.path().join("SKILL.md"));
    let elsewhere = granting(
        SessionPermissions::default(),
        "/elsewhere",
        PermissionMode::Edit,
    );
    let everywhere = whole_computer(PermissionMode::Read);
    let delegate = ReadStart::HostAtThisMac.standing();
    for (what, perms, origin, coding, want) in [
        (
            "owner, coding, no grant there",
            &elsewhere,
            ReadOrigin::LocalOwner,
            true,
            Ask,
        ),
        (
            "owner, * read",
            &everywhere,
            ReadOrigin::LocalOwner,
            false,
            Allow,
        ),
        ("host program, * read", &everywhere, delegate, true, Ask),
        (
            "its Task child, * read",
            &everywhere,
            ReadStart::TaskChild(delegate).standing(),
            true,
            Ask,
        ),
        (
            "its later turn, * read",
            &everywhere,
            ReadStart::Unattended(delegate).standing(),
            true,
            Ask,
        ),
    ] {
        let turn = Turn {
            perms,
            origin,
            ceiling: None,
            coding,
        };
        assert_eq!(turn.read(&skill), want, "{what}");
    }
}
