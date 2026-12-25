//! Permission system — see `doc/permission-spec.md`.
//!
//! State per session: a list of (path, mode) grants. Effective mode for the
//! current cwd is the most-specific matching grant, or `chat` (no tools) if
//! nothing covers it. Reads are gated like writes — there is no "reads are
//! free" carveout. A short hardcoded deny floor blocks the worst foot-guns
//! regardless of mode. No config rule layer.
//!
//! Layers
//! ------
//! - [`classify`] — bash command classification (which tier a command needs).
//! - [`outward`] — commands whose effect leaves the machine: asked whatever
//!   the grants.
//! - [`model`]  — types, path matching, tier mapping,
//!   and `check_permission` (the core decision function).
//! - [`store`]  — `SessionPermissions` (load/save permission.json, set_path_mode).
//! - [`prompt`] — AskUser widget construction and answer parsing.

#[cfg(test)]
mod ceiling_tests;
mod action_class;
mod claude_rules;
#[cfg(test)]
mod claude_rules_tests;
mod classify;
#[cfg(test)]
mod coding_session_tests;
mod declined;
mod for_loop;
#[cfg(test)]
mod full_reads_tests;
mod manifest;
mod model;
mod known_vars;
mod outward;
mod pattern_text;
mod prompt;
#[cfg(test)]
mod readable_shapes_tests;
#[cfg(test)]
mod read_policy_tests;
#[cfg(test)]
mod read_lock_tests;
mod scripts;
mod sensitive;
mod shell_text;
mod read_scope;
mod read_shell;
mod store;
#[cfg(test)]
mod gate_copy_tests;
#[cfg(test)]
mod outward_tests;
#[cfg(test)]
mod shown_labels_tests;
#[cfg(test)]
mod write_guard_tests;

pub use action_class::ActionClass;
pub use claude_rules::{is_refusal as is_claude_refusal, ClaudeRules};
pub use declined::DeclinedScopes;
pub use read_scope::{ReadOrigin, ReadStart};
#[cfg(test)]
use model::check_permission_at_turn;
pub(crate) use model::{allows_instruction_import, answer_with_every_grant, ask_destroys, check_permission_under_rules};
#[cfg(test)]
pub(crate) use model::check_permission_with_read_approvals;
#[cfg(test)]
pub(crate) use manifest::apply_grants;
pub use manifest::{Grants, PathGrant};
#[cfg(any(test, feature = "test-support"))]
pub use model::check_permission;
#[cfg(test)]
pub(crate) use model::check_permission_for;
pub use model::{
    display_path, effective_mode_for_path, OnceAsk, PathMode,
    PermissionAction, PermissionCheckResult, PermissionMode, PromptKind,
};
pub use prompt::{
    build_caller_question, build_destroy_question, build_exceeds_ceiling_question, build_outward_question,
    build_rule_question, build_scoped_read_question,
    answer_is_a_tap, grant_at_label, plain_yes,
    label_in_chinese, parse_exceeds_ceiling_answer, parse_permission_answer, permission_target_summary,
    without_grants_above, ALLOW, DENY,
};
pub use store::SessionPermissions;

/// Whether `path` falls in a protected place (`sensitive::kind_of`).
pub(crate) fn is_protected_path(path: &std::path::Path) -> bool {
    sensitive::kind_of(path).is_some()
}

/// Whether a top-level entry of Linggen's home is classified for reads
/// (`sensitive::HOME_ENTRIES`, or a secret, control file or `config/`): for
/// the system test that lists a fresh home.
#[cfg(any(test, feature = "test-support"))]
pub fn home_entry_is_listed(entry: &str) -> bool {
    sensitive::home_entry_is_listed(entry)
}

/// A test's own folder under `target/`, removed when dropped, a failed test's
/// too. Not the OS temp dir: the gate exempts that, so it would test nothing.
#[cfg(test)]
fn outside_temp() -> tempfile::TempDir {
    let target = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target");
    std::fs::create_dir_all(&target).unwrap();
    tempfile::Builder::new().prefix("perm-").tempdir_in(target).unwrap()
}

#[cfg(test)]
mod tests {
    use super::classify::classify_bash_command;
    use super::model::{command_targets, is_hardcoded_deny, tool_action_tier, BashClass};
    use super::*;
    use std::fs;
    use std::path::Path;

    #[test]
    fn whole_computer_admin_classifies_requested_commands() {
        let perms = SessionPermissions { path_modes: vec![PathMode {
            path: "*".into(), mode: PermissionMode::Admin, declared: false,
        }], ..SessionPermissions::default() };
        let dir = tempfile::tempdir_in(std::env::var_os("HOME").unwrap()).unwrap();
        perms.try_save(dir.path()).unwrap();
        let reloaded = SessionPermissions::load(dir.path());
        for command in ["cd ../sibling-dir && ls && git status --short", "flutter build ios --simulator"] {
            for coding in [false, true] {
                for start in [ReadStart::OwnerTyped, ReadStart::TaskChild(ReadStart::OwnerTyped.standing())] {
                    for grants in [&perms, &reloaded] {
                        let result = model::check_permission_at_turn("Bash", Some(command), None,
                            Path::new("/workspace/project"), grants, None, coding, None, start.standing(), None);
                        assert!(matches!(result, PermissionCheckResult::Allowed), "{command}, coding={coding}, start={start:?}: {result:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn permission_ask_diagnostic_names_the_deciding_rule() {
        let perms = SessionPermissions::default();
        let cwd = Path::new("/workspace/project");
        for (command, expected) in [("git push origin main", "outward command"), ("flutter build ios --simulator", "beyond grants at")] {
            let result = check_permission("Bash", Some(command), None, cwd, &perms, None);
            match result {
                PermissionCheckResult::NeedsPrompt(PromptKind::ExceedsCeiling { diagnostic, .. }) =>
                    assert!(diagnostic.contains(expected), "{command}: {diagnostic}"),
                other => panic!("{command}: {other:?}"),
            }
        }
    }

    #[test]
    fn test_permission_mode_ordering() {
        assert!(PermissionMode::Chat < PermissionMode::Read);
        assert!(PermissionMode::Read < PermissionMode::Edit);
        assert!(PermissionMode::Edit < PermissionMode::Admin);
    }

    #[test]
    fn test_permission_mode_serde() {
        let json = serde_json::to_string(&PermissionMode::Edit).unwrap();
        assert_eq!(json, "\"edit\"");
        let mode: PermissionMode = serde_json::from_str("\"admin\"").unwrap();
        assert_eq!(mode, PermissionMode::Admin);
    }

    #[test]
    fn test_session_permissions_serde_roundtrip() {
        let mut sp = SessionPermissions::default();
        sp.path_modes.push(PathMode {
            path: "~/workspace/linggen".to_string(),
            mode: PermissionMode::Edit,
            declared: false,
        });
        let json = serde_json::to_string_pretty(&sp).unwrap();
        let loaded: SessionPermissions = serde_json::from_str(&json).unwrap();
        assert_eq!(loaded.path_modes.len(), 1);
        assert_eq!(loaded.path_modes[0].mode, PermissionMode::Edit);
        assert!(loaded.interactive);
    }

    #[test]
    fn test_session_permissions_load_legacy_fields_ignored() {
        let tmp = std::env::temp_dir().join("linggen_perm_legacy_test");
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        let legacy = r#"{
            "path_modes": [{"path": "~/x", "mode": "edit"}],
            "locked": true,
            "policy": {"on_exceed": "ask", "on_ask_rule": "ask"},
            "allows": ["Bash(git push *)"],
            "denied_sigs": ["Bash:rm -rf dist"]
        }"#;
        fs::write(tmp.join("permission.json"), legacy).unwrap();
        let loaded = SessionPermissions::load(&tmp);
        assert_eq!(loaded.path_modes.len(), 1);
        assert_eq!(loaded.path_modes[0].path, "~/x");
        let _ = fs::remove_dir_all(&tmp);
    }

    /// A file written while a session could carry a list of programs it
    /// was granted still loads; the next save leaves that old field out.
    #[test]
    fn an_older_files_program_list_is_read_past_and_not_kept() {
        // The removed field's name, spelled so a search for it finds no code.
        let field = ["granted", "tools"].join("_");
        let dir = tempfile::tempdir().unwrap();
        let older = format!(
            r#"{{
            "path_modes": [{{"path": "/w", "mode": "edit"}}],
            "interactive": false,
            "ask_caller": true,
            "{field}": ["flutter"]
        }}"#
        );
        fs::write(dir.path().join("permission.json"), older).unwrap();
        let loaded = SessionPermissions::load(dir.path());
        assert_eq!(loaded.path_modes.len(), 1);
        assert!(!loaded.interactive && loaded.ask_caller);
        loaded.save(dir.path());
        let text = fs::read_to_string(dir.path().join("permission.json")).unwrap();
        assert!(!text.contains(&field), "{text}");
    }

    #[test]
    fn test_set_path_mode_prunes_children() {
        let mut parents = vec!["/tmp/project".to_string()];
        #[cfg(unix)]
        let fixture = tempfile::tempdir().unwrap();
        #[cfg(unix)]
        {
            let parent = fixture.path().join("parent");
            fs::create_dir(&parent).unwrap();
            let alias = fixture.path().join("alias");
            std::os::unix::fs::symlink(&parent, &alias).unwrap();
            parents.push(alias.to_string_lossy().into_owned());
        }
        for parent in parents {
            let real = model::normalize_path(&parent);
            let child = format!("{real}/src/a.rs");
            let mut sp = SessionPermissions::default();
            sp.set_path_mode(&child, PermissionMode::Admin);
            sp.set_path_mode(&format!("{real}/src/b.rs"), PermissionMode::Edit);
            sp.set_path_mode("/tmp/other", PermissionMode::Read);
            assert_eq!(sp.path_modes.len(), 3);

            sp.set_path_mode(&parent, PermissionMode::Edit);
            assert_eq!(sp.path_modes.len(), 2);
            for path in [&real, &model::normalize_path("/tmp/other")] {
                assert!(sp.path_modes.iter().any(|pm| &pm.path == path));
            }
            assert_eq!(effective_mode_for_path(&sp.path_modes, Path::new(&child)), Some(PermissionMode::Edit));
        }
    }

    #[test]
    fn test_set_path_mode_prunes_tilde_children() {
        let mut sp = SessionPermissions::default();
        sp.set_path_mode("~/workspace/linggen/src/main.rs", PermissionMode::Edit);
        sp.set_path_mode("~/workspace/linggen", PermissionMode::Edit);
        assert_eq!(sp.path_modes.len(), 1);
        assert_eq!(sp.path_modes[0].path, model::normalize_path("~/workspace/linggen"));
    }

    #[test]
    fn wildcard_matches_every_path_but_concrete_grants_are_more_specific() {
        for modes in [
            vec![
                PathMode {
                    path: "*".into(),
                    mode: PermissionMode::Admin,
                    declared: false,
                },
                PathMode {
                    path: "/wildcard-test/private".into(),
                    mode: PermissionMode::Read,
                    declared: false,
                },
            ],
            vec![
                PathMode {
                    path: "/wildcard-test/private".into(),
                    mode: PermissionMode::Read,
                    declared: false,
                },
                PathMode {
                    path: "*".into(),
                    mode: PermissionMode::Admin,
                    declared: false,
                },
            ],
        ] {
            assert_eq!(
                effective_mode_for_path(&modes, Path::new("/unrelated/file")),
                Some(PermissionMode::Admin)
            );
            assert_eq!(
                effective_mode_for_path(&modes, Path::new("/wildcard-test/private/file")),
                Some(PermissionMode::Read)
            );
            assert_eq!(
                effective_mode_for_path(&modes, Path::new("/wildcard-test/private-other")),
                Some(PermissionMode::Admin)
            );
        }
    }

    #[test]
    fn setting_wildcard_replaces_concrete_grants_and_can_be_overridden() {
        let mut sp = SessionPermissions::default();
        sp.set_path_mode("/wildcard-test/a", PermissionMode::Admin);
        sp.set_path_mode("/wildcard-test/b", PermissionMode::Read);
        sp.set_path_mode("*", PermissionMode::Edit);
        assert_eq!(sp.path_modes.len(), 1);
        assert_eq!(sp.path_modes[0].path, "*");
        assert_eq!(sp.path_modes[0].mode, PermissionMode::Edit);

        sp.set_path_mode("/wildcard-test/a", PermissionMode::Read);
        assert_eq!(
            effective_mode_for_path(&sp.path_modes, Path::new("/wildcard-test/a/file")),
            Some(PermissionMode::Read)
        );
        assert_eq!(
            effective_mode_for_path(&sp.path_modes, Path::new("/wildcard-test/b/file")),
            Some(PermissionMode::Edit)
        );
        sp.set_path_mode("*", PermissionMode::Chat);
        assert_eq!(sp.path_modes.len(), 1);
        assert_eq!(sp.path_modes[0].mode, PermissionMode::Chat);
    }

    #[test]
    fn regression_bash_mutations_are_not_read() {
        let cwd = Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut sp = SessionPermissions::default();
        sp.set_path_mode("*", PermissionMode::Read);
        for cmd in [
            "echo hello > out.txt && true",
            "echo \"$(touch out.txt)\"",
            "git branch example",
            "find . -delete",
            "docker system prune",
            "ls > /dev/null-output",
        ] {
            let result = check_permission("Bash", Some(cmd), None, cwd, &sp, None);
            assert!(
                matches!(result, PermissionCheckResult::NeedsPrompt(_)),
                "{cmd}: {result:?}"
            );
        }
    }

    #[test]
    fn regression_quoted_pipe_is_not_a_command_separator() {
        let cwd = Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut sp = SessionPermissions::default();
        sp.set_path_mode("*", PermissionMode::Read);
        let result = check_permission("Bash", Some("echo 'a|b'"), None, cwd, &sp, None);
        assert!(
            matches!(result, PermissionCheckResult::Allowed),
            "{result:?}"
        );
    }

    #[test]
    fn regression_copy_from_temp_checks_relative_output() {
        let cwd = Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut sp = SessionPermissions::default();
        sp.set_path_mode(&cwd.to_string_lossy(), PermissionMode::Read);
        for cmd in [
            "cp /tmp/source ./out",
            "cp /tmp/source out",
            r"\rm /tmp/x keep",
            "'cp' /tmp/source out",
            "c''p /tmp/source out",
        ] {
            let result = check_permission("Bash", Some(cmd), None, cwd, &sp, None);
            assert!(
                matches!(result, PermissionCheckResult::NeedsPrompt(_)),
                "{cmd}: {result:?}"
            );
        }
    }

    #[test]
    fn bash_classification_regressions() {
        for (cmd, expected) in [
            ("echo 'a|b'", BashClass::Read),
            ("echo '>'", BashClass::Read),
            ("ls && echo hi > out", BashClass::Write),
            ("echo $(rm x)", BashClass::Admin),
            ("echo `touch x`", BashClass::Admin),
            ("ls > /dev/null-output", BashClass::Write),
            ("ls 2>/dev/null", BashClass::Read),
            ("git tag v1", BashClass::Write),
            ("git stash drop", BashClass::Write),
            ("find . -exec rm {} +", BashClass::Admin),
            ("docker system prune", BashClass::Admin),
            ("docker system df", BashClass::Read),
            (r"echo \' ; rm -rf x ; echo \'", BashClass::Admin),
            (r"echo a\;rm -rf x", BashClass::Read),
            ("cat <(rm -rf x)", BashClass::Admin),
            ("tee >(rm -rf x)", BashClass::Admin),
            ("echo '<(x)'", BashClass::Read),
            ("env rm -rf x", BashClass::Admin),
            ("env -i FOO=1 ls", BashClass::Read),
            ("env", BashClass::Read),
            ("env > out", BashClass::Write),
            ("echo hi >| out", BashClass::Write),
            ("git tag -l", BashClass::Read),
            ("git remote get-url origin", BashClass::Read),
        ] {
            assert_eq!(classify_bash_command(cmd), expected, "{cmd}");
        }
    }

    #[test]
    fn quoted_flags_are_judged_dequoted() {
        for (cmd, expected) in [
            (r"find . '-exec' rm -rf {} +", BashClass::Admin),
            (r"find . -ex''ec rm {} \;", BashClass::Admin),
            (r"find . \-delete", BashClass::Admin),
            (r#"find . "-execdir" ls \;"#, BashClass::Admin),
            ("find . -fprint0 out", BashClass::Write),
            ("find . -fprint out", BashClass::Write),
            ("find . -name '*.rs'", BashClass::Read),
            (r"\rm x", BashClass::Admin),
            ("'git' 'push'", BashClass::Write),
            ("g''it status", BashClass::Read),
            (r"git branch '-D' x", BashClass::Write),
            (r#"echo "a\"b""#, BashClass::Read),
        ] {
            assert_eq!(classify_bash_command(cmd), expected, "{cmd}");
        }
    }

    #[test]
    fn env_flags_never_read_below_their_reach() {
        for (cmd, expected) in [
            ("env -S'rm -rf x'", BashClass::Admin),
            ("env -S 'rm -rf x'", BashClass::Admin),
            ("env --split-string='rm -rf x'", BashClass::Admin),
            ("env --split-string 'ls'", BashClass::Admin),
            ("env -C /etc ls", BashClass::Admin),
            ("env -P /bin ls", BashClass::Admin),
            ("env --frobnicate ls", BashClass::Admin),
            ("env -u HOME ls", BashClass::Read),
            ("env -uHOME --unset=PATH ls", BashClass::Read),
            ("env -i FOO=1 git push", BashClass::Write),
            ("env -i", BashClass::Read),
        ] {
            assert_eq!(classify_bash_command(cmd), expected, "{cmd}");
        }
    }

    #[test]
    fn read_programs_that_write_or_execute() {
        use BashClass::{Admin, Read, Write};
        for (cmd, expected) in [
            ("fd -x rm", Admin),
            ("fd -X rm", Admin),
            ("fd -Hx rm", Admin),
            ("fd --exec rm", Admin),
            ("fd --exec-batch rm", Admin),
            ("fd -e rs", Read),
            ("rg --pre ./run x", Admin),
            ("rg --pre=./run x", Admin),
            ("rg --pre-glob '*.gz' x", Read),
            ("bat --pager 'rm -rf x' f", Admin),
            ("bat --paging=never f", Read),
            ("git diff --output=x", Write),
            ("git log --output x", Write),
            ("git show --outp=x HEAD", Write),
            ("git log --oneline", Read),
            ("sort -o out in", Write),
            ("sort -nro out in", Write),
            ("sort --output=out in", Write),
            ("sort --o=out in", Write),
            ("sort --compress-program=sh in", Admin),
            ("sort -n in", Read),
            ("uniq in out", Write),
            ("uniq -c in", Read),
            ("uniq -f 1 in", Read),
            ("tree -o out", Write),
            ("tree -L 2", Read),
            ("yq -i '.a = 1' f.yaml", Write),
            ("yq '.a' f.yaml", Read),
            ("go env -w GOFLAGS=x", Write),
            ("go env GOPATH", Read),
            ("go vet -vettool=/bin/sh ./...", Admin),
            ("npm audit fix", Write),
            ("pnpm audit --fix", Write),
            ("npm audit", Read),
            ("npx ls", Write),
            ("cargo clippy --fix", Write),
            ("cargo clippy", Read),
            ("curl -I -o out https://x", Admin),
            ("curl -I https://x -O", Admin),
            ("curl --head --remote-name https://x", Admin),
            ("curl -sSI https://x", Read),
            ("curl -I -X DELETE https://x", Admin),
            ("curl -H 'X-I: 1' https://x", Admin),
            ("curl https://x", Admin),
            ("wget --spider https://x", Read),
            ("wget --spider -O out https://x", Admin),
            ("sed -n 's/a/b/p' f", Write),
            ("sed 's/a/b/e' f", Admin),
            ("sed '1e rm -rf x' f", Admin),
            ("sed -e 'p' -e 'e ls' f", Admin),
            ("sed -ne 's/x/y/e' f", Admin),
            ("sed --expression='e ls' f", Admin),
            ("sed --exp 'e ls' f", Admin),
            ("sed -f script.sed f", Admin),
            ("sed -i '' 's/a/b/' f", Write),
            ("sed -i '' 's/a/b/e' f", Admin),
            ("sed '/x/{s/a/b/;p}' f", Write),
            ("sed '/exec/d' f", Write),
            ("sed 's|a|b|g;y/ab/cd/' f", Write),
            ("awk '{print $1}' f", Write),
            ("awk '{system(\"rm x\")}' f", Admin),
            ("awk '{print | \"sh\"}' f", Admin),
            ("awk 'BEGIN{\"date\" | getline d}'", Admin),
            ("awk -F, '/a|b/ {print}' f", Write),
            ("awk '$1 == \"a|b\" || $2 {print}' f", Write),
            ("awk -f prog.awk f", Admin),
            ("awk -v x=1 '{print x}' f", Write),
            // A file named inside the script is no target: such a script asks.
            ("sed -n 'w out.txt' f", Admin),
            ("sed -n '/x/w /etc/x' f", Admin),
            ("sed 's/a/b/w out.txt' f", Admin),
            ("sed 'r head.txt' f", Admin),
            ("awk '{print > \"out.txt\"}' f", Admin),
            ("awk '{printf(\"%s\", $1) >> \"o\"}' f", Admin),
            (
                "awk 'BEGIN{while ((getline l < \"/etc/x\") > 0) print l}'",
                Admin,
            ),
            // A flag some awk or sed does not know takes no value there: the
            // word after it is the program (BWK awk, BSD sed).
            ("awk --assign 'BEGIN{system(\"x\")}' f", Admin),
            ("awk --field-separator 'BEGIN{system(\"x\")}' f", Admin),
            ("awk --assign=x=1 '{print x}' f", Write),
            ("sed -l 'w out.txt' p", Admin),
            ("sed -n -l '1e ls' p", Admin),
            // A comparison is not a redirection.
            ("awk '$3 > 5 {print $1}' f", Write),
            ("awk '{ if ($3 > 5) print ($1 > 2) }' f", Write),
            ("awk '{getline; print}' f", Write),
        ] {
            assert_eq!(classify_bash_command(cmd), expected, "{cmd}");
        }
    }

    #[test]
    fn deny_floor_sees_through_quotes() {
        assert!(is_hardcoded_deny("'sudo' ls"));
        assert!(is_hardcoded_deny(r"s\udo ls"));
        assert!(is_hardcoded_deny("rm -rf '/'"));
    }

    /// The floor judges the program a segment runs, however it is named:
    /// by its full path, behind `VAR=value` words, or behind a program that
    /// only runs what follows it.
    #[test]
    fn deny_floor_sees_a_program_by_any_path_or_wrapper() {
        for cmd in [
            "/usr/bin/sudo ls",
            "'/usr/bin/sudo' ls",
            "/bin/rm -rf /",
            "/bin/rm -rf ~",
            "/sbin/mkfs.ext4 /dev/sda1",
            "/bin/dd if=/dev/zero of=/dev/disk2",
            "/usr/sbin/chown -R me /",
            "/bin/chmod -R 777 /",
            "cd /tmp && /usr/bin/sudo ls",
            "FOO=1 sudo ls",
            "FOO=1 BAR=2 /usr/bin/sudo ls",
            "env sudo ls",
            "env -i PATH=/bin sudo ls",
            "env -u HOME sudo ls",
            "/usr/bin/env sudo ls",
            "command sudo ls",
            "exec sudo ls",
            "nohup sudo ls",
            "nice -n 19 sudo ls",
            "time sudo ls",
            "time -p /usr/bin/sudo ls",
            "exec -a other sudo ls",
            "nohup nice env /bin/rm -rf /",
        ] {
            assert!(is_hardcoded_deny(cmd), "{cmd}");
        }
    }

    /// A word that only names such a program is not a run of it, and an
    /// ordinary use of the same program is not the catastrophe.
    #[test]
    fn deny_floor_leaves_what_only_names_a_program() {
        for cmd in [
            "echo sudo",
            "man sudo",
            "grep sudo notes.txt",
            "which /usr/bin/sudo",
            "command -v sudo",
            "ls /bin/rm",
            "cat ~/sudo/readme",
            "/bin/rm -rf ./build",
            "rm -rf /tmp/x",
            "env FOO=1 ls",
            "nice -n 19 cargo build",
            "/bin/dd if=a.img of=b.img",
            "/bin/chmod -R 755 ./dist",
            "git commit -m 'drop sudo from the docs'",
        ] {
            assert!(!is_hardcoded_deny(cmd), "{cmd}");
        }
    }

    #[test]
    fn test_classify_bash_read() {
        assert_eq!(classify_bash_command("ls"), BashClass::Read);
        assert_eq!(classify_bash_command("git status"), BashClass::Read);
        assert_eq!(classify_bash_command("cargo check"), BashClass::Read);
        assert_eq!(classify_bash_command("python --version"), BashClass::Read);
    }

    #[test]
    fn test_classify_bash_write() {
        assert_eq!(classify_bash_command("mkdir -p src/new"), BashClass::Write);
        assert_eq!(
            classify_bash_command("git push origin main"),
            BashClass::Write
        );
        assert_eq!(classify_bash_command("cargo build"), BashClass::Write);
    }

    #[test]
    fn test_classify_bash_cd_and_git_dir() {
        // `cd` only moves the shell: the segment after it keeps its class.
        assert_eq!(classify_bash_command("cd /x"), BashClass::Read);
        assert_eq!(
            classify_bash_command("cd /x && git log -5"),
            BashClass::Read
        );
        assert_eq!(
            classify_bash_command("cd /x && git commit -m y"),
            BashClass::Write
        );
        assert_eq!(classify_bash_command("cd /x && rm a"), BashClass::Admin);
        // `git -C <dir> <sub>` is <sub>.
        assert_eq!(
            classify_bash_command("git -C /x log --oneline"),
            BashClass::Read
        );
        assert_eq!(
            classify_bash_command("git -C /x show HEAD"),
            BashClass::Read
        );
        assert_eq!(classify_bash_command("git -C /x push"), BashClass::Write);
        assert_eq!(
            classify_bash_command("git -C /x diff --output=o"),
            BashClass::Write
        );
        assert_eq!(
            classify_bash_command("git -C /x branch -D y"),
            BashClass::Write
        );
        assert_eq!(classify_bash_command("git -C"), BashClass::Admin);
        // `git grep` reads, unless it opens a program.
        assert_eq!(classify_bash_command("git grep -n foo"), BashClass::Read);
        assert_eq!(
            classify_bash_command("git grep -O vim foo"),
            BashClass::Admin
        );
        assert_eq!(
            classify_bash_command("git grep --open-files-in-pager=less foo"),
            BashClass::Admin
        );
    }

    #[test]
    fn test_classify_bash_admin() {
        assert_eq!(classify_bash_command("rm -rf dist"), BashClass::Admin);
        assert_eq!(classify_bash_command("docker run nginx"), BashClass::Admin);
    }

    #[test]
    fn test_classify_bash_macshifu_read() {
        // apple-shifu's command vocabulary should classify as read so the skill
        // can run with mode: read instead of mode: admin on /.
        assert_eq!(classify_bash_command("sw_vers"), BashClass::Read);
        assert_eq!(classify_bash_command("vm_stat"), BashClass::Read);
        assert_eq!(classify_bash_command("uptime"), BashClass::Read);
        assert_eq!(classify_bash_command("netstat -an"), BashClass::Read);
        assert_eq!(classify_bash_command("ifconfig en0"), BashClass::Read);
        assert_eq!(classify_bash_command("sysctl -n hw.ncpu"), BashClass::Read);
        assert_eq!(classify_bash_command("spctl --status"), BashClass::Read);
        assert_eq!(classify_bash_command("csrutil status"), BashClass::Read);
        assert_eq!(classify_bash_command("fdesetup status"), BashClass::Read);
        assert_eq!(classify_bash_command("brew list"), BashClass::Read);
        assert_eq!(classify_bash_command("brew --version"), BashClass::Read);
        assert_eq!(classify_bash_command("docker images"), BashClass::Read);
        assert_eq!(classify_bash_command("docker system df"), BashClass::Read);
        assert_eq!(classify_bash_command("docker ps"), BashClass::Read);
        // Mutations stay admin.
        assert_eq!(classify_bash_command("brew install foo"), BashClass::Admin);
        assert_eq!(classify_bash_command("docker run nginx"), BashClass::Admin);
        assert_eq!(
            classify_bash_command("docker rm container"),
            BashClass::Admin
        );
    }

    #[test]
    fn test_classify_bash_compound() {
        assert_eq!(classify_bash_command("ls && rm foo"), BashClass::Admin);
        assert_eq!(classify_bash_command("ls | grep foo"), BashClass::Read);
        assert_eq!(classify_bash_command("mkdir d && cp a b"), BashClass::Write);
    }

    #[test]
    fn test_classify_bash_redirect() {
        assert_eq!(classify_bash_command("echo hi > out.txt"), BashClass::Write);
        assert_eq!(classify_bash_command("ls > files.txt"), BashClass::Write);
        assert_eq!(
            classify_bash_command("du -sh ~/Desktop 2>/dev/null"),
            BashClass::Read
        );
    }

    #[test]
    fn test_hardcoded_deny_sudo() {
        assert!(is_hardcoded_deny("sudo apt install foo"));
        assert!(is_hardcoded_deny("sudo -i"));
        assert!(is_hardcoded_deny("sudoedit /etc/hosts"));
        assert!(is_hardcoded_deny("ls && sudo rm /etc/foo"));
    }

    #[test]
    fn test_hardcoded_deny_rm_rf_root() {
        assert!(is_hardcoded_deny("rm -rf /"));
        assert!(is_hardcoded_deny("rm -rf /*"));
        assert!(is_hardcoded_deny("rm -fr /"));
        assert!(!is_hardcoded_deny("rm -rf dist"));
        assert!(!is_hardcoded_deny("rm -rf ./build"));
    }

    #[test]
    fn test_hardcoded_deny_dd_blockdev() {
        assert!(is_hardcoded_deny("dd if=/dev/zero of=/dev/sda"));
        assert!(is_hardcoded_deny("dd of=/dev/disk2 if=foo.iso"));
        assert!(is_hardcoded_deny("dd if=foo of=/dev/nvme0n1"));
        assert!(!is_hardcoded_deny(
            "dd if=/dev/zero of=/tmp/blob bs=1M count=10"
        ));
    }

    #[test]
    fn test_hardcoded_deny_mkfs() {
        assert!(is_hardcoded_deny("mkfs /dev/sda1"));
        assert!(is_hardcoded_deny("mkfs.ext4 /dev/sda1"));
        assert!(is_hardcoded_deny("mkfs.btrfs /dev/sdb"));
    }

    #[test]
    fn test_hardcoded_deny_forkbomb() {
        assert!(is_hardcoded_deny(":(){:|:&};:"));
        assert!(is_hardcoded_deny(":() { :|:& };:"));
    }

    #[test]
    fn test_hardcoded_deny_chown_chmod_root() {
        assert!(is_hardcoded_deny("chown -R nobody /"));
        assert!(is_hardcoded_deny("chmod -R 777 /"));
        assert!(!is_hardcoded_deny("chown user:user /etc/hosts"));
    }

    #[test]
    fn test_hardcoded_deny_safe_commands() {
        assert!(!is_hardcoded_deny("ls"));
        assert!(!is_hardcoded_deny("cargo build"));
        assert!(!is_hardcoded_deny("git push origin main"));
        assert!(!is_hardcoded_deny(""));
    }

    #[test]
    fn test_effective_mode_for_path_basic() {
        let modes = vec![
            PathMode {
                path: "~/workspace/linggen".to_string(),
                mode: PermissionMode::Edit,
                declared: false,
            },
            PathMode {
                path: "~/workspace/other".to_string(),
                mode: PermissionMode::Read,
                declared: false,
            },
        ];

        if let Some(home) = dirs::home_dir() {
            assert_eq!(
                effective_mode_for_path(&modes, &home.join("workspace/linggen/src/main.rs")),
                Some(PermissionMode::Edit),
            );
            assert_eq!(
                effective_mode_for_path(&modes, &home.join("workspace/other/README.md")),
                Some(PermissionMode::Read),
            );
            assert_eq!(
                effective_mode_for_path(&modes, &home.join("Documents/notes.txt")),
                None,
            );
        }
    }

    #[test]
    fn test_effective_mode_no_zone_default() {
        // Critical: /tmp no longer auto-grants edit.
        let modes: Vec<PathMode> = vec![];
        assert_eq!(effective_mode_for_path(&modes, Path::new("/tmp/x")), None);
        assert_eq!(
            effective_mode_for_path(&modes, Path::new("/var/tmp/x")),
            None
        );
    }

    #[test]
    fn test_effective_mode_most_specific_wins() {
        let modes = vec![
            PathMode {
                path: "~/workspace".to_string(),
                mode: PermissionMode::Read,
                declared: false,
            },
            PathMode {
                path: "~/workspace/linggen".to_string(),
                mode: PermissionMode::Admin,
                declared: false,
            },
        ];
        if let Some(home) = dirs::home_dir() {
            assert_eq!(
                effective_mode_for_path(&modes, &home.join("workspace/linggen/x")),
                Some(PermissionMode::Admin),
            );
            assert_eq!(
                effective_mode_for_path(&modes, &home.join("workspace/other/y")),
                Some(PermissionMode::Read),
            );
        }
    }

    #[test]
    fn test_chat_mode_returns_needs_prompt_regardless_of_interactive() {
        // Contract: `check_permission` is mode-driven and does NOT consult
        // `session_permissions.interactive`. Chat mode always returns
        // NeedsPrompt(ExceedsCeiling) for any concrete tool. The interactive
        // distinction lives in tool_exec.rs:
        //   - interactive=true  (owner)            → prompt fires, user opts in
        //   - interactive=false (mission/consumer) → silent block, no prompt
        let mut sp = SessionPermissions::default();
        sp.set_path_mode("~/workspace", PermissionMode::Chat);

        if let Some(home) = dirs::home_dir() {
            let cwd = home.join("workspace");
            let target = home.join("workspace/file.txt");
            let target_s = target.to_str().unwrap();

            sp.interactive = true;
            let r1 = check_permission("Read", None, Some(target_s), &cwd, &sp, None);
            assert!(
                matches!(
                    r1,
                    PermissionCheckResult::NeedsPrompt(PromptKind::ExceedsCeiling { .. })
                ),
                "owner case: expected NeedsPrompt, got {r1:?}",
            );

            sp.interactive = false;
            let r2 = check_permission("Read", None, Some(target_s), &cwd, &sp, None);
            assert!(
                matches!(
                    r2,
                    PermissionCheckResult::NeedsPrompt(PromptKind::ExceedsCeiling { .. })
                ),
                "non-interactive case: expected NeedsPrompt, got {r2:?}",
            );
        }
    }

    #[test]
    fn test_session_permissions_default_is_interactive() {
        let sp = SessionPermissions::default();
        assert!(sp.interactive);
    }

    #[test]
    fn test_check_permission_within_ceiling() {
        if let Some(home) = dirs::home_dir() {
            let cwd = home.join("workspace/linggen");
            let mut sp = SessionPermissions::default();
            sp.set_path_mode("~/workspace/linggen", PermissionMode::Edit);

            let result = check_permission(
                "Read",
                None,
                Some(cwd.join("src/main.rs").to_str().unwrap()),
                &cwd,
                &sp,
                None,
            );
            assert!(matches!(result, PermissionCheckResult::Allowed));

            let result = check_permission(
                "Write",
                None,
                Some(cwd.join("src/main.rs").to_str().unwrap()),
                &cwd,
                &sp,
                None,
            );
            assert!(matches!(result, PermissionCheckResult::Allowed));
        }
    }

    #[test]
    fn test_check_permission_exceeds_ceiling() {
        if let Some(home) = dirs::home_dir() {
            let cwd = home.join("workspace/linggen");
            let mut sp = SessionPermissions::default();
            sp.set_path_mode("~/workspace/linggen", PermissionMode::Read);

            let result = check_permission(
                "Write",
                None,
                Some(cwd.join("src/main.rs").to_str().unwrap()),
                &cwd,
                &sp,
                None,
            );
            assert!(matches!(
                result,
                PermissionCheckResult::NeedsPrompt(PromptKind::ExceedsCeiling { .. })
            ));
        }
    }

    #[test]
    fn test_check_permission_no_grant_outside_cwd_prompts() {
        if let Some(home) = dirs::home_dir() {
            let cwd = home.join("workspace/linggen");
            let mut sp = SessionPermissions::default();
            sp.set_path_mode("~/workspace/linggen", PermissionMode::Edit);

            // Read /etc/hosts — outside any grant, must prompt.
            let result = check_permission("Read", None, Some("/etc/hosts"), &cwd, &sp, None);
            assert!(matches!(
                result,
                PermissionCheckResult::NeedsPrompt(PromptKind::ExceedsCeiling { .. })
            ));
        }
    }

    #[test]
    fn test_check_permission_bash_args_gate_by_arg_path_not_cwd() {
        // The headline bug this gate fixes: a session with read on /A and cwd
        // /A could previously run `bash ls /B` because the gate only checked
        // cwd's tier. Now the path arg is checked — if /B isn't covered, the
        // call prompts to upgrade /B.
        if let Some(home) = dirs::home_dir() {
            let cwd = home.join("a");
            let other = home.join("b/foo");
            let other_str = other.to_string_lossy().to_string();
            let mut sp = SessionPermissions::default();
            sp.set_path_mode(&cwd.to_string_lossy(), PermissionMode::Read);

            // Use a non-temp path: temp dirs are always-allowed scratch, so
            // they wouldn't exercise the arg-path gate this test covers.
            let result = check_permission(
                "Bash",
                Some(&format!("ls {other_str}")),
                None,
                &cwd,
                &sp,
                None,
            );
            assert!(
                matches!(
                    result,
                    PermissionCheckResult::NeedsPrompt(PromptKind::ExceedsCeiling { .. })
                ),
                "ls {other_str} from cwd {} should prompt — arg path not covered. got {result:?}",
                cwd.display(),
            );

            sp.set_path_mode(&home.join("b").to_string_lossy(), PermissionMode::Read);
            let result = check_permission(
                "Bash",
                Some(&format!("ls {other_str}")),
                None,
                &cwd,
                &sp,
                None,
            );
            assert!(
                matches!(result, PermissionCheckResult::Allowed),
                "ls {other_str} with read on ~/b should be allowed. got {result:?}"
            );
        }
    }

    #[test]
    fn test_check_permission_bash_no_args_uses_cwd() {
        // Bash without absolute path args (e.g. `cargo build`, `ls .`) operates
        // in cwd — the cwd's tier is what gates it.
        if let Some(home) = dirs::home_dir() {
            let cwd = home.join("project");
            let mut sp = SessionPermissions::default();
            sp.set_path_mode(&cwd.to_string_lossy(), PermissionMode::Edit);

            let result = check_permission("Bash", Some("cargo build"), None, &cwd, &sp, None);
            assert!(
                matches!(result, PermissionCheckResult::Allowed),
                "cargo build in edit-mode cwd should be allowed. got {result:?}"
            );
        }
    }

    #[test]
    fn test_dream_read_grant_allows_look_only_and_refuses_the_rest() {
        // The dream mission is granted `{path: "~", mode: read}` with
        // Bash in scope: reading files and grepping a project by absolute
        // path must pass with no prompt; anything that changes files or
        // repo state must not. Missions run non-interactive, so a
        // NeedsPrompt here is refused at once in tool_exec (a tool error
        // the model reads), never asked.
        // Git history of another directory reads too: `cd <dir> &&` and
        // `git -C <dir>` are judged at <dir>.
        if let Some(home) = dirs::home_dir() {
            let cwd = home.join(".linggen");
            let mut sp = SessionPermissions::default();
            sp.set_path_mode("~", PermissionMode::Read);
            sp.interactive = false;
            let proj = home.join("workspace/proj");
            let p = proj.to_string_lossy();
            for cmd in [
                // The 2026-12-05 dream's evidence read, refused while `5` was read as a root.
                format!("ls -ld {p}/health {p}/lingjing; rg -ni -m 5 'work signals|work signal|shelved' {p}/health; rg -n -m 5 '前情提要|story_due|银月记起|剧情回顾' {p}/lingjing"),
                // The 2026-12-14 memory solve's evidence read, refused while grep's `8` was read as a root.
                format!("grep -rn -m 8 -E 'converge_err_m|track_err_m' {p}/a/src {p}/b/src; git -C {p} log --oneline -5"),
                format!("grep -rn -A 3 --include '*.rs' proposal {p}/doc"),
                // The 2026-12-14 dream's two, refused while `--glob`'s pattern was read as a root.
                format!("git -C {p} log -1 --oneline; rg -n -m 3 'elastic.band|Elastic Band' {p} --glob '*.md'"),
                format!("rg -n -m 3 'pet_speak|PetSpeak|RTC http_request' {p} --glob '*.rs'"),
                format!("grep -rn --max-count 2 proposal {p}"),
                format!("grep -rn proposal {p}/doc"),
                format!("rg -n proposal {p}"),
                format!("cat {p}/README.md"),
                format!("ls {p}/doc"),
                format!("cd {p} && git log --oneline -20"),
                format!("cd {p} && git show HEAD --stat"),
                format!("cd {p} && git diff HEAD~3 -- src"),
                format!("cd {p} && git blame src/main.rs"),
                format!("git -C {p} log --oneline -5"),
                format!("cd {p} && git grep -n proposal"),
                "git log --oneline -5".to_string(),
                "git show HEAD --stat".to_string(),
            ] {
                let r = check_permission("Bash", Some(&cmd), None, &cwd, &sp, None);
                assert!(
                    matches!(r, PermissionCheckResult::Allowed),
                    "look-only `{cmd}` should pass at read. got {r:?}"
                );
            }
            for cmd in [
                format!("rg -n -m 5 'x' {p}; rm {p}/a"),
                format!("rg -n 'x' {p} > {p}/out"),
                format!("rg -n 'x' {p} >> {p}/out"),
                format!("rg --pre cat 'x' {p}"),
                format!("rg 'x' $(echo {p})"),
                format!("rg 'x' `echo {p}`"),
                "rg -n -m 5 'x' /etc".to_string(),
                "grep -rn -m 8 'x' /etc".to_string(),
                format!("grep -rn -m 8 'x' {p}; rm {p}/a"),
                // `-e` takes `-m` as its pattern: the 8 is then a root, outside the grant.
                format!("grep -rn -e -m 8 {p}"),
                format!("grep -rn --exclude-from /etc/x 'x' {p}"),
                format!("find {p} -exec echo {{}} \\;"),
                format!("find {p} -delete"),
                format!("git commit -am x {p}"),
                "git checkout main".to_string(),
                "git push".to_string(),
                format!("rm {p}/a.txt"),
                format!("echo a > {p}/a.txt"),
                format!("sed -i '' s/a/b/ {p}/a.txt"),
                format!("cd {p} && git commit -am x"),
                format!("cd {p} && git checkout main"),
                format!("git -C {p} push"),
                format!("git -C {p} reset --hard"),
                format!("cd {p} && git grep -O vim proposal"),
            ] {
                let r = check_permission("Bash", Some(&cmd), None, &cwd, &sp, None);
                assert!(
                    !matches!(r, PermissionCheckResult::Allowed),
                    "`{cmd}` must not pass at read. got {r:?}"
                );
            }
            let target = proj.join("doc/plan.md");
            let r = check_permission("Read", None, target.to_str(), &cwd, &sp, None);
            assert!(matches!(r, PermissionCheckResult::Allowed), "Read: {r:?}");
        }
    }

    #[test]
    fn test_check_permission_bash_arg_already_granted_passes() {
        // Skill activation grants admin on ~/.linggen/skills. A bash command
        // that only references that granted path (e.g. `bash ~/.linggen/skills/foo/run.sh`)
        // should pass without re-prompting, even if cwd has a lower tier.
        if let Some(home) = dirs::home_dir() {
            let cwd = home.join("project");
            let mut sp = SessionPermissions::default();
            sp.set_path_mode(&cwd.to_string_lossy(), PermissionMode::Read);
            sp.set_path_mode("~/.linggen/skills", PermissionMode::Admin);

            let result = check_permission(
                "Bash",
                Some("bash ~/.linggen/skills/foo/run.sh"),
                None,
                &cwd,
                &sp,
                None,
            );
            assert!(matches!(result, PermissionCheckResult::Allowed),
                "bash on a granted path should be allowed even if cwd is lower-tier. got {result:?}");
        }
    }

    /// The targets a command reaches from `/w`, as strings.
    fn targets(cmd: &str) -> Vec<String> {
        command_targets(cmd, Path::new("/w"))
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn test_command_targets_catches_upward_relative() {
        // Relative args that climb out of cwd via `..` are targets, gated
        // against their resolved place — this closes the
        // `cat ../../.ssh/id_rsa` escape.
        assert_eq!(
            targets("cat ../../.ssh/id_rsa"),
            vec!["/w/../../.ssh/id_rsa"]
        );
        assert_eq!(
            targets("cp a/../../b/x ./out"),
            vec!["/w/a/../../b/x", "/w/./out"]
        );
        // Subcommand words are not targets.
        assert!(targets("cargo build --release").is_empty());
        // A git range (`main..feature`) is one component, not a `..` traversal.
        assert!(targets("git log main..feature").is_empty());
    }

    #[test]
    fn test_check_permission_bash_relative_escape_gated() {
        // End-to-end: a `..` arg that leaves the granted cwd must prompt, not
        // pass at cwd's tier. The cwd is a real folder so `..` resolves on disk
        // (normalize_path collapses it against an existing directory). Not the
        // home folder: its parent holds other users' homes (`/home`, `/Users`),
        // which a read grant on the parent never opens (`sensitive` OtherHome).
        // Not the OS temp dir either: reads there are judged as scratch.
        let root = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
        let cwd = root.path().join("granted");
        std::fs::create_dir_all(&cwd).unwrap();
        let mut sp = SessionPermissions::default();
        sp.set_path_mode(&cwd.to_string_lossy(), PermissionMode::Read);

        let escape = check_permission("Bash", Some("cat ../other-xyz/id_rsa"), None, &cwd, &sp, None);
        assert!(
            matches!(escape, PermissionCheckResult::NeedsPrompt(PromptKind::ExceedsCeiling { .. })),
            "cat ../other-xyz/id_rsa must prompt — it climbs out of the granted cwd. got {escape:?}",
        );

        sp.set_path_mode(&root.path().to_string_lossy(), PermissionMode::Read);
        let granted = check_permission("Bash", Some("cat ../other-xyz/id_rsa"), None, &cwd, &sp, None);
        assert!(
            matches!(granted, PermissionCheckResult::Allowed),
            "with read on the parent, the escaped read should pass. got {granted:?}"
        );
    }

    #[test]
    fn test_command_targets_ignore_jq_alternative_operator() {
        // jq's `//` alternative operator must NOT be read as a filesystem
        // path — otherwise the dream's TTL command demands admin on `//`.
        let cmd = "ling-mem list --episodic --older-than \"7d\" --format json \
                   | jq -r '.data.episodic_ttl_days // env.X // 7'";
        assert!(targets(cmd).is_empty(), "{:?}", targets(cmd));

        // Real paths still come through; bare-slash junk is dropped.
        let home = dirs::home_dir().unwrap();
        assert_eq!(
            command_targets("cat ~/.linggen/x.json / // ///", Path::new("/w"))
                .into_iter()
                .filter(|p| p.starts_with(&home))
                .count(),
            1
        );

        // Path-like words INSIDE a quoted string arg (a search query) are
        // NOT path args — the quoted span stays one word.
        let q = targets(
            "ling-mem search \"binary path /usr/local/bin ~/.local/bin state ~/.linggen\" --limit 8",
        );
        assert!(
            q.is_empty(),
            "quoted search query must not yield path args; got {q:?}"
        );

        // But a genuinely quoted path ARG still counts.
        assert_eq!(targets("cat \"/etc/hosts\""), vec!["/etc/hosts"]);
    }

    #[test]
    fn a_session_reads_its_own_folder_and_no_other() {
        let root = outside_temp();
        let root = root.path();
        for s in ["a", "b"] {
            fs::create_dir_all(root.join(s).join("tasks")).unwrap();
            fs::write(root.join(s).join("tasks/sh-1.log"), "x").unwrap();
        }
        let own = root.join("a");
        let log = own.join("tasks/sh-1.log").to_string_lossy().into_owned();
        let other = root.join("b/tasks/sh-1.log").to_string_lossy().into_owned();
        let cwd = Path::new("/");
        let sp = SessionPermissions::load(&own);
        let check = |tool: &str, cmd: Option<&str>, file: Option<&str>| {
            check_permission(tool, cmd, file, cwd, &sp, None)
        };
        let allowed = |r: PermissionCheckResult| matches!(r, PermissionCheckResult::Allowed);
        assert!(allowed(check("Read", None, Some(&log))));
        assert!(allowed(check(
            "Bash",
            Some(&format!("tail -20 {log}")),
            None
        )));
        // The real shape (2026-11-13): an agent watching its own shell.
        let watch = format!("sleep 30; tail -25 {log}");
        assert!(allowed(check("Bash", Some(&watch), None)), "{watch}");
        // Another session's folder, also through `..`, and any write ask.
        assert!(!allowed(check("Read", None, Some(&other))));
        let escape = format!("cat {}/../b/tasks/sh-1.log", own.display());
        assert!(!allowed(check("Bash", Some(&escape), None)));
        assert!(!allowed(check("Write", None, Some(&log))));
        assert!(!allowed(check("Bash", Some(&format!("rm {log}")), None)));
        // An id that is empty, `.` or `..` names no one session: the
        // sessions folder and its parent stay gated.
        for id in ["", ".", ".."] {
            let odd = SessionPermissions::load(&root.join(id));
            assert!(
                !allowed(check_permission("Read", None, Some(&log), cwd, &odd, None)),
                "{id:?}"
            );
        }
        // Permissions not loaded from a session folder have no own folder.
        let none = SessionPermissions::default();
        assert!(!allowed(check_permission(
            "Read",
            None,
            Some(&log),
            cwd,
            &none,
            None
        )));
    }

    #[test]
    fn a_session_reads_its_task_log_alongside_workspace_commands() {
        let cwd = Path::new("/permission-test/work");
        let mut perms = SessionPermissions::load(Path::new("/permission-test/sessions/own"));
        perms.path_modes = vec![PathMode { path: cwd.display().to_string(), mode: PermissionMode::Edit, declared: false }];
        let log = "/permission-test/sessions/own/tasks/sh-1.log";
        let other = "/permission-test/sessions/other/tasks/sh-1.log";
        for coding in [false, true] {
            let check = |cmd: &str| {
                check_permission_for("Bash", Some(cmd), None, cwd, &perms, None, coding, None)
            };
            for cmd in [
                format!("tail -12 {log} ; git status --short"),
                format!("tail -12 {log} ; mkdir output"),
            ] {
                let result = check(&cmd);
                assert!(matches!(result, PermissionCheckResult::Allowed), "{cmd}: {result:?}");
            }
            for cmd in [
                format!("tail -12 {other} ; git status --short"),
                format!("tail -12 {other} ; mkdir output"),
                format!("tail -12 {log} ; touch {log}"),
                format!("tail -12 {log} > {log} ; git status --short"),
            ] {
                let result = check(&cmd);
                assert!(matches!(result, PermissionCheckResult::NeedsPrompt(_)), "{cmd}: {result:?}");
            }
        }
        perms.path_modes[0].mode = PermissionMode::Read;
        let cmd = format!("tail -12 {log} ; git add output");
        let result = check_permission("Bash", Some(&cmd), None, cwd, &perms, None);
        assert!(matches!(result, PermissionCheckResult::NeedsPrompt(_)), "{cmd}: {result:?}");
    }

    #[test]
    fn heredoc_bodies_are_text_not_targets() {
        // The 2026-11-10 shapes: a body full of paths written to a file.
        let cmd = "cat > /tmp/notes.md <<'EOF'\nThe binary lives at /usr/local/bin/ling\nand state in ~/.linggen/sessions/x — don't move it.\nEOF\ngit status";
        assert_eq!(targets(cmd), vec!["/tmp/notes.md"]);
        assert_eq!(classify_bash_command(cmd), BashClass::Write);
        // Unquoted delimiter, `<<-` with a tab-indented terminator, and a
        // file argument after the operator.
        let cmd = "tee -a ../log.txt <<-END\n/etc/passwd\n\tEND";
        assert_eq!(targets(cmd), vec!["/w/../log.txt"]);
        // Only cat and tee read a body as data: any other reader (here a
        // program not known to the gate) keeps its paths.
        let cmd = "ling-mem add --stdin <<EOF\nsee /Users/x/y.rs\nEOF";
        assert_eq!(targets(cmd), vec!["/Users/x/y.rs"]);
        // A here-string is not a heredoc; its word is judged as before.
        assert_eq!(targets("cat <<< /etc/hosts"), vec!["/etc/hosts"]);
    }

    #[test]
    fn heredoc_bodies_a_shell_runs_or_expands_are_still_judged() {
        // A shell runs the body as a script: its paths are real.
        let cmd = "bash <<'EOF'\ncat /etc/hosts\nEOF";
        assert_eq!(targets(cmd), vec!["/etc/hosts"]);
        let cmd = "cat <<'EOF' | sh\nrm -f /etc/x\nEOF";
        assert_eq!(targets(cmd), vec!["/etc/x"]);
        // Anything else that turns the body into commands or paths: a loop,
        // xargs, a pipe (also continued on the next line), an interpreter.
        let cmd = "cat <<'EOF' | xargs rm\n/etc/x\nEOF";
        assert_eq!(targets(cmd), vec!["/etc/x"]);
        let cmd = "while read f; do rm \"$f\"; done <<'EOF'\n/etc/x\nEOF";
        assert!(!targets(cmd).is_empty(), "{:?}", targets(cmd));
        let cmd = "cat <<'EOF' |\nrm /etc/x\nEOF\nsh";
        assert_eq!(targets(cmd), vec!["/etc/x"]);
        let cmd = "python3 - <<'EOF'\nopen('/etc/x', 'w')\np = \"/etc/y\"\nEOF";
        assert_eq!(targets(cmd), vec!["/etc/y"]);
        // An unquoted delimiter expands `$(…)` in the body: it stays dynamic.
        let cmd = "cat > /tmp/x <<EOF\n$(rm -rf ~/y)\nEOF";
        assert_eq!(classify_bash_command(cmd), BashClass::Admin);
    }

    #[test]
    fn grep_sed_awk_patterns_are_text_not_targets() {
        // The 2026-11-10 shape: a regex with slashes in it.
        assert_eq!(
            targets("grep -nE '/api/agent/(wait|status)' src/server/mcp_agent.rs"),
            Vec::<String>::new()
        );
        assert_eq!(
            targets("grep -rn -A 3 '/sessions/' /Users/x/repo/src"),
            vec!["/Users/x/repo/src"]
        );
        assert_eq!(
            targets("rg -g '*.rs' '/tasks/' ../other"),
            vec!["/w/../other"]
        );
        assert_eq!(
            targets("grep -e '/a/' -e '/b/' /etc/hosts"),
            vec!["/etc/hosts"]
        );
        assert_eq!(
            targets("sed -n '/^## /p' /tmp/../etc/x.md"),
            vec!["/tmp/../etc/x.md"]
        );
        assert_eq!(
            targets("awk -F/ '/ling/ {print $2}' /etc/hosts"),
            vec!["/etc/hosts"]
        );
        // `rg --files <dir>` lists a folder: no pattern.
        assert_eq!(targets("rg --files /etc"), vec!["/etc"]);
        // A pattern file and a redirect target are still paths.
        assert_eq!(targets("grep -f /etc/pats x"), vec!["/etc/pats"]);
        assert_eq!(targets("grep foo > /etc/out"), vec!["/etc/out"]);
        // A quoted path given to cat is still a target.
        assert_eq!(targets("cat '/etc/hosts' | grep '/x/'"), vec!["/etc/hosts"]);
    }

    /// Every command of `cmds` whose targets miss `/etc/x`, with what they were.
    fn missing_etc_x(cmds: &[&str]) -> Vec<String> {
        cmds.iter()
            .filter(|c| !targets(c).iter().any(|t| t == "/etc/x"))
            .map(|c| format!("{c:?}: {:?} {:?}", targets(c), classify_bash_command(c)))
            .collect()
    }

    /// Shapes whose heredoc body reaches something other than data: each
    /// keeps the body's paths as targets (review 2026-11-14).
    #[test]
    fn heredoc_bodies_reaching_anything_but_cat_or_tee_are_still_judged() {
        let cmds = [
            // Run later through a variable.
            "x=$(cat <<'EOF'\nrm -rf /etc/x\nEOF\n)\n$x",
            // `<<` that is not a heredoc swallowed the next line.
            "echo $((1<<2))\nrm -rf /etc/x",
            "((y = 1<<2))\nrm -rf /etc/x",
            "echo hi # <<EOF\nrm -rf /etc/x\nEOF",
            // Programs that act on what they read.
            "ed -s f <<'EOF'\nw /etc/x\nEOF",
            "make -f - <<'EOF'\nall:\n\trm -rf /etc/x\nEOF",
            "rsync --files-from=- . /w/b <<'EOF'\n/etc/x\nEOF",
            "ling-mem add --stdin <<'EOF'\nsee /etc/x\nEOF",
            // A grouped or continued line hides where the body goes.
            "(cat <<'EOF'\nall:\n\trm /etc/x\nEOF\n) | make -f -",
            "cat <<'EOF' \\\n| sh\nrm -rf /etc/x\nEOF",
            "{ cat <<'EOF'; } | sh\nrm -rf /etc/x\nEOF",
        ];
        let missing = missing_etc_x(&cmds);
        assert!(missing.is_empty(), "{missing:#?}");
    }

    #[test]
    fn a_pattern_given_by_a_flag_leaves_the_operands_as_files() {
        let cmds = [
            "grep -- -x /etc/x",
            "grep -e/a /etc/x",
            "grep -f/tmp/p /etc/x",
            "grep -rfp /etc/x",
            "grep --regex=a /etc/x",
            "grep --regexp a /etc/x",
            "sed -nep /etc/x",
            "sed --expression=p /etc/x",
            "sed --expr p /etc/x",
            "rg -e/a /etc/x",
            // A pattern flag after the first operand.
            "grep /etc/x -e .",
            "rg /etc/x -e .",
            "grep /etc/x -f p",
            // jq's `-e` is the exit status, not a program.
            "jq -R . -e /etc/x",
        ];
        let missing = missing_etc_x(&cmds);
        assert!(missing.is_empty(), "{missing:#?}");
    }

    /// Shapes this gate once read differently than the shell does (review
    /// 2026-11-14, each run in bash): the body's end moved, and commands
    /// after it were dropped as text.
    #[test]
    fn a_heredoc_the_shell_reads_differently_drops_nothing() {
        let cmds = [
            // An escaped space is part of the delimiter.
            "cat <<E\\ F\nx\nE F\nrm -rf /etc/x\nE",
            // An empty delimiter ends at the first empty line.
            "cat <<''\ncat <<'X'\n\nrm -rf /etc/x\nX",
            // The lines of a compound command share one output.
            "{\ncat <<'EOF'\n/etc/x\nEOF\n} | xargs rm",
            "(\ncat <<'EOF'\n/etc/x\nEOF\n) | xargs rm",
            "if true; then\ncat <<'EOF'\n/etc/x\nEOF\nfi | xargs rm",
            // A quote inside the other kind of quotes belongs to the delimiter.
            "cat <<'E\"F'\ndata\nE\"F\nrm -rf /etc/x\nEF",
            "cat <<\"E'F\"\ndata\nE'F\nrm -rf /etc/x\nEF",
            // Only space, tab and newline end the delimiter word.
            "cat <<'EOF'\r\nx\nEOF\r\nrm -rf /etc/x\nEOF",
            "cat <<EOF\u{a0}\nx\nEOF\u{a0}\nrm -rf /etc/x\nEOF",
            // `cat` made to mean something else.
            "shopt -s expand_aliases\nalias cat=sh\ncat <<'EOF'\nrm -rf /etc/x\nEOF",
            "PATH=/w/bin\ncat <<'EOF'\nrm -rf /etc/x\nEOF",
        ];
        let missing = missing_etc_x(&cmds);
        assert!(missing.is_empty(), "{missing:#?}");
    }

    /// Words the shell reads differently hide what follows them: such a
    /// command is unclear, and asks.
    #[test]
    fn a_command_read_differently_from_the_shell_is_unclear() {
        for cmd in [
            // A comment's apostrophe is no quote; `$'…'` escapes its own.
            "echo hi # it's\ncat /etc/x\necho '",
            ": # it's\necho ' \ncat <<X\n' ; rm -rf /etc/x\nX",
            "echo $'a\\'\ncat <<X\n' ; rm -rf /etc/x\nX",
            // A heredoc body left in: the shell does not split it into words.
            "ls | cat <<'EOF'\nit's\nEOF\ncat /etc/x # '",
            // A comment ends at its line's end, backslash or not.
            "echo hi # note \\\npython3 -c 'print(1)'",
            // A carriage return does not end a word: `-e\r` is one flag.
            "grep -v -e\r /etc/x",
        ] {
            assert_eq!(classify_bash_command(cmd), BashClass::Admin, "{cmd}");
        }
        // A plain comment and a here-string stay as they were.
        assert_eq!(
            classify_bash_command("ls -la # list files"),
            BashClass::Read
        );
        assert_eq!(
            classify_bash_command("grep -c foo <<< abc"),
            BashClass::Read
        );
    }

    #[test]
    fn a_redirection_glued_to_its_file_is_a_target() {
        let cmds = [
            "echo hi >/etc/x",
            "echo hi>/etc/x",
            "echo hi >>/etc/x",
            "cat a 2>/etc/x",
            "cat </etc/x",
            "ls &>/etc/x",
            "ls >|/etc/x",
            "cat <<'EOF'>/etc/x\nhi\nEOF",
            "cat <<EOF >/etc/x\nhi\nEOF",
            "cat >/etc/x<<EOF\nhi\nEOF",
            "cat <<EOF</etc/x\nhi\nEOF",
        ];
        let missing = missing_etc_x(&cmds);
        assert!(missing.is_empty(), "{missing:#?}");
        // Thrown away, a duplicated stream, or inside quotes: no file.
        for cmd in [
            "ls 2>/dev/null",
            "ls > /dev/null",
            "ls >/dev/null 2>&1",
            "echo 'a>/etc/x'",
        ] {
            assert_eq!(targets(cmd), Vec::<String>::new(), "{cmd}");
        }
    }

    /// BSD `grep --context` and `sed -l`, and a flag the one-true-awk does
    /// not know, take no value: the next word is the pattern, then the file.
    #[test]
    fn a_flag_that_is_a_switch_somewhere_takes_no_value() {
        let cmds = [
            "grep --context foo /etc/x",
            "sed -l p /etc/x",
            "sed -n -l p /etc/x",
            "awk -i '{print}' /etc/x",
            "awk --include '{print}' /etc/x",
            "awk --assign '{print}' /etc/x",
            // `-e` with a carriage return glued on is one word, not `-e` and
            // a pattern.
            "grep -v -e\r /etc/x",
            // GNU sed reads the empty word after `-i` as its script, and
            // the next word as a file (BSD: a suffix, then the script).
            "sed -n -i '' /etc/x",
            "sed -i '' /etc/x",
        ];
        let missing = missing_etc_x(&cmds);
        assert!(missing.is_empty(), "{missing:#?}");
    }

    #[test]
    fn a_scratch_path_is_free_but_running_code_is_not() {
        let cwd = dirs::home_dir().unwrap().join("a");
        let mut sp = SessionPermissions::default();
        sp.set_path_mode(&cwd.to_string_lossy(), PermissionMode::Edit);
        let allowed = |cmd: &str| {
            matches!(
                check_permission("Bash", Some(cmd), None, &cwd, &sp, None),
                PermissionCheckResult::Allowed
            )
        };
        // Data in and out of scratch space.
        assert!(allowed("jq . data.json > /tmp/out.json"));
        assert!(allowed("cat > /tmp/notes.md <<'EOF'\nsee /etc/x\nEOF"));
        // A program run from scratch space, or any code with its output there.
        for cmd in [
            "sh /tmp/x.sh",
            "python3 /tmp/x.py",
            "python3 -c 'print(1)' > /tmp/out",
            "cat > /tmp/x.sh <<'EOF'\nrm -rf /etc/x\nEOF\nsh /tmp/x.sh",
        ] {
            assert!(!allowed(cmd), "{cmd}");
        }
    }

    /// BSD sed takes the word after a bare `-i` as the backup suffix and
    /// the next as the script; GNU sed takes the first as the script. On
    /// macOS either sed may be installed: both words are read as scripts.
    #[test]
    fn sed_in_place_reads_the_script_where_this_system_may_find_it() {
        let class = classify_bash_command("sed -i p 'w out.txt' f");
        if cfg!(target_os = "macos") {
            assert_eq!(class, BashClass::Admin);
        } else {
            assert_eq!(class, BashClass::Write);
        }
        // The BSD form with an empty suffix, and the glued suffix, stay edits.
        for cmd in ["sed -i '' 's/a/b/' f", "sed -i.bak 's/a/b/' f"] {
            assert_eq!(classify_bash_command(cmd), BashClass::Write, "{cmd}");
        }
    }

    #[test]
    fn sleep_only_waits() {
        assert_eq!(classify_bash_command("sleep 30"), BashClass::Read);
        assert_eq!(classify_bash_command("sleep 1; rm x"), BashClass::Admin);
        assert_eq!(classify_bash_command("sleep $(rm x)"), BashClass::Admin);
    }

    #[test]
    fn test_dream_commands_allowed_with_linggen_admin_grant() {
        // End-to-end repro of the click-a-day → dream flow. The skill
        // grants admin on ~/.linggen (SKILL.md permission.paths) and runs
        // from cwd ~/.linggen. Both the skill script exec and the Phase 3 TTL
        // command (which contains jq's `//` operator) must run WITHOUT a
        // permission prompt.
        let Some(home) = dirs::home_dir() else { return };
        let cwd = home.join(".linggen");
        let mut sp = SessionPermissions::default();
        sp.set_path_mode(&cwd.to_string_lossy(), PermissionMode::Admin);

        let scan = "bash ~/.linggen/skills/sample-skill/scripts/run.sh 2026-05-29";
        assert!(
            matches!(
                check_permission("Bash", Some(scan), None, &cwd, &sp, None),
                PermissionCheckResult::Allowed
            ),
            "the skill script under admin ~/.linggen should be allowed",
        );

        let ttl = "set -e; TTL_DAYS=$(curl -s http://127.0.0.1:9527/mem/api/config 2>/dev/null \
                   | jq -r '.data.episodic_ttl_days // env.LING_MEM_EPISODIC_TTL_DAYS // 7'); \
                   ling-mem list --episodic --older-than \"${TTL_DAYS}d\" --format json \
                   | jq -c 'del(.vector)'";
        assert!(
            matches!(
                check_permission("Bash", Some(ttl), None, &cwd, &sp, None),
                PermissionCheckResult::Allowed
            ),
            "Phase 3 TTL command (with jq //) should be allowed, not re-prompt for admin on //",
        );
    }

    #[test]
    fn test_temp_dir_is_always_allowed_scratch() {
        let cwd = dirs::home_dir().unwrap_or_default().join(".linggen");
        let sp = SessionPermissions::default(); // no grants at all

        // A Bash write to /tmp (admin-class — unknown programs) is allowed
        // with NO grant: temp is always-available scratch.
        let cmd = "tail -n +2 ~/.linggen/memory/.scan-output.jsonl | jq -r '.x' \
                   > /tmp/dream_users.txt && wc -l /tmp/dream_users.txt";
        // (~/.linggen still needs its own grant; grant it so only /tmp is at issue.)
        let mut sp2 = SessionPermissions::default();
        sp2.set_path_mode(
            &dirs::home_dir().unwrap().join(".linggen").to_string_lossy(),
            PermissionMode::Admin,
        );
        assert!(
            matches!(
                check_permission("Bash", Some(cmd), None, &cwd, &sp2, None),
                PermissionCheckResult::Allowed
            ),
            "admin-class bash writing to /tmp should be allowed as scratch",
        );

        // A Write tool straight to a /tmp file is allowed with no grant.
        assert!(matches!(
            check_permission("Write", None, Some("/tmp/scratch.json"), &cwd, &sp, None),
            PermissionCheckResult::Allowed
        ));

        // Deny floor still wins even when the target is in temp.
        assert!(matches!(
            check_permission("Bash", Some("sudo rm -rf /tmp/x"), None, &cwd, &sp, None),
            PermissionCheckResult::Blocked(_)
        ));
    }

    #[test]
    fn test_check_permission_hardcoded_deny_overrides_admin() {
        let mut sp = SessionPermissions::default();
        sp.set_path_mode("~", PermissionMode::Admin);
        let cwd = dirs::home_dir().unwrap_or_default();

        let result = check_permission("Bash", Some("sudo rm -rf /"), None, &cwd, &sp, None);
        assert!(matches!(result, PermissionCheckResult::Blocked(_)));
    }

    /// The safety property phase 1 of the MCP client rests on: a tool from a
    /// server the USER added is gated, and gated *by default* — not by a rule
    /// someone has to remember to write for each one. The memory server's
    /// ungated pass is precisely what it must never inherit, and it doesn't
    /// come from the tier: every MCP tool sits at Admin here, and only a
    /// server's own `gated: false` waves its tools through.
    #[test]
    fn mcp_tools_are_admin_tier_never_chat() {
        assert_eq!(
            tool_action_tier("mcp__github__create_issue"),
            PermissionMode::Admin
        );
        assert_eq!(
            tool_action_tier("mcp__ling-mem__memory_search"),
            PermissionMode::Admin
        );
        // The contrast that makes the point.
        assert_eq!(tool_action_tier("AskUser"), PermissionMode::Chat);
    }

    #[test]
    fn test_tool_action_tier() {
        assert_eq!(tool_action_tier("Read"), PermissionMode::Read);
        assert_eq!(tool_action_tier("WebFetch"), PermissionMode::Read);
        assert_eq!(tool_action_tier("Write"), PermissionMode::Edit);
        assert_eq!(tool_action_tier("Bash"), PermissionMode::Admin);
    }

    /// Memory used to be two built-in tools pinned at Chat. It is ling-mem's
    /// own MCP server now, and nothing here knows its name: the static tier of
    /// any MCP tool is Admin, and memory's exemption comes from its server's
    /// declared `gated: false`, checked in `check_permission`. Re-introducing a
    /// built-in `Memory_*` would put a second memory surface in front of the
    /// model — this is the test that notices.
    #[test]
    fn memory_is_no_longer_a_built_in_tool() {
        assert!(crate::engine::tools::builtin_tier("Memory_query").is_none());
        assert!(crate::engine::tools::builtin_tier("Memory_write").is_none());
        assert_eq!(tool_action_tier("Memory_query"), PermissionMode::Admin);
    }

    /// What each reader of a written mode makes of every word, the hosts'
    /// words with them: a skill's or mission's path grant (`Grants`); a
    /// skill tool's `tier:` is `ActionClass`'s.
    #[test]
    fn each_reader_of_a_written_mode_word() {
        use PermissionMode::*;
        for (word, grant) in [
            ("chat", Chat),
            ("read", Read),
            ("edit", Edit),
            ("write", Edit),
            ("admin", Admin),
            ("Admin", Read),
            ("", Read),
            ("plan", Read),
            ("default", Read),
            ("acceptEdits", Read),
            ("auto", Read),
            ("bypassPermissions", Read),
        ] {
            assert_eq!(super::manifest::parse_mode_str(word), grant, "grant {word}");
        }
    }

    /// `PermissionMode`'s printed word, its serde word and its parse are
    /// one table: every mode round-trips, nothing else is a mode.
    #[test]
    fn a_mode_prints_serializes_and_parses_as_one_word() {
        for mode in PermissionMode::ALL {
            let word = mode.as_str();
            assert_eq!(mode.to_string(), word);
            assert_eq!(serde_json::to_value(mode).unwrap(), serde_json::json!(word));
            assert_eq!(serde_json::from_value::<PermissionMode>(serde_json::json!(word)).unwrap(), mode);
            assert_eq!(PermissionMode::parse(word), Some(mode));
            assert_eq!(PermissionMode::parse_written(word), Some(mode));
        }
        assert_eq!(PermissionMode::parse("write"), None);
        assert!(serde_json::from_value::<PermissionMode>(serde_json::json!("write")).is_err());
        assert_eq!(PermissionMode::parse_written("write"), Some(PermissionMode::Edit));
        for other in ["Admin", "", "plan", "default", "acceptEdits", "auto", "bypassPermissions"] {
            assert_eq!(PermissionMode::parse(other), None, "{other}");
            assert_eq!(PermissionMode::parse_written(other), None, "{other}");
        }
    }

    #[test]
    fn test_build_exceeds_ceiling_question() {
        let dirs = vec![
            "~/repo".to_string(),
            "~/repo/a".to_string(),
            "~/repo/a/b".to_string(),
        ];
        let labels = |mode: PermissionMode| -> Vec<String> {
            build_exceeds_ceiling_question("x", &mode, "~/repo/a/b/aaa.rs", &dirs)
                .options
                .into_iter()
                .map(|o| o.label)
                .collect()
        };
        // Below admin: each directory, the level everywhere, admin everywhere, Deny.
        assert_eq!(
            labels(PermissionMode::Read),
            [
                "grant:at:read:~/repo",
                "grant:at:read:~/repo/a",
                "grant:at:read:~/repo/a/b",
                "grant:all:read",
                "grant:all:admin",
                "Deny"
            ]
        );
        // Admin request: the directories, admin everywhere, Deny.
        assert_eq!(
            labels(PermissionMode::Admin),
            [
                "grant:at:admin:~/repo",
                "grant:at:admin:~/repo/a",
                "grant:at:admin:~/repo/a/b",
                "grant:all:admin",
                "Deny"
            ]
        );
        let q = build_exceeds_ceiling_question(
            "Edit src/main.rs",
            &PermissionMode::Edit,
            "~/repo/a/b/aaa.rs",
            &dirs,
        );
        let metadata = q.permission.unwrap();
        assert_eq!(metadata.path, "~/repo/a/b/aaa.rs");
        assert_eq!(metadata.mode, PermissionMode::Edit);
    }

    #[test]
    fn test_parse_exceeds_ceiling_answer() {
        use crate::engine::tools::AskUserAnswer;
        let answer = |index, selections: Vec<&str>| AskUserAnswer {
            question_index: index,
            selected: selections.into_iter().map(str::to_owned).collect(),
            custom_text: None,
        };
        let owned = |labels: &[&str]| labels.iter().map(|s| (*s).to_string()).collect::<Vec<_>>();
        let admin = PermissionMode::Admin;
        let admin_offer = owned(&[
            "grant:at:admin:~/repo",
            "grant:at:admin:~/repo/a",
            "grant:all:admin",
            "Deny",
        ]);
        assert_eq!(
            parse_exceeds_ceiling_answer(
                &[answer(0, vec!["grant:at:admin:~/repo/a"])],
                &admin,
                &admin_offer
            ),
            PermissionAction::AllowDirectory {
                all: false,
                mode: PermissionMode::Admin,
                path: "~/repo/a".to_string(),
            }
        );
        assert_eq!(
            parse_exceeds_ceiling_answer(
                &[answer(0, vec!["grant:all:admin"])],
                &admin,
                &admin_offer
            ),
            PermissionAction::AllowDirectory {
                all: true,
                mode: PermissionMode::Admin,
                path: "*".to_string(),
            }
        );
        assert_eq!(
            parse_exceeds_ceiling_answer(&[answer(0, vec!["Deny"])], &admin, &admin_offer),
            PermissionAction::Deny
        );
        // A path that was not on the card cannot be granted.
        assert_eq!(
            parse_exceeds_ceiling_answer(
                &[answer(0, vec!["grant:at:admin:/"])],
                &admin,
                &admin_offer
            ),
            PermissionAction::Deny
        );
        let read = PermissionMode::Read;
        let read_offer = owned(&[
            "grant:at:read:~/repo",
            "grant:all:read",
            "grant:all:admin",
            "Deny",
        ]);
        assert_eq!(
            parse_exceeds_ceiling_answer(&[answer(0, vec!["grant:all:admin"])], &read, &read_offer),
            PermissionAction::AllowDirectory {
                all: true,
                mode: PermissionMode::Admin,
                path: "*".to_string(),
            }
        );
        assert_eq!(
            parse_exceeds_ceiling_answer(
                &[answer(0, vec!["grant:at:read:~/repo"])],
                &read,
                &read_offer
            ),
            PermissionAction::AllowDirectory {
                all: false,
                mode: PermissionMode::Read,
                path: "~/repo".to_string(),
            }
        );
        assert_eq!(
            parse_exceeds_ceiling_answer(
                &[answer(0, vec!["grant:at:admin:~/repo"])],
                &read,
                &read_offer
            ),
            PermissionAction::Deny
        );
        for label in [
            "grant:directory:edit",
            "grant:all:read",
            "grant:all:root",
            "Allow",
            "Switch this folder to admin",
        ] {
            assert_eq!(
                parse_exceeds_ceiling_answer(&[answer(0, vec![label])], &admin, &admin_offer),
                PermissionAction::Deny,
                "{label} must deny"
            );
        }
        assert_eq!(
            parse_exceeds_ceiling_answer(
                &[answer(0, vec!["grant:all:admin", "Deny"])],
                &admin,
                &admin_offer
            ),
            PermissionAction::Deny
        );
        assert_eq!(
            parse_exceeds_ceiling_answer(
                &[answer(1, vec!["grant:all:admin"])],
                &admin,
                &admin_offer
            ),
            PermissionAction::Deny
        );
        assert_eq!(
            parse_exceeds_ceiling_answer(&[], &admin, &admin_offer),
            PermissionAction::Deny
        );
    }

    #[test]
    fn test_permission_target_summary_bash() {
        let args = serde_json::json!({ "cmd": "cargo build" });
        assert_eq!(
            permission_target_summary("Bash", &args, Path::new("/tmp")),
            "cargo build"
        );
        // A long command is cut between characters, never inside one.
        let args = serde_json::json!({ "cmd": format!("echo {}", "修".repeat(40)) });
        let cut = permission_target_summary("Bash", &args, Path::new("/tmp"));
        assert!(cut.ends_with("...") && cut.len() <= 80, "{cut}");
    }

    #[test]
    fn directory_buttons_run_from_the_repo_root_to_the_file() {
        let root = outside_temp();
        let root = root.path();
        let repo = root.join("repo");
        std::fs::create_dir_all(repo.join("a/b/c")).unwrap();
        std::fs::create_dir(repo.join(".git")).unwrap();
        let file = repo.join("a/b/c/aaa.rs");
        std::fs::write(&file, "x").unwrap();
        let sp = SessionPermissions::default();
        let result = check_permission(
            "Write",
            None,
            Some(file.to_str().unwrap()),
            &repo,
            &sp,
            None,
        );
        match result {
            PermissionCheckResult::NeedsPrompt(PromptKind::ExceedsCeiling {
                directories,
                path,
                ..
            }) => {
                assert!(path.ends_with("aaa.rs"), "{path}");
                assert!(directories[0].ends_with("/repo"), "{}", directories[0]);
                assert!(directories.iter().any(|dir| dir.ends_with("/repo/a")));
                assert!(
                    directories.last().unwrap().ends_with("/c"),
                    "{directories:?}"
                );
            }
            other => panic!("expected a prompt, got {other:?}"),
        }
    }

    /// A granted workspace `ws/` with `ws/skills/` inside it and a sibling
    /// `other/` beside it (`outside_temp`), gone with the value.
    struct GrantedWorkspace {
        ws: std::path::PathBuf,
        _root: tempfile::TempDir,
    }

    impl std::ops::Deref for GrantedWorkspace {
        type Target = std::path::PathBuf;
        fn deref(&self) -> &Self::Target {
            &self.ws
        }
    }

    fn granted_workspace() -> (GrantedWorkspace, SessionPermissions) {
        let root = outside_temp();
        std::fs::create_dir_all(root.path().join("ws/skills")).unwrap();
        std::fs::create_dir_all(root.path().join("other")).unwrap();
        let ws = root.path().join("ws").canonicalize().unwrap();
        let mut sp = SessionPermissions::default();
        sp.set_path_mode(&ws.to_string_lossy(), PermissionMode::Admin);
        (GrantedWorkspace { ws, _root: root }, sp)
    }

    fn bash(cmd: &str, cwd: &std::path::Path, sp: &SessionPermissions) -> PermissionCheckResult {
        check_permission("Bash", Some(cmd), None, cwd, sp, None)
    }

    fn prompted_path(r: PermissionCheckResult) -> String {
        match r {
            PermissionCheckResult::NeedsPrompt(PromptKind::ExceedsCeiling { path, .. }) => path,
            other => panic!("expected a prompt, got {other:?}"),
        }
    }

    /// The shell is standing somewhere else. `cd <write_dir> && rm rel` is
    /// judged inside that folder: the request names the real file, and a
    /// removal there is not asked.
    #[test]
    fn a_relative_removal_after_cd_is_judged_in_that_folder() {
        let (ws, sp) = granted_workspace();
        let elsewhere = ws.parent().unwrap().to_path_buf();
        let rel = "crates/linggen-engine/src/engine/permission/bench_tests.rs";
        let cmd = format!("cd {} && rm -f {rel}", ws.display());
        let targets = command_targets(&cmd, &elsewhere);
        let real = ws.join(rel);
        assert!(
            targets.iter().any(|p| p == &real),
            "from {}: {targets:?}",
            elsewhere.display()
        );
        assert!(
            matches!(bash(&cmd, &elsewhere, &sp), PermissionCheckResult::Allowed),
            "{:?}",
            bash(&cmd, &elsewhere, &sp)
        );
        // The same removal outside the grant names that folder. The card
        // may lead with the `cd` destination; either way it is the folder
        // the command reaches, not where the shell was standing.
        let outside = elsewhere.join("other").canonicalize().unwrap();
        let cmd = format!("cd {} && rm -f secret.txt", outside.display());
        let real = outside.join("secret.txt");
        assert!(
            command_targets(&cmd, &ws).iter().any(|p| p == &real),
            "{:?}",
            command_targets(&cmd, &ws)
        );
        let path = prompted_path(bash(&cmd, &ws, &sp));
        assert!(
            path.starts_with(&outside.display().to_string()),
            "{path} (shell was {})",
            ws.display()
        );
    }

    /// The command from sess-1797534336-4a91abd0: `cd <write_dir> && rm rel
    /// && python3 - <<'EOF'`. Parentheses in the heredoc are the program's
    /// text. They used to freeze the folder, so the removal was shown under
    /// the cargo registry the shell had stood in earlier.
    #[test]
    fn a_heredoc_after_cd_does_not_pin_the_removal_to_the_old_folder() {
        let (ws, sp) = granted_workspace();
        let elsewhere = ws.parent().unwrap().to_path_buf();
        let rel = "crates/linggen-engine/src/engine/permission/bench_tests.rs";
        let cmd = format!(
            "cd {ws} && rm -f {rel} && python3 - <<'EOF'\n\
             s=open(p).read()\n\
             open(p,'w').write(s)\n\
             EOF\n\
             git diff --stat",
            ws = ws.display()
        );
        let real = ws.join(rel);
        let targets = command_targets(&cmd, &elsewhere);
        assert!(
            targets.iter().any(|p| p == &real),
            "from {}: {targets:?}",
            elsewhere.display()
        );
        assert!(
            targets.iter().all(|p| p != &elsewhere.join(rel)),
            "pinned to the old folder: {targets:?}"
        );
        assert!(
            matches!(bash(&cmd, &elsewhere, &sp), PermissionCheckResult::Allowed),
            "{:?}",
            bash(&cmd, &elsewhere, &sp)
        );
    }

    #[test]
    fn an_upward_path_after_cd_is_resolved_from_where_the_shell_stands() {
        let (ws, sp) = granted_workspace();
        let cmd = format!(
            "cd {}/skills 2>/dev/null && git status; ls -d ../skills-wt-* | head",
            ws.display()
        );
        assert!(matches!(
            bash(&cmd, &ws, &sp),
            PermissionCheckResult::Allowed
        ));
        // `cd` is followed through `;` and a flag too.
        let cmd = format!("cd -P {}/skills; cat ../README", ws.display());
        assert!(matches!(
            bash(&cmd, &ws, &sp),
            PermissionCheckResult::Allowed
        ));
    }

    #[test]
    fn a_path_that_really_leaves_the_grant_still_asks_and_offers_a_grant_that_covers_it() {
        let (ws, sp) = granted_workspace();
        let outside = ws.parent().unwrap().join("other");
        // No `cd`: `..` is the session folder's parent.
        let path = prompted_path(bash("ls ../other", &ws, &sp));
        assert_ne!(
            shellexpand_home(&path),
            *ws,
            "offered the grant already held"
        );
        assert!(
            outside.starts_with(shellexpand_home(&path)),
            "{path} does not cover {outside:?}"
        );
        // After a `cd`, two levels up still leaves it.
        let cmd = format!("cd {}/skills && ls ../../other", ws.display());
        let path = prompted_path(bash(&cmd, &ws, &sp));
        assert_ne!(shellexpand_home(&path), *ws);
    }

    #[test]
    fn a_cd_that_cannot_be_followed_resolves_from_the_session_folder() {
        let (ws, sp) = granted_workspace();
        // A missing directory, a variable, a subshell: not followed.
        for cmd in [
            format!("cd {}/nope; ls ../../other", ws.display()),
            "cd $SOME_DIR && ls ../other".to_string(),
            format!("(cd {}/skills; ls ../other)", ws.display()),
        ] {
            assert!(
                matches!(bash(&cmd, &ws, &sp), PermissionCheckResult::NeedsPrompt(_)),
                "{cmd}"
            );
        }
    }

    #[test]
    fn the_dotdot_escape_stays_closed_after_a_cd() {
        let (ws, sp) = granted_workspace();
        // A cd into scratch space does not make a `..` out of it free.
        let r = bash("cd /tmp && cat ../etc/hosts", &ws, &sp);
        assert!(matches!(r, PermissionCheckResult::NeedsPrompt(_)), "{r:?}");
        // Walking up out of the grant with `cd ..` and then further.
        let cmd = format!("cd {} && cd .. && ls ../..", ws.display());
        let r = bash(&cmd, &ws, &sp);
        assert!(matches!(r, PermissionCheckResult::NeedsPrompt(_)), "{r:?}");
        // A cd that cannot be resolved (a quoted variable, a bare variable)
        // is not trusted: the paths after it still ask.
        for cmd in [
            r#"cd "$HOME/x" && cat ../../etc/hosts"#,
            "cd $SOME_DIR && cat ../../etc/hosts",
            "cd ~root && cat ../etc/hosts",
        ] {
            let r = bash(cmd, &ws, &sp);
            assert!(
                matches!(r, PermissionCheckResult::NeedsPrompt(_)),
                "{cmd}: {r:?}"
            );
        }
    }

    #[test]
    fn a_cd_is_not_followed_past_a_pipe_an_or_or_a_background() {
        let (ws, sp) = granted_workspace();
        // Session folder is `ws`; `skills/..` would be `ws`, but the shell
        // never moved, so `..` really is ws's parent — outside the grant.
        for cmd in [
            "cd skills | cat ../other/secret",
            "cd skills|cat ../other/secret",
            "cd skills || ls ../other",
            "cd skills||ls ../other",
            "cd skills & ls ../other",
            "cd skills& ls ../other",
            "cd skills &ls ../other",
            "cat x | cd skills && ls ../other",
            "false && cd skills; ls ../other",
            "cd; ls ../other",
        ] {
            let r = bash(cmd, &ws, &sp);
            assert!(
                matches!(r, PermissionCheckResult::NeedsPrompt(_)),
                "{cmd}: {r:?}"
            );
        }
    }

    #[test]
    fn a_cd_is_followed_across_and_semicolon_and_newline() {
        let (ws, sp) = granted_workspace();
        for cmd in [
            "cd skills && ls ../other",
            "cd skills&&ls ../other",
            "cd skills; ls ../other",
            "cd skills;ls ../other",
            "cd skills\nls ../other",
            "cd skills 2>&1 && ls ../other",
            "cd skills && ls ../other | head",
        ] {
            // `../other` from `ws/skills` is `ws/other`, inside the grant.
            let r = bash(cmd, &ws, &sp);
            assert!(matches!(r, PermissionCheckResult::Allowed), "{cmd}: {r:?}");
        }
    }

    #[test]
    fn folder_chain_keeps_the_callers_directory_across_a_pipeline() {
        let (ws, sp) = granted_workspace();
        let check = |cmd: &str| check_permission_for("Bash", Some(cmd), None, &ws, &sp, None, true, None);
        for cmd in [
            format!("cd {}/skills && node --test tests/*.test.mts 2>&1 | tail -10; cd .. && git status --short", ws.display()),
            "(cd /tmp && ls); git status".into(),
        ] {
            assert!(matches!(check(&cmd), PermissionCheckResult::Allowed), "{cmd}: {:?}", check(&cmd));
        }
        let outside = "cd skills && cd ../.. && ls";
        assert!(matches!(check(outside), PermissionCheckResult::NeedsPrompt(_)));
        let unknown = r#"cd "$X" && rm a"#;
        assert_eq!(classify_bash_command(unknown), BashClass::Admin);
        let mut edit_only = sp.clone();
        edit_only.path_modes[0].mode = PermissionMode::Edit;
        assert!(matches!(check_permission_for("Bash", Some(unknown), None, &ws, &edit_only, None, true, None), PermissionCheckResult::NeedsPrompt(_)));
    }

    fn shellexpand_home(p: &str) -> std::path::PathBuf {
        match p.strip_prefix("~/") {
            Some(rest) => dirs::home_dir().unwrap().join(rest),
            None => std::path::PathBuf::from(p),
        }
    }
}
