//! Tests of a talk's modes (`mode`).

use super::*;
use crate::engine::session_spec::{preset_of, Preset};
use crate::server::resident::Origin;
use crate::state_fs::sessions::SessionMember;

fn meta(id: &str, creator: &str, skill: Option<&str>) -> SessionMeta {
    SessionMeta {
        id: id.into(),
        creator: creator.into(),
        skill: skill.map(str::to_string),
        agents: vec![SessionMember::new("ling")],
        ..Default::default()
    }
}

fn decl(modes: &[&str]) -> LiveDecl {
    LiveDecl {
        modes: modes.iter().map(|m| m.to_string()).collect(),
        ..Default::default()
    }
}

/// One session of every preset.
fn every_preset() -> Vec<SessionMeta> {
    let one_off = SessionMeta {
        params: [("save".to_string(), "a".to_string())].into(),
        ..meta("sess-1-save", "user", Some("dice"))
    };
    let withheld = SessionMeta {
        withheld_tools: vec!["mcp__memory".into()],
        ..meta("sess-1-scratch", "user", Some("dice"))
    };
    let old = SessionMeta {
        runtime: crate::state_fs::sessions::SessionRuntime::ClaudeAgentSdk,
        ..meta("sess-1-c", "user", None)
    };
    let metas = vec![
        meta("sess-1-chat", "user", None),
        meta("sess-1-app", "user", Some("dice")),
        meta(
            &crate::state_fs::day_session::id_of(
                chrono::NaiveDate::from_ymd_opt(2026, 12, 8).unwrap(),
            ),
            "user",
            None,
        ),
        meta(
            &format!("sess-{}", crate::engine::agent::COMPANION_AGENT_ID),
            "user",
            None,
        ),
        meta("sess-handoff-1", "agent", None),
        meta("sess-1-mission", "mission", None),
        meta("sess-1-delegate", "external", None),
        one_off,
        withheld,
        old,
    ];
    let mut seen: Vec<Preset> = metas.iter().map(preset_of).collect();
    seen.sort_by_key(|p| format!("{p:?}"));
    seen.dedup();
    assert_eq!(seen.len(), 9, "every preset, once at least: {seen:?}");
    metas
}

/// A place takes what its app declares (absent: both); a session starts
/// in its stored pick, else cascade when it codes, else realtime; the
/// default is always one the place takes.
#[test]
fn the_default_is_the_pick_then_the_work_then_realtime() {
    let realtime_only = decl(&["realtime"]);
    let cascade_only = decl(&["cascade"]);
    let project = tempfile::tempdir().unwrap();
    let in_project = |m: SessionMeta| SessionMeta {
        cwd: project.path().to_string_lossy().into(),
        ..m
    };
    let coding = in_project(meta("sess-1-code", "user", None));
    let plain = meta("sess-1-chat", "user", None);
    let both = vec![Mode::Realtime, Mode::Cascade];
    let at = |m: &SessionMeta, place: Option<&LiveDecl>| Modes::at(m, place);
    assert_eq!(
        at(&plain, None),
        Modes {
            default: Mode::Realtime,
            allowed: both.clone()
        }
    );
    assert_eq!(
        at(&coding, None),
        Modes {
            default: Mode::Cascade,
            allowed: both.clone()
        }
    );
    assert_eq!(
        at(&coding, Some(&realtime_only)),
        Modes {
            default: Mode::Realtime,
            allowed: vec![Mode::Realtime]
        }
    );
    assert_eq!(
        at(&plain, Some(&cascade_only)),
        Modes {
            default: Mode::Cascade,
            allowed: vec![Mode::Cascade]
        }
    );
    // An empty declaration, or one naming no known mode, is both.
    assert_eq!(at(&plain, Some(&decl(&[]))).allowed, both);
    assert_eq!(at(&plain, Some(&decl(&["telepathy"]))).allowed, both);
    // The stored pick wins over the work; one the place does not take is passed over.
    let picked = |m: &SessionMeta, word: &str| SessionMeta {
        talk_mode: Some(word.into()),
        ..m.clone()
    };
    assert_eq!(
        at(&picked(&coding, "realtime"), None).default,
        Mode::Realtime
    );
    assert_eq!(at(&picked(&plain, "cascade"), None).default, Mode::Cascade);
    assert_eq!(
        at(&picked(&plain, "cascade"), Some(&realtime_only)).default,
        Mode::Realtime
    );
    assert_eq!(
        at(&picked(&plain, "nonsense"), None).default,
        Mode::Realtime
    );
    // A project folder on a kind that takes no work is no coding session.
    let app = in_project(meta("sess-1-app", "user", Some("dice")));
    assert_eq!(at(&app, None).default, Mode::Realtime);
}

/// Every preset × folder × place: the default is one the place takes,
/// cascade only in a coding session (a project folder) where the place
/// takes it.
#[test]
fn every_preset_work_and_place_has_a_default_it_allows() {
    let places = [
        None,
        Some(decl(&["realtime"])),
        Some(decl(&["cascade"])),
        Some(decl(&["realtime", "cascade"])),
    ];
    let project = tempfile::tempdir().unwrap();
    let project = project.path().to_string_lossy().to_string();
    for base in every_preset() {
        for work in [String::new(), project.clone()] {
            for place in &places {
                let m = SessionMeta {
                    cwd: work.clone(),
                    ..base.clone()
                };
                let modes = Modes::at(&m, place.as_ref());
                assert!(modes.allows(modes.default), "{} {work:?} {place:?}", m.id);
                let codes = preset_of(&m).takes_work() && !work.is_empty();
                let want = match (codes, modes.allows(Mode::Realtime)) {
                    (true, _) if modes.allows(Mode::Cascade) => Mode::Cascade,
                    (_, true) => Mode::Realtime,
                    (_, false) => Mode::Cascade,
                };
                assert_eq!(modes.default, want, "{} {work:?} {place:?}", m.id);
            }
        }
    }
}

/// A talk may be held where a typed turn of a person's with Ling may:
/// the presets that take one, never her companion's thread or agent.
#[test]
fn a_talk_is_held_in_the_presets_that_take_one_and_never_with_the_companion() {
    let companion = crate::engine::agent::COMPANION_AGENT_ID;
    for m in every_preset() {
        let preset = preset_of(&m);
        let may = crate::engine::session_spec::takes_a_live_talk(&m);
        assert_eq!(takes_talk(&m, "ling", None).is_some(), may, "{preset:?}");
        assert!(takes_talk(&m, companion, None).is_none(), "{preset:?}");
    }
}

#[test]
fn an_open_names_its_mode_or_is_realtime() {
    assert_eq!(Mode::asked(None), Some(Mode::Realtime));
    assert_eq!(Mode::asked(Some(" ")), Some(Mode::Realtime));
    assert_eq!(Mode::asked(Some("cascade")), Some(Mode::Cascade));
    assert_eq!(Mode::asked(Some("realtime")), Some(Mode::Realtime));
    assert_eq!(Mode::asked(Some("work")), None);
    assert_eq!(
        serde_json::to_value(Modes {
            default: Mode::Cascade,
            allowed: ALL.to_vec()
        })
        .unwrap(),
        serde_json::json!({"default": "cascade", "allowed": ["realtime", "cascade"]})
    );
}

/// A switch sticks: the pick is written when it differs, and read back.
#[test]
fn a_switch_sticks_for_the_session() {
    let plain = meta("sess-1-chat", "user", None);
    assert_eq!(picked(&plain, Mode::Cascade).as_deref(), Some("cascade"));
    let kept = SessionMeta {
        talk_mode: picked(&plain, Mode::Cascade),
        ..plain.clone()
    };
    assert_eq!(picked(&kept, Mode::Cascade), None);
    assert_eq!(Modes::at(&kept, None).default, Mode::Cascade);
}

/// The table of who is listened to: only while a cascade talk holds the
/// floor; a line said aloud, a task's end, a look left by a switch.
#[test]
fn who_is_answered_aloud_is_the_table() {
    use TurnStart as S;
    let rows: [(TurnStart, bool, bool); 14] = [
        (S::Person, true, true),
        (S::Person, false, false),
        (S::OwnerHere, true, true),
        (S::OwnerHere, false, false),
        (S::Engine, false, true),
        (S::Engine, true, true),
        (S::BesideTheTalk, false, true),
        (S::LiveVoice, true, false),
        (S::Relayed, true, false),
        (S::Resumed, true, false),
        (S::LingsEvent, false, false),
        (S::Hers(Origin::TaskEnd), false, false),
        (S::Hers(Origin::Glance), true, false),
        (S::told("ling", Origin::TaskEnd), false, true),
    ];
    for (start, heard, cascade) in rows {
        assert_eq!(
            answers_aloud(start, heard, Some(Mode::Cascade)),
            cascade,
            "{start:?} heard {heard}"
        );
        assert!(
            !answers_aloud(start, heard, Some(Mode::Realtime)),
            "{start:?} heard {heard}"
        );
        assert!(
            !answers_aloud(start, heard, None),
            "{start:?} heard {heard}"
        );
    }
}

/// The modes are matched in this file alone; every other file asks a
/// fact of a mode (`has_a_voice`, `word`, `answers_aloud`).
#[test]
fn a_mode_is_matched_in_one_place() {
    let mut named: Vec<String> =
        crate::server::lock_scan::production_code(&["src", "crates/linggen-engine/src"])
            .into_iter()
            .filter(|(rel, _)| !rel.ends_with("tests.rs"))
            .filter(|(_, code)| code.contains("Mode::Realtime") || code.contains("Mode::Cascade"))
            .map(|(rel, _)| rel)
            .collect();
    named.sort();
    assert_eq!(named, ["src/server/live_talk/mode.rs"]);
    // One judgment of where a talk may be held: the door's and the page's.
    let mut asked: Vec<(String, usize)> = crate::server::lock_scan::production_code(&["src"])
        .into_iter()
        .filter(|(rel, _)| !rel.ends_with("tests.rs"))
        .map(|(rel, code)| {
            let n =
                code.matches("takes_a_live_talk(").count() + code.matches("takes_talk(").count();
            (rel, n)
        })
        .filter(|(_, n)| *n > 0)
        .collect();
    asked.sort();
    let want = |rel: &str, n: usize| (rel.to_string(), n);
    assert_eq!(
        asked,
        [
            want("src/server/live_talk/mode.rs", 2),
            want("src/server/live_talk/turn.rs", 1),
            want("src/server/rtc/page_state.rs", 1),
        ]
    );
}
