//! Locks on "the Mac's host is its account's" (doc/permission-spec.md § The
//! Mac's host is its account's): the one place that decides it is
//! `engine::session_policy::host_is_theirs`; these pin the spots that read
//! this Mac's own readings and the one door every turn nobody typed passes.

use crate::server::lock_scan::production_code;

/// Files whose production code holds `needle`, with a count each.
fn found(needle: &str) -> Vec<(String, usize)> {
    let mut out: Vec<(String, usize)> = production_code(&["src", "crates/linggen-engine/src"])
        .into_iter()
        // This file names what it scans for; a test file is no reader.
        .filter(|(rel, _)| rel != "src/server/host_lock.rs" && !rel.ends_with("tests.rs"))
        .map(|(rel, code)| (rel, code.matches(needle).count()))
        .filter(|(_, n)| *n > 0)
        .collect();
    out.sort();
    out
}

fn files(needle: &str) -> Vec<String> {
    found(needle).into_iter().map(|(rel, _)| rel).collect()
}

/// This Mac's own readings (its disk, the devices connected to it) are read
/// for a turn only by the world block, behind `Look::host`, and for this
/// Mac's own account's devices by `share` (the publish loop, addressed by
/// account). A third reader would be a way round the rule.
#[test]
fn the_macs_own_readings_are_read_in_two_places() {
    assert_eq!(
        found("own_lines("),
        [
            // The definition and `share`.
            (
                "crates/linggen-engine/src/perception/state.rs".to_string(),
                2
            ),
            (
                "crates/linggen-engine/src/perception/world.rs".to_string(),
                1
            ),
        ]
    );
    // The page in front of this Mac: the world block alone.
    assert_eq!(
        found("front_line("),
        [(
            "crates/linggen-engine/src/perception/world.rs".to_string(),
            2
        )]
    );
    let world = production_code(&["crates/linggen-engine/src/perception"])
        .into_iter()
        .find(|(rel, _)| rel.ends_with("perception/world.rs"))
        .map(|(_, code)| code)
        .unwrap();
    let groups = world.split("pub fn groups(").nth(1).unwrap();
    let gate = groups
        .find("if look.host")
        .expect("own lines behind look.host");
    assert!(
        gate < groups.find("own_lines(").unwrap(),
        "own lines read before the gate"
    );
    assert!(
        groups.contains(".filter(|_| look.host)"),
        "the front line is behind look.host"
    );
}

/// A turn nobody typed is judged by whose session it runs in
/// (`chat::policy::session_turn`); there is no "the engine's own" policy to
/// fall back on in another person's session.
#[test]
fn a_turn_nobody_typed_is_judged_by_its_session() {
    assert!(
        found("TurnBy::Engine").is_empty(),
        "{:?}",
        found("TurnBy::Engine")
    );
    assert_eq!(
        files("TurnBy::InSession("),
        [
            "src/server/chat/light.rs",
            "src/server/chat/plan_flow.rs",
            "src/server/chat/policy.rs",
            "src/server/resident/triggers.rs",
            "src/server/resident/turn.rs",
            "src/server/tasks.rs",
        ]
    );
    // Every one of them asks the one door first.
    for file in files("TurnBy::InSession(") {
        if file.ends_with("chat/policy.rs") {
            continue;
        }
        assert!(
            found("session_turn(").iter().any(|(rel, _)| *rel == file),
            "{file} names TurnBy::InSession without asking session_turn"
        );
    }
    // Where a turn's policy is chosen at all.
    assert_eq!(
        files("turn_policy("),
        [
            "src/server/chat/admin.rs",
            "src/server/chat/handler.rs",
            "src/server/chat/light.rs",
            "src/server/chat/plan_flow.rs",
            "src/server/chat/policy.rs",
            "src/server/live_talk/turn.rs",
            "src/server/live_talk/watch.rs",
            "src/server/push/compose.rs",
            "src/server/resident/triggers.rs",
            "src/server/resident/turn.rs",
            "src/server/tasks.rs",
        ]
    );
}

/// Whether a run may reach the host is asked through `host_is_theirs` alone:
/// the toolset (`off_host`), the world, `sense` and `press:` (`Tools::host_is_theirs`),
/// opening an app's page unasked (`Tools::in_the_owners_talk`),
/// the memory a typed turn carries (`SessionSpec::typed`).
#[test]
fn whose_host_it_is_is_asked_in_one_place() {
    assert_eq!(
        files("session_policy::host_is_theirs("),
        [
            "crates/linggen-engine/src/engine/session_spec/mod.rs",
            "crates/linggen-engine/src/engine/tools/mod.rs",
        ]
    );
    assert_eq!(
        files(".host_is_theirs()"),
        [
            "crates/linggen-engine/src/engine/prompt/whose_mac.rs",
            "crates/linggen-engine/src/engine/prompt/world.rs",
            "crates/linggen-engine/src/engine/tools/builtin/sense.rs",
            "crates/linggen-engine/src/engine/tools/mod.rs",
            "crates/linggen-engine/src/engine/tools/press.rs",
            "crates/linggen-engine/src/engine/turn_place/toolset.rs",
        ]
    );
}
