//! An agent's writes into the places Linggen keeps for itself and for keys
//! (`sensitive::on_write`): Linggen's control files are refused in every
//! mode, its config folder and credential places are asked once, whatever
//! the grants — admin on all directories included. Everything else is
//! judged by the grants as before, and reads are unchanged.

use super::*;
use std::path::{Path, PathBuf};

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
enum Outcome {
    Allow,
    /// Asked with a grant offered, as any action beyond the grants is.
    Ask,
    /// Asked for this one action: allow once or deny, no grant offered.
    AskOnce,
    Refuse,
}
use Outcome::*;

fn outcome(result: PermissionCheckResult) -> Outcome {
    match result {
        PermissionCheckResult::Allowed => Allow,
        PermissionCheckResult::Blocked(_) => Refuse,
        PermissionCheckResult::NeedsPrompt(PromptKind::ExceedsCeiling { once: Some(_), directories, .. }) => {
            assert!(directories.is_empty(), "a once-ask offers no grant: {directories:?}");
            AskOnce
        }
        PermissionCheckResult::NeedsPrompt(_) => Ask,
    }
}

/// `perms` with one more grant.
fn granting(mut perms: SessionPermissions, path: &Path, mode: PermissionMode) -> SessionPermissions {
    perms.set_path_mode(&path.to_string_lossy(), mode);
    perms
}

/// Admin on all directories: the owner's "Whole computer" at admin.
fn whole_computer() -> SessionPermissions {
    granting(SessionPermissions::default(), Path::new("*"), PermissionMode::Admin)
}

fn work() -> tempfile::TempDir {
    tempfile::tempdir_in(dirs::home_dir().unwrap()).unwrap()
}

fn at(tool: &str, cmd: Option<&str>, file: Option<&Path>, cwd: &Path, perms: &SessionPermissions, coding: bool) -> Outcome {
    let file = file.map(|f| f.to_string_lossy().into_owned());
    outcome(check_permission_at_turn(tool, cmd, file.as_deref(), cwd, perms, None, coding,
        None, ReadOrigin::LocalOwner, None))
}

/// Every way of writing `target` the gate can see: the file tools, a
/// redirect, an append, a move onto it, `tee`.
fn every_write(target: &Path, cwd: &Path, perms: &SessionPermissions) -> Vec<(String, Outcome)> {
    let t = target.display();
    let mut out = Vec::new();
    for coding in [false, true] {
        out.push((format!("Write (coding {coding})"), at("Write", None, Some(target), cwd, perms, coding)));
        out.push((format!("Edit (coding {coding})"), at("Edit", None, Some(target), cwd, perms, coding)));
        for cmd in [
            format!("echo x > {t}"),
            format!("echo x >> {t}"),
            format!("echo x >{t}"),
            format!("mv {}/new.json {t}", cwd.display()),
            format!("cp {}/new.json {t}", cwd.display()),
            format!("echo x | tee {t}"),
            format!("rm {t}"),
            format!("sed -i '' s/a/b/ {t}"),
        ] {
            out.push((format!("{cmd} (coding {coding})"), at("Bash", Some(&cmd), None, cwd, perms, coding)));
        }
    }
    out
}

/// The people file (`server::people`), named once here.
const PEOPLE: &str = "people.json";

fn control_files() -> Vec<PathBuf> {
    let home = crate::paths::linggen_home();
    vec![
        home.join("sessions/0f3c2a9e-write-guard/permission.json"),
        home.join(PEOPLE),
        home.join("paired-devices.json"),
        home.join("accounts/home.json"),
    ]
}

#[test]
fn an_agent_never_writes_linggens_control_files() {
    let wd = work();
    for perms in [whole_computer(), SessionPermissions::default()] {
        for file in control_files() {
            for (how, got) in every_write(&file, wd.path(), &perms) {
                assert_eq!(got, Refuse, "{how}");
            }
        }
    }
}

/// A control file in a folder the shell moved to: the relative name is
/// the file it reaches.
#[test]
fn a_relative_write_after_cd_reaches_the_control_file() {
    let wd = work();
    let home = crate::paths::linggen_home();
    std::fs::create_dir_all(home).unwrap();
    let cmd = format!("cd {} && echo x > {PEOPLE}", home.display());
    assert_eq!(at("Bash", Some(&cmd), None, wd.path(), &whole_computer(), false), Refuse);
}

#[test]
fn a_write_to_linggens_config_is_asked_once() {
    let wd = work();
    let file = crate::paths::config_dir().join("linggen.runtime.toml");
    let named = granting(SessionPermissions::default(), &crate::paths::config_dir(), PermissionMode::Admin);
    for (how, got) in every_write(&file, wd.path(), &named) {
        assert_eq!(got, AskOnce, "{how}");
    }
    for (how, got) in every_write(&file, wd.path(), &whole_computer()) {
        assert_eq!(got, Allow, "full access: {how}");
    }
}

#[test]
fn a_write_to_a_credential_place_is_asked_once() {
    let wd = work();
    let home = dirs::home_dir().unwrap();
    let ssh = home.join(".ssh");
    let named = granting(SessionPermissions::default(), &home, PermissionMode::Admin);
    for file in [ssh.join("authorized_keys"), home.join(".git-credentials"), home.join(".aws/credentials")] {
        for (how, got) in every_write(&file, wd.path(), &named) {
            assert_eq!(got, AskOnce, "{}: {how}", file.display());
        }
        for (how, got) in every_write(&file, wd.path(), &whole_computer()) {
            assert_eq!(got, Allow, "full access {}: {how}", file.display());
        }
    }
}

/// A backup of a Linggen secret is a secret: below full access its read is
/// the owner's typing alone, and no agent ever writes it.
#[test]
fn a_backup_of_a_secret_is_a_secret() {
    let wd = work();
    let home = crate::paths::linggen_home();
    let everywhere_read = granting(SessionPermissions::default(), Path::new("*"), PermissionMode::Read);
    for name in ["credentials.json.bak-20261201", "account.toml.old", "paired-devices.json.bak-x"] {
        let file = home.join(name);
        let read = |origin, perms: &SessionPermissions| outcome(check_permission_at_turn("Read", None,
            Some(file.to_str().unwrap()), wd.path(), perms, None, false, None, origin, None));
        assert_eq!(read(ReadOrigin::LocalTask, &everywhere_read), Refuse, "{name}: not the owner's typing");
        let unattended = SessionPermissions { interactive: false, ..everywhere_read.clone() };
        assert_eq!(read(ReadOrigin::LocalOwner, &unattended), Refuse, "{name}: nobody to ask");
        assert_ne!(read(ReadOrigin::LocalOwner, &everywhere_read), Allow, "{name}: `*` at read never names a secret");
        assert_eq!(read(ReadOrigin::LocalOwner, &whole_computer()), Allow, "{name}: full access reads");
        assert_eq!(read(ReadOrigin::LocalTask, &whole_computer()), Allow, "{name}: full access reads from LocalTask");
        assert_eq!(at("Write", None, Some(&file), wd.path(), &whole_computer(), false), Refuse, "{name}");
    }
}

/// What is not protected is judged by the grants, as before.
#[test]
fn ordinary_writes_are_judged_by_the_grants() {
    let wd = work();
    let project = wd.path().join("project");
    std::fs::create_dir_all(&project).unwrap();
    let folder = granting(SessionPermissions::default(), &project, PermissionMode::Edit);
    let file = project.join("notes.txt");
    let workspace = crate::paths::default_workspace().join("draft.md");
    let pictures = dirs::home_dir().unwrap().join("Pictures/copy.jpg");
    for (perms, path, want) in [
        (&whole_computer(), &file, Allow),
        (&folder, &file, Allow),
        (&SessionPermissions::default(), &file, Ask),
        (&whole_computer(), &workspace, Allow),
        (&whole_computer(), &pictures, Allow),
    ] {
        assert_eq!(at("Write", None, Some(path), &project, perms, false), want, "{}", path.display());
        let cmd = format!("echo x > {}", path.display());
        assert_eq!(at("Bash", Some(&cmd), None, &project, perms, false), want, "{cmd}");
    }
}

/// A command that only reads a control file into a file of its own writes
/// only its own file.
#[test]
fn reading_a_control_file_out_is_not_a_write_to_it() {
    let wd = work();
    let people = crate::paths::linggen_home().join(PEOPLE);
    let out = wd.path().join("people-copy.json");
    for cmd in [
        format!("cat {} > {}", people.display(), out.display()),
        format!("wc -l < {}", people.display()),
        format!("cp {} {}", people.display(), out.display()),
    ] {
        assert_ne!(at("Bash", Some(&cmd), None, wd.path(), &whole_computer(), false), Refuse, "{cmd}");
    }
}

/// Reads of protected places: a named grant opens them; `*` at admin opens
/// all of them for the owner's own turns (`full_reads_tests`).
#[test]
fn reads_of_protected_places_are_unchanged() {
    let wd = work();
    let home = dirs::home_dir().unwrap();
    let everywhere_read = granting(SessionPermissions::default(), Path::new("*"), PermissionMode::Read);
    for (root, file) in [
        (home.join("Pictures"), home.join("Pictures/a.jpg")),
        (home.join(".ssh"), home.join(".ssh/config")),
        (home.join("Library/Mail"), home.join("Library/Mail/V10/x.emlx")),
    ] {
        assert_eq!(at("Read", None, Some(&file), wd.path(), &whole_computer(), false), Allow, "{}", file.display());
        assert_eq!(at("Read", None, Some(&file), wd.path(), &everywhere_read, false), Ask, "{}", file.display());
        let named = granting(everywhere_read.clone(), &root, PermissionMode::Read);
        assert_eq!(at("Read", None, Some(&file), wd.path(), &named, false), Allow, "{}", file.display());
    }
}

/// A spelling with `..` is the file it reaches, whether or not its folders
/// exist yet.
#[test]
fn a_dotdot_spelling_is_the_file_it_reaches() {
    let wd = work();
    let home = crate::paths::linggen_home();
    let ssh = dirs::home_dir().unwrap().join(".ssh");
    let on_home = granting(SessionPermissions::default(), &dirs::home_dir().unwrap(), PermissionMode::Admin);
    for (file, want) in [
        (home.join("sessions/0f3c2a9e-write-guard/sub/../permission.json"), Refuse),
        (home.join(format!("workspace/../{PEOPLE}")), Refuse),
        (home.join("accounts/someone/../home.json"), Refuse),
        (home.join("workspace/../config/linggen.runtime.toml"), AskOnce),
        (home.join("../.git-credentials"), AskOnce),
        (home.join(format!("../{}/authorized_keys", ssh.file_name().unwrap().to_string_lossy())), AskOnce),
    ] {
        assert_eq!(at("Write", None, Some(&file), wd.path(), &on_home, false), want, "{}", file.display());
        let cmd = format!("echo x > {}", file.display());
        assert_eq!(at("Bash", Some(&cmd), None, wd.path(), &on_home, false), want, "{cmd}");
    }
}

/// A copy or a move into a folder writes the file of the source's name there.
#[test]
fn a_copy_into_a_folder_writes_the_file_of_its_name() {
    let wd = work();
    let home = crate::paths::linggen_home();
    let session = home.join("sessions/0f3c2a9e-write-guard");
    std::fs::create_dir_all(&session).unwrap();
    std::fs::create_dir_all(crate::paths::config_dir()).unwrap();
    let src = wd.path();
    let on_home = granting(SessionPermissions::default(), &dirs::home_dir().unwrap(), PermissionMode::Admin);
    for (cmd, want) in [
        (format!("cp {}/permission.json {}/", src.display(), session.display()), Refuse),
        (format!("mv {}/{PEOPLE} {}", src.display(), home.display()), Refuse),
        (format!("cp -f {}/linggen.toml {}", src.display(), crate::paths::config_dir().display()), AskOnce),
        (format!("cp {}/notes.md {}", src.display(), session.display()), Allow),
    ] {
        assert_eq!(at("Bash", Some(&cmd), None, wd.path(), &on_home, false), want, "{cmd}");
    }
}

/// A program the gate does not know to only read may write what it names:
/// naming a control file to one is refused, a credential place asked below
/// full access.
#[test]
fn an_unknown_program_may_write_what_it_names() {
    let wd = work();
    let people = crate::paths::linggen_home().join(PEOPLE);
    let keys = dirs::home_dir().unwrap().join(".ssh/authorized_keys");
    let on_home = granting(SessionPermissions::default(), &dirs::home_dir().unwrap(), PermissionMode::Admin);
    let run = |cmd: String| at("Bash", Some(&cmd), None, wd.path(), &on_home, false);
    assert_eq!(run(format!("python3 fix.py {}", people.display())), Refuse);
    assert_eq!(run(format!("python3 fix.py {}", keys.display())), AskOnce);
}

/// "Allow" on the once-question of a protected write runs that one write:
/// it writes no grant.
#[test]
fn allow_on_a_protected_write_grants_nothing() {
    let question = build_rule_question("Write ~/.ssh/authorized_keys", &PermissionMode::Edit, "/x/.ssh/authorized_keys");
    let answer = crate::engine::tools::AskUserAnswer { question_index: 0, selected: vec![ALLOW.into()], custom_text: None };
    assert_eq!(parse_permission_answer(&[answer], &question), PermissionAction::AllowOnce);
}
