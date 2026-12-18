//! The lock: `SessionSpec::apply` is the one writer of a session's prompt
//! profile, tool restriction, interactivity, world and framing. A new
//! writer anywhere else fails here until it is looked at and listed.

use std::path::{Path, PathBuf};

/// What writes one of the spec's fields.
const WRITES: &[&str] = &[
    "prompt_profile",
    ".session_toolset",
    ".consumer_allowed_tools",
    ".consumer_allowed_skills",
    ".skill_allowed_tools",
    ".interactive",
    ".ask_caller",
    ".session_creator",
    ".session_policy",
];

/// Calls that narrow a profile in place.
const NARROWS: &[&str] = &["narrow_for_creator(", "scope_to_app("];

/// The writers allowed outside the spec, by file: how many, and why.
const LISTED: &[(&str, usize, &str)] = &[
    (
        "crates/linggen-engine/src/engine/turn_place/bind.rs",
        8,
        "a turn's place narrows the turn and puts it back (the skill's tool scope among it); \
         where the agent keeps its own tools, a scope left by an earlier turn is lifted",
    ),
    (
        "crates/linggen-engine/src/engine/skill_activation.rs",
        3,
        "a skill taken up scopes the skills it may name and the tools it may use (`skill_allowed_tools`, two writers)",
    ),
    (
        "crates/linggen-engine/src/engine/tools/delegation.rs",
        1,
        "a Task child takes its parent's grants (the spec set the same)",
    ),
    (
        "crates/linggen-engine/src/engine/prompt/profile.rs",
        5,
        "the narrowing rules themselves, and their test",
    ),
    (
        "crates/linggen-engine/src/engine/permission/mod.rs",
        3,
        "tests",
    ),
    ("crates/linggen-engine/src/engine/tool_exec.rs", 1, "a test"),
    ("crates/linggen-engine/src/engine/permission/ceiling_tests.rs", 1, "a test"),
    ("crates/linggen-engine/src/engine/tools/builtin/app_tool.rs", 1, "a test"),
    ("crates/linggen-engine/src/engine/mod.rs", 4, "tests"),
    ("crates/linggen-engine/src/engine/types.rs", 3, "tests"),
    (
        "crates/linggen-engine/src/engine/prompt/notes.rs",
        4,
        "tests",
    ),
    (
        "crates/linggen-engine/src/engine/prompt/persona_tests.rs",
        2,
        "tests",
    ),
    (
        "crates/linggen-engine/src/engine/prompt/world/tests.rs",
        6,
        "tests",
    ),
];

/// Assignments to `field` (or to one of its fields, for the profile): an
/// `=` that is not `==`.
fn assignments(text: &str, field: &str) -> usize {
    text.match_indices(field)
        .filter(|(at, _)| {
            let rest = text[at + field.len()..]
                .trim_start_matches(|c: char| c == '.' || c == '_' || c.is_ascii_alphanumeric());
            let rest = rest.trim_start();
            rest.starts_with('=') && !rest.starts_with("==")
        })
        .count()
}

fn writers(text: &str) -> usize {
    let writes: usize = WRITES.iter().map(|f| assignments(text, f)).sum();
    let narrows: usize = NARROWS.iter().map(|n| text.matches(n).count()).sum();
    writes + narrows
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

#[test]
fn the_spec_is_the_one_writer_of_a_sessions_behaviour() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut files = Vec::new();
    for dir in ["src", "crates/linggen-engine/src"] {
        rust_files(&root.join(dir), &mut files);
    }
    for file in files {
        let rel = file
            .strip_prefix(&root)
            .unwrap()
            .to_string_lossy()
            .to_string();
        if rel.starts_with("crates/linggen-engine/src/engine/session_spec/") {
            continue;
        }
        let found = writers(&std::fs::read_to_string(&file).unwrap());
        let want = LISTED.iter().find(|(f, _, _)| *f == rel).map_or(0, |e| e.1);
        assert_eq!(
            found, want,
            "{rel} writes a session's behaviour: go through SessionSpec::apply, or list it"
        );
    }
}

/// Whole-table replacement can overwrite the permission flags too. Count
/// it as a writer even when a site only intends to change the grants.
#[test]
fn permission_flag_writers_are_accounted_for() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/engine");
    let mut files = Vec::new();
    rust_files(&root, &mut files);
    for file in files {
        let rel = file.strip_prefix(&root).unwrap().to_str().unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        let (flags, tables) = match rel {
            "session_spec/apply.rs" => (2, 0), // The ceiling-aware setter.
            "session_spec/lock_tests.rs" => (1, 0), // Assignment scanner fixture.
            "mod.rs" => (0, 2),                // Load; test fixture.
            "turn_place/bind.rs" => (2, 1),    // Restore the same flags with the own-place grants.
            "tools/delegation.rs" => (1, 0),   // Inherit the parent's flag.
            "tool_exec.rs" => (1, 4),          // Preserve flags on a grant update; fixtures.
            "permission/mod.rs" => (3, 0),     // Tests.
            "permission/ceiling_tests.rs" => (1, 0), // Test.
            "tool_exec/app_gate_tests.rs"
            | "tool_exec_app_action_tests.rs"
            | "turn_place/bind/grants_tests.rs"
            | "live_loop/tests.rs"
            | "session_spec/tests.rs" => (0, 1), // Tests.
            _ => (0, 0),
        };
        assert_eq!(
            assignments(&text, ".interactive") + assignments(&text, ".ask_caller"),
            flags,
            "{rel}: permission flag writers must go through the session spec",
        );
        let replacements = text
            .match_indices(".session_permissions")
            .filter(|(at, field)| {
                let rest = text[at + field.len()..].trim_start();
                rest.starts_with('=') && !rest.starts_with("==")
            })
            .count();
        assert_eq!(
            replacements, tables,
            "{rel}: replacing permissions also replaces the flags",
        );
    }
}

/// Calls that write a session's grant table.
const GRANTS: &[&str] = &["set_path_mode(", "declare_path_mode(", "apply_grants("];

/// The grant writers allowed outside the spec's preset grants (`grants.rs`),
/// by file: how many, and why. A skill's, a mission's and a delegate's
/// grants go through `stamp`; none of them is listed.
const GRANT_WRITERS: &[(&str, usize, &str)] = &[
    (
        "crates/linggen-engine/src/engine/permission/store.rs",
        7,
        "the writers themselves: the person's answer (grant_from_answer keeps the session's own folder), a skill's block, and their tests",
    ),
    (
        "crates/linggen-engine/src/engine/permission/manifest.rs",
        2,
        "the frontmatter helper itself (a mission test uses it)",
    ),
    (
        "crates/linggen-engine/src/engine/tool_exec.rs",
        8,
        "permission test fixtures, including the read-only and secret cases",
    ),
    (
        "src/server/api/permissions.rs",
        1,
        "a person's change from the permission badge",
    ),
    (
        "crates/linggen-engine/src/engine/agent/mod.rs",
        1,
        "that same change carried into the live engines",
    ),
    (
        "crates/linggen-engine/src/engine/mod.rs",
        5,
        "a new person's session starts at the configured level; tests (one a coding turn that may edit)",
    ),
    ("src/server/mcp_agent.rs", 1, "a test"),
    ("crates/linggen-engine/src/engine/tool_exec_app_action_tests.rs", 2, "tests"),
    ("crates/linggen-engine/src/engine/permission/read_policy_tests.rs", 1, "a test"),
    ("crates/linggen-engine/src/engine/permission/write_guard_tests.rs", 1, "a test"),
    ("crates/linggen-engine/src/engine/permission/sensitive.rs", 1, "its tests"),
    ("crates/linggen-engine/src/engine/permission/ceiling_tests.rs", 2, "a test"),
    ("crates/linggen-engine/src/engine/permission/full_reads_tests.rs", 1, "a test"),
    (
        "crates/linggen-engine/src/extensions/missions/mod.rs",
        1,
        "a test",
    ),
    (
        "crates/linggen-engine/src/engine/tools/delegation.rs",
        2,
        "a test",
    ),
    (
        "crates/linggen-engine/src/engine/turn_place/bind/grants_tests.rs",
        1,
        "a test",
    ),
    (
        "crates/linggen-engine/src/engine/turn_place/toolset/tests.rs",
        10,
        "tests",
    ),
    (
        "crates/linggen-engine/src/engine/permission/mod.rs",
        31,
        "tests",
    ),
    (
        "crates/linggen-engine/src/engine/permission/gate_copy_tests.rs",
        2,
        "tests",
    ),
    (
        "crates/linggen-engine/src/engine/permission/outward_tests.rs",
        4,
        "tests",
    ),
    (
        "crates/linggen-engine/src/engine/permission/coding_session_tests.rs",
        2,
        "tests",
    ),
    (
        "crates/linggen-engine/src/engine/permission/readable_shapes_tests.rs",
        1,
        "tests",
    ),
    (
        "crates/linggen-engine/src/engine/live_loop/tests.rs",
        1,
        "tests",
    ),
];

#[test]
fn preset_grants_are_written_in_one_place() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut files = Vec::new();
    for dir in ["src", "crates/linggen-engine/src"] {
        rust_files(&root.join(dir), &mut files);
    }
    for file in files {
        let rel = file
            .strip_prefix(&root)
            .unwrap()
            .to_string_lossy()
            .to_string();
        if rel.starts_with("crates/linggen-engine/src/engine/session_spec/") {
            continue;
        }
        let text = std::fs::read_to_string(&file).unwrap();
        let found: usize = GRANTS.iter().map(|g| text.matches(g).count()).sum();
        let want = GRANT_WRITERS
            .iter()
            .find(|(f, _, _)| *f == rel)
            .map_or(0, |e| e.1);
        assert_eq!(
            found, want,
            "{rel} writes a session's grants: go through PresetGrants, or list it"
        );
    }
}

/// What sets a session's work tag. The tag lets a session run programs in
/// its folder without asking, so a session must never give it to itself.
const WORK_WRITES: &[&str] = &["ask_work(", ".work = ", "work: Some(", "Work::Code"];

/// Who may set it, by file: the person's create and Coding switch (`POST`
/// and `PATCH /api/sessions`), and an `agent_run` caller for the run it
/// makes. No tool and no engine path is here.
const WORK_WRITERS: &[(&str, usize, &str)] = &[
    (
        "src/server/api/sessions.rs",
        2,
        "a new session, the Coding switch",
    ),
    (
        "src/server/mcp_agent.rs",
        1,
        "an agent_run caller's new run",
    ),
    (
        "src/server/old_claude.rs",
        1,
        "the person's Continue in Linggen on an old Claude session",
    ),
    (
        "crates/linggen-engine/src/engine/prompt/work.rs",
        1,
        "reads the tag (a match arm)",
    ),
    (
        "src/server/live_talk/mode_tests.rs",
        1,
        "a test: a coding session's talk starts in cascade",
    ),
];

#[test]
fn a_session_never_sets_its_own_work_tag() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut files = Vec::new();
    for dir in ["src", "crates/linggen-engine/src"] {
        rust_files(&root.join(dir), &mut files);
    }
    for file in files {
        let rel = file
            .strip_prefix(&root)
            .unwrap()
            .to_string_lossy()
            .to_string();
        if rel.starts_with("crates/linggen-engine/src/engine/session_spec/") {
            continue;
        }
        let text = std::fs::read_to_string(&file).unwrap();
        let found: usize = WORK_WRITES.iter().map(|w| text.matches(w).count()).sum();
        let want = WORK_WRITERS
            .iter()
            .find(|(f, _, _)| *f == rel)
            .map_or(0, |e| e.1);
        assert_eq!(
            found, want,
            "{rel} sets a session's work tag: only a person or a run's caller may"
        );
    }
    assert!(WORK_WRITERS
        .iter()
        .all(|(f, _, _)| !f.contains("/engine/tools/")));
}

/// The store, the perception layer, the config and the paths sit below the
/// engine: no production code in them names it, nor the extensions above it.
/// What they need from it (the permission mode, a turn's place, the built-in
/// agent ids, the project-root walk) lives in leaf modules they all share.
/// Test code is not counted: a test may build an engine to check the config
/// against it.
#[test]
fn store_and_perception_do_not_add_upward_edges() {
    use crate::project_root::project_walk_tests::without_test_modules;
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let upward: &[&str] = &["crate::engine::", "crate::extensions::"];
    let mut scanned: Vec<(PathBuf, &[&str])> = vec![
        (root.join("config.rs"), upward),
        (root.join("paths.rs"), upward),
    ];
    let mut state_fs = Vec::new();
    rust_files(&root.join("state_fs"), &mut state_fs);
    scanned.extend(state_fs.into_iter().map(|file| (file, upward)));
    let mut perception = Vec::new();
    rust_files(&root.join("perception"), &mut perception);
    let perception_upward: &[&str] = &[
        "crate::agent::",
        "crate::engine::agent::",
        "crate::extensions::",
    ];
    scanned.extend(perception.into_iter().map(|file| (file, perception_upward)));
    assert!(scanned.len() > 10, "the scan found no files");
    for (file, paths) in scanned {
        let text = without_test_modules(&std::fs::read_to_string(&file).unwrap());
        let found: Vec<&&str> = paths.iter().filter(|path| text.contains(**path)).collect();
        let rel = file.strip_prefix(&root).unwrap();
        assert!(
            found.is_empty(),
            "{} names {found:?}: take it from a leaf module (permission_mode, agent_ids, \
             state_fs::turn_place, project_root) instead",
            rel.display()
        );
    }
}

#[test]
fn an_assignment_is_told_from_a_comparison() {
    assert_eq!(
        assignments("e.session_permissions.interactive = false;", ".interactive"),
        1
    );
    assert_eq!(assignments("if p.interactive == x {}", ".interactive"), 0);
    assert_eq!(
        assignments("e.prompt_profile.include_memory = false;", "prompt_profile"),
        1
    );
    assert_eq!(
        assignments("let p = &e.prompt_profile;", "prompt_profile"),
        0
    );
    assert_eq!(
        assignments("let session_creator = x;", ".session_creator"),
        0
    );
}
