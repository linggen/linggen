//! The list's own tests, and the locks: one entry, one queue, each event
//! reported from its one place.

use super::*;
use crate::account::CloudVerdict;
use crate::server::lock_scan::production_code;

fn every_event() -> Vec<LingEvent> {
    vec![
        LingEvent::Installed,
        LingEvent::Updated {
            version: "3.2.0".into(),
        },
        LingEvent::SignedIn,
        LingEvent::SignedOut,
        LingEvent::PhoneJoined {
            device: "dev-1".into(),
        },
        LingEvent::TrialLow { left_percent: 18 },
        LingEvent::AllowanceSpent {
            limit: Some(Limit::Day),
            returns_at: "2027-01-15T00:00:00Z".parse().ok(),
        },
        LingEvent::Subscribed,
        LingEvent::SubscriptionEnded {
            status: Some("canceled".into()),
        },
        LingEvent::StarterTip,
    ]
}

/// The names are the phone's (`LingEvent` in linggen-mobile
/// `services/ling_events.dart`), and three this device alone has. A copy of
/// the phone's list, kept by hand: the two repositories share no build.
#[test]
fn the_names_are_shared_with_the_phone() {
    const PHONE: [&str; 10] = [
        "installed",
        "updated",
        "signedIn",
        "macConnected",
        "macDisconnected",
        "signedOut",
        "trialLow",
        "subscribed",
        "subscriptionEnded",
        "errandEnded",
    ];
    const PHONE_ONLY: [&str; 3] = ["macConnected", "macDisconnected", "errandEnded"];
    const MAC_ONLY: [&str; 3] = ["phoneJoined", "allowanceSpent", "starterTip"];
    let mut here: Vec<&str> = every_event().iter().map(|e| e.name()).collect();
    let mut want: Vec<&str> = PHONE
        .into_iter()
        .filter(|n| !PHONE_ONLY.contains(n))
        .chain(MAC_ONLY)
        .collect();
    here.sort();
    want.sort();
    assert_eq!(here, want);
    for event in every_event() {
        let kept = serde_json::to_value(&event).unwrap();
        assert_eq!(
            kept["event"],
            event.name(),
            "the record keeps the same name"
        );
        assert_eq!(serde_json::from_value::<LingEvent>(kept).unwrap(), event);
    }
}

fn world() -> words::World {
    let cloud = serde_json::json!({ "purse": "trial", "percent": 40 });
    let ent = serde_json::json!({ "cloud": cloud });
    let who = DataAccount::Account("u-a".into());
    words::World {
        name: Some("Alex".into()),
        phones: vec!["Alex's phone".into()],
        standing: Some(standing::Standing::for_test(
            &who,
            &ent,
            false,
            CloudVerdict::Usable,
        )),
        whats_new: vec!["Three permission modes.".into()],
        phone: Some(words::Phone {
            name: "Alex's phone".into(),
            whose: words::Whose::Unconfirmed { level: "read" },
        }),
    }
}

/// Every queued event has facts, hidden and in the frame; the three that
/// carry their own have none here.
#[test]
fn a_kickoff_carries_facts_and_no_account_id() {
    for event in every_event() {
        let own = matches!(
            event,
            LingEvent::Installed | LingEvent::Subscribed | LingEvent::StarterTip
        );
        let Some(k) = words::kickoff(&event, &world()) else {
            assert!(own, "{} has nothing to say", event.name());
            continue;
        };
        assert!(!own, "{}", event.name());
        assert!(k.starts_with("[HIDDEN] Nobody asked you anything."), "{k}");
        assert!(k.contains("What is true:\n- "), "{k}");
        assert!(!k.contains("u-a") && !k.contains("dev-1"), "{k}");
    }
    let said = |e: LingEvent| words::kickoff(&e, &world()).unwrap();
    let signed_in = said(LingEvent::SignedIn);
    assert!(
        signed_in.contains("\"Alex\"") && signed_in.contains("60% of its allowance is left"),
        "{signed_in}"
    );
    assert!(
        !said(LingEvent::SignedOut).contains("Alex"),
        "the account that left is not named"
    );
    let joined = said(LingEvent::PhoneJoined {
        device: "dev-1".into(),
    });
    assert!(
        joined.contains("not confirmed yet") && joined.contains("Its level here: read"),
        "{joined}"
    );
}

/// Nothing true is left to tell: she says nothing.
#[test]
fn an_event_with_nothing_left_to_tell_is_let_go() {
    let empty = words::World::default();
    assert!(words::kickoff(
        &LingEvent::Updated {
            version: "0.0.1".into()
        },
        &empty
    )
    .is_none());
    assert!(words::kickoff(
        &LingEvent::PhoneJoined {
            device: "gone".into()
        },
        &empty
    )
    .is_none());
}

#[test]
fn four_events_leave_a_row_where_no_model_can_answer() {
    for event in every_event() {
        let four = matches!(
            event,
            LingEvent::SignedOut
                | LingEvent::TrialLow { .. }
                | LingEvent::AllowanceSpent { .. }
                | LingEvent::SubscriptionEnded { .. }
        );
        for language in ["en", "zh-Hans"] {
            let row = words::floor(&event, language);
            assert_eq!(row.is_some(), four, "{}", event.name());
            assert!(row.is_none_or(|r| r.chars().any(|c| c as u32 > 0x2E80) == (language != "en")));
        }
    }
}

// ---- locks -------------------------------------------------------------------

fn callers(needle: &str) -> Vec<String> {
    let mut found: Vec<String> = production_code(&["src", "crates/linggen-engine/src"])
        .into_iter()
        .filter(|(f, c)| !f.ends_with("tests.rs") && c.contains(needle))
        .map(|(f, _)| f)
        .collect();
    found.sort();
    found
}

const HERE: &str = "src/server/ling_events/mod.rs";

/// One entry starts Ling's event turns. A second way in fails here: raise an
/// event instead.
#[test]
fn one_entry_starts_her_event_turns() {
    let door = [
        "src/server/chat/handler.rs",
        "src/server/chat/turn_start.rs",
        HERE,
    ];
    assert_eq!(callers("TurnOrigin::LingsEvent"), door);
    assert_eq!(callers("chat::event_line("), [HERE]);
    assert_eq!(callers("ling_events::speak("), ["src/server/welcome.rs"]);
    // The welcome starts no turn of its own beside it.
    assert!(!callers("start_turn(").contains(&"src/server/welcome.rs".to_string()));
}

/// Each event is reported from its one place, and the queue is this module's.
#[test]
fn each_event_is_reported_from_its_one_place() {
    let account = ["src/server/api/account.rs"];
    assert_eq!(callers("ling_events::signed_in("), account);
    assert_eq!(callers("ling_events::signed_out("), account);
    assert_eq!(
        callers("ling_events::phone_joined("),
        ["src/server/api/pair/mod.rs"]
    );
    assert_eq!(callers("ling_events::start("), ["src/server/background.rs"]);
    assert_eq!(callers("standing::next("), [HERE]);
    assert_eq!(
        callers("standing::heard("),
        ["crates/linggen-engine/src/account/mod.rs"]
    );
    assert_eq!(callers("record::raise("), [HERE]);
    let mut store = callers("Store::LingEvents");
    store.sort();
    assert_eq!(
        store,
        [
            "crates/linggen-engine/src/account/data.rs",
            "src/server/ling_events/record.rs"
        ]
    );
}

/// One place decides a purchase is new and confirmed (`account::purchase`),
/// one entitlement read feeds it, one loop thanks it, and the site's proof
/// is asked for and read in one file each.
#[test]
fn a_purchase_is_heard_claimed_and_thanked_in_one_place_each() {
    let purchase = "crates/linggen-engine/src/account/purchase.rs";
    let account = "crates/linggen-engine/src/account/mod.rs";
    assert_eq!(callers("purchase::heard("), [account]);
    assert_eq!(callers("purchase::claim("), [HERE]);
    assert_eq!(callers("purchase::listen("), [HERE]);
    assert_eq!(callers("purchase::next_offer("), [HERE]);
    assert_eq!(callers("X-Linggen-Purchase"), [account, purchase]);
    assert_eq!(callers("remove(\"purchase\")"), [purchase]);
    assert_eq!(callers("\"thanks.json\""), [purchase]);
    assert_eq!(
        callers("Store::Purchases"),
        ["crates/linggen-engine/src/account/data.rs", purchase]
    );
    assert_eq!(callers("words::thanks("), [HERE]);
}
