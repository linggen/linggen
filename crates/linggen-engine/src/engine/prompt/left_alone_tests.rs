//! Every road a prompt takes to a model, and what each is told of a list of
//! things left alone: once where the turn speaks with the list's own person,
//! never anywhere else, and not a byte where the list is empty.

use super::persona_tests::{engine_as, seat_at, skill, LING, YINYUE};
use super::PromptPurpose;
use crate::account::data::{store, DataAccount, Store};
use crate::engine::prompt::profile::PromptProfile;
use crate::engine::session_policy::{person_under, ConsumerCeiling, SessionPolicy, Whose};
use crate::engine::types::ActiveMission;
use crate::engine::AgentEngine;
use crate::leave_alone;
use serde_json::json;

const NO: &str = "They asked you not to bring up: \"the exam\".";
const PROMISED: &str = "The phone will ask them, on the day, about: \"the dentist\" (2999-01-01).";

fn account(id: &str) -> DataAccount {
    DataAccount::Account(id.into())
}

/// `who`'s list, holding a no and a promise.
fn asked_to_leave_it(who: &DataAccount) {
    let list = json!({ "v": 1,
        "topics": [{ "id": "q1", "topic": "the exam", "words": ["exam"], "no": "never", "at": "2026-12-20T10:00:00Z" }],
        "promises": [{ "id": "p1", "about": "the dentist", "words": [], "day": "2999-01-01", "hour": 18, "by": "ling", "asker": "a" }] });
    leave_alone::join(who, &list).unwrap();
}

fn nothing_kept(who: &DataAccount) {
    let place = store(Store::LeaveAlone, who).unwrap();
    let _ = std::fs::remove_dir_all(place.dir());
}

/// The owner's own turn, on a Mac signed in to `who`.
fn owners(who: &DataAccount) -> SessionPolicy {
    SessionPolicy {
        whose: Whose::Account(who.clone()),
        ..SessionPolicy::owner()
    }
}

type Setup = fn(&mut AgentEngine);

/// The roads that speak with the turn's person.
const ROADS: [(&str, Setup); 5] = [
    ("home", |_| {}),
    ("an app", |e| e.active_skill.set_for_test(Some(skill("")))),
    ("a member's seat", |e| seat_at(e, "someone")),
    ("a live voice", |e| {
        e.prompt_profile = PromptProfile::owner().for_a_live_voice()
    }),
    ("a turn heard aloud", |e| e.turn_aloud = true),
];

/// An engine whose turn runs under `policy`, on `road`.
fn on(road: Setup, spec: (&str, &str), policy: Option<SessionPolicy>) -> AgentEngine {
    let mut engine = engine_as(spec.0, spec.1);
    engine.respec(|s| s.policy = policy);
    road(&mut engine);
    engine
}

/// All that a turn sends, one message to a block.
fn sent(engine: &mut AgentEngine) -> Vec<String> {
    let messages = engine
        .prepare_loop_messages("hi", true, PromptPurpose::Preview)
        .0;
    messages
        .into_iter()
        .map(|m| format!("{}: {}", m.role, m.content))
        .collect()
}

fn times(all: &[String], what: &str) -> usize {
    all.iter().map(|m| m.matches(what).count()).sum()
}

#[test]
fn every_road_of_the_persons_own_is_told_once() {
    let _registry = crate::mcp_client::test_memory::global_registry_blocking();
    let who = account("u-left-told");
    nothing_kept(&who);
    asked_to_leave_it(&who);
    for spec in [("ling", LING), ("yinyue", YINYUE)] {
        for (road, setup) in ROADS {
            let all = sent(&mut on(setup, spec, Some(owners(&who))));
            assert_eq!(
                (times(&all, NO), times(&all, PROMISED)),
                (1, 1),
                "{}, {road}",
                spec.0
            );
            let beside = !all[0].contains(NO);
            assert_eq!(
                beside,
                road != "a live voice",
                "{}, {road}: the cached prompt has none",
                spec.0
            );
            assert!(
                !all.last().unwrap().contains(NO),
                "the turn ends on their words"
            );
        }
        let light = on(|_| {}, spec, Some(owners(&who))).light_system_prompt();
        assert_eq!(light.matches(NO).count(), 1, "{}, a light turn", spec.0);
    }
    // A household person's turn is told their own.
    let theirs = SessionPolicy::person(vec![], vec![], Some(who.clone()));
    assert_eq!(
        times(&sent(&mut on(|_| {}, ("ling", LING), Some(theirs))), NO),
        1
    );
}

#[test]
fn another_persons_turn_and_a_missions_are_told_nothing() {
    let _registry = crate::mcp_client::test_memory::global_registry_blocking();
    let (owner, other) = (account("u-left-owner"), account("u-left-other"));
    nothing_kept(&other);
    asked_to_leave_it(&owner);
    let mission: Setup = |e| {
        e.active_mission = Some(ActiveMission {
            body: "Check the books.".into(),
            mission_dir: None,
        })
    };
    let guest = SessionPolicy {
        whose: Whose::Account(owner.clone()),
        ..SessionPolicy::consumer(ConsumerCeiling::default())
    };
    let theirs = SessionPolicy::person(vec![], vec![], Some(other));
    let unnamed = SessionPolicy::person(vec![], vec![], None);
    let roads: [(&str, Setup, Option<SessionPolicy>); 5] = [
        ("another person", |_| {}, Some(theirs)),
        ("a person who named no account", |_| {}, Some(unnamed)),
        ("a room's guest", |_| {}, Some(guest)),
        ("a mission", mission, Some(owners(&owner))),
        ("a run nobody claimed", |_| {}, None),
    ];
    for (road, setup, policy) in roads {
        let mut engine = on(setup, ("ling", LING), policy);
        assert_eq!(times(&sent(&mut engine), "the exam"), 0, "{road}");
        assert!(
            !engine.light_system_prompt().contains("the exam"),
            "{road}, a light turn"
        );
    }
}

/// What a list adds is its note, whole, and nothing else on any road: with an
/// empty one every prompt is, byte for byte, what it is without this module.
#[test]
fn an_empty_list_changes_no_byte_of_any_prompt() {
    let _registry = crate::mcp_client::test_memory::global_registry_blocking();
    let (some, none) = (account("u-left-some"), account("u-left-empty"));
    nothing_kept(&some);
    nothing_kept(&none);
    asked_to_leave_it(&some);
    assert_eq!(leave_alone::told(Some(&none)), None);
    let note = leave_alone::told(Some(&some)).unwrap();
    let without = |all: Vec<String>| -> Vec<String> {
        let beside = format!("system: {note}");
        let rest = all.into_iter().filter(|m| *m != beside);
        rest.map(|m| m.replace(&format!("\n\n{note}"), ""))
            .collect()
    };
    // The clock is in some prompts: read again if a minute passed between.
    let same = |read: &dyn Fn(&DataAccount) -> Vec<String>| {
        (0..3).any(|_| {
            let (with, empty) = (read(&some), read(&none));
            with != empty && without(with) == empty
        })
    };
    for spec in [("ling", LING), ("yinyue", YINYUE)] {
        for (road, setup) in ROADS {
            assert!(
                same(&|who| sent(&mut on(setup, spec, Some(owners(who))))),
                "{}, {road}",
                spec.0
            );
        }
        let light =
            |who: &DataAccount| vec![on(|_| {}, spec, Some(owners(who))).light_system_prompt()];
        assert!(same(&light), "{}, a light turn", spec.0);
    }
}

/// The owner's turn is this Mac's account's; nobody's turn is no one's.
#[test]
fn whose_list_a_run_is_told() {
    let mac = crate::account::data::this_mac();
    assert_eq!(person_under(Some(&SessionPolicy::owner())), Some(mac));
    assert_eq!(person_under(None), None);
    let guest = SessionPolicy::consumer(ConsumerCeiling::default());
    assert_eq!(person_under(Some(&guest)), None);
    assert_eq!(
        person_under(Some(&SessionPolicy::person(vec![], vec![], None))),
        None
    );
}

/// Who may keep a no of the person's (`leave_it`): her and Ling, on the
/// owner's own turn; nobody else, and nowhere else.
#[test]
fn only_the_owners_own_turn_holds_leave_it() {
    let _registry = crate::mcp_client::test_memory::global_registry_blocking();
    let who = account("u-left-tool");
    let owner = || Some(owners(&who));
    let mission: Setup = |e| {
        e.active_mission = Some(ActiveMission {
            body: "Check the books.".into(),
            mission_dir: None,
        })
    };
    let guest = SessionPolicy {
        whose: Whose::Account(who.clone()),
        ..SessionPolicy::consumer(ConsumerCeiling::default())
    };
    let theirs = SessionPolicy::person(vec![], vec![], Some(account("u-left-tool-other")));
    let mac = || Some(SessionPolicy::owner());
    let roads: [(&str, Setup, Option<SessionPolicy>, bool); 9] = [
        ("home", |_| {}, mac(), true),
        ("an account not this Mac's", |_| {}, owner(), false),
        (
            "an app that keeps its talk",
            |e| e.active_skill.set_for_test(Some(skill(""))),
            mac(),
            false,
        ),
        ("a mission", mission, mac(), false),
        (
            "a subagent",
            |e| e.tools.builtins.set_delegation_depth(1),
            mac(),
            false,
        ),
        (
            "a delegate",
            |e| e.tools.builtins.delegated_session = true,
            mac(),
            false,
        ),
        ("a guest", |_| {}, Some(guest), false),
        ("another person", |_| {}, Some(theirs), false),
        ("a run nobody claimed", |_| {}, None, false),
    ];
    for spec in [("ling", LING), ("yinyue", YINYUE)] {
        for (road, setup, policy, holds) in &roads {
            let engine = on(*setup, spec, policy.clone());
            assert_eq!(engine.keeps_a_no(), *holds, "{}, {road}", spec.0);
            if !holds {
                assert!(engine.is_withheld(leave_alone::TOOL), "{}, {road}", spec.0);
            }
        }
    }
    let another = on(|_| {}, ("coder", LING), mac());
    assert!(!another.keeps_a_no() && another.is_withheld(leave_alone::TOOL));
    assert!(!on(|_| {}, ("ling", LING), mac()).is_withheld(leave_alone::TOOL));
}
