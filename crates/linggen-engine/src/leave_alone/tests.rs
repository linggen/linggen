//! What is asked of a list, and its file: one account's, kept whole.

use super::*;
use crate::account::data::{store, Store};
use serde_json::json;

fn account(id: &str) -> DataAccount {
    DataAccount::Account(id.into())
}

/// A list with one entry of each kind.
fn one_of_each(tag: &str) -> Value {
    let at = "2026-12-20T10:00:00.000Z";
    json!({ "v": 1, "topics": [
        { "id": format!("q1{tag}"), "topic": "the exam", "words": ["exam", "考试"], "no": "never", "at": at },
        { "id": format!("q2{tag}"), "topic": "妈妈", "words": ["妈妈"], "no": "notNow", "at": at },
        { "id": format!("q3{tag}"), "topic": "the move", "words": ["move"], "no": "asked", "at": at },
    ], "gone": [], "promises": [
        { "id": format!("p1{tag}"), "about": "the dentist", "words": ["dentist", "看牙"], "day": "2999-01-01",
          "hour": 18, "by": "ling", "asker": "phone-a" },
    ] })
}

fn file(who: &DataAccount) -> std::path::PathBuf {
    store(Store::LeaveAlone, who)
        .unwrap()
        .dir()
        .join("list.json")
}

/// `who`'s folder as a new account has it (a scratch home outlives a run).
fn anew(who: &DataAccount) -> std::path::PathBuf {
    let at = file(who);
    let _ = std::fs::remove_dir_all(at.parent().unwrap());
    at
}

#[test]
fn a_no_holds_what_names_it_and_being_asked_once_does_not() {
    let list = List::read(&one_of_each("a")).unwrap();
    for held in ["How was the exam?", "考试怎么样", "妈妈好吗\n今天天气好"] {
        assert!(!list.may_raise(held), "{held}");
    }
    for open in ["The move is near", "看牙顺利吗", "Good evening", ""] {
        assert!(list.may_raise(open), "{open}");
    }
}

#[test]
fn a_prompt_is_told_the_nos_the_asked_and_the_promised() {
    let told = List::read(&one_of_each("a")).unwrap().told().unwrap();
    let lines: Vec<&str> = told.lines().collect();
    assert_eq!(lines[0], "They asked you not to bring up: \"妈妈\", \"the exam\". Never raise it, hint at it or ask after it, not even kindly or when they ask what is coming up, and do not say that you are not. When they talk of it themselves, talk with them as ever.");
    assert_eq!(
        lines[1],
        "You have asked them once about: \"the move\". Do not ask again."
    );
    assert_eq!(lines[2], "The phone will ask them, on the day, about: \"the dentist\" (2999-01-01). Do not bring it up before then, and do not ask about it yourself.");
    assert_eq!(List::default().told(), None);
}

/// A promise about what is left alone is not told as one to come.
#[test]
fn a_promise_they_said_no_to_is_not_told() {
    let mut document = one_of_each("a");
    document["topics"][0]["words"] = json!(["dentist"]);
    let told = List::read(&document).unwrap().told().unwrap();
    assert!(!told.contains("The phone will ask"), "{told}");
}

#[test]
fn a_promise_is_over_two_days_after_its_day() {
    let mut document = one_of_each("a");
    document["promises"][0]["day"] = json!("2026-12-25");
    let on = |day: &str| {
        let list = List::read(&document).unwrap().as_of(day.parse().unwrap());
        list.document()["promises"].as_array().unwrap().len()
    };
    assert_eq!(
        (on("2026-12-24"), on("2026-12-27"), on("2026-12-28")),
        (1, 1, 0)
    );
}

#[test]
fn what_is_kept_has_an_end_but_their_nos_do_not() {
    let entry = |i: usize, no: &str| {
        json!({ "id": format!("q{i:05}"), "topic": format!("matter {i:05}"),
        "words": [], "no": no, "at": format!("2026-12-20T10:00:00.{i:03}Z") })
    };
    let many = |no: &str| (0..90).map(|i| entry(i, no)).collect::<Vec<_>>();
    let kept = |topics: Vec<Value>, gone: Vec<String>| {
        List::read(&json!({ "topics": topics, "gone": gone }))
            .unwrap()
            .document()
    };
    let asked = kept(many("asked"), vec![]);
    assert_eq!(asked["topics"].as_array().unwrap().len(), 40);
    assert_eq!(asked["topics"][0]["id"], "q00050", "the newest are kept");
    assert_eq!(
        kept(many("never"), vec![])["topics"]
            .as_array()
            .unwrap()
            .len(),
        90
    );
    let gone = kept(vec![], (0..1100).map(|i| format!("q{i:05}")).collect());
    assert_eq!(gone["gone"].as_array().unwrap().len(), 1000);
    assert_eq!(gone["gone"][0], "q00100", "the newest are kept");
}

#[test]
fn a_list_is_its_accounts_alone_and_joining_twice_changes_nothing() {
    let (mine, theirs) = (account("u-leave-mine"), account("u-leave-theirs"));
    anew(&mine);
    anew(&theirs);
    assert!(told(Some(&mine)).is_none() && may_raise(Some(&mine), "the exam"));
    let first = join(&mine, &one_of_each("a")).unwrap();
    assert!(first.changed);
    assert_eq!(first.document["v"], 1);
    let again = join(&mine, &first.document).unwrap();
    assert!(!again.changed);
    assert_eq!(again.document, first.document);
    assert!(!may_raise(Some(&mine), "the exam") && told(Some(&mine)).is_some());
    assert!(may_raise(Some(&theirs), "the exam") && told(Some(&theirs)).is_none());
    assert!(!file(&theirs).exists(), "asking makes nothing");
    assert!(
        may_raise(None, "the exam") && told(None).is_none(),
        "no account, no list"
    );
    // Their own word lifts a "not now", here and at the next joining.
    assert!(heard(&mine, "妈妈来了").unwrap());
    assert!(!heard(&mine, "the exam went well").unwrap());
    let after = join(&mine, &first.document).unwrap();
    assert!(!after.changed && may_raise(Some(&mine), "妈妈"));
}

#[test]
fn a_file_that_does_not_read_is_an_empty_list_and_is_kept_aside() {
    let who = account("u-leave-broken");
    let at = anew(&who);
    std::fs::create_dir_all(at.parent().unwrap()).unwrap();
    std::fs::write(&at, "{ \"topics\": [ half").unwrap();
    assert!(told(Some(&who)).is_none() && may_raise(Some(&who), "the exam"));
    assert!(!join(&who, &json!({ "v": 1 })).unwrap().changed);
    assert!(at.exists(), "nothing to write: it is left where it is");
    assert!(join(&who, &one_of_each("a")).unwrap().changed);
    assert!(!may_raise(Some(&who), "the exam"));
    let aside = std::fs::read_dir(at.parent().unwrap()).unwrap();
    let aside = aside.filter(|f| {
        f.as_ref()
            .unwrap()
            .file_name()
            .to_string_lossy()
            .contains("unreadable")
    });
    assert_eq!(aside.count(), 1);
}

#[test]
fn a_document_that_is_none_is_refused() {
    let who = account("u-leave-none");
    for none in [json!(null), json!([]), json!("list")] {
        assert!(join(&who, &none).is_err());
    }
}

fn said(lines: &[&str]) -> TheirLines {
    TheirLines {
        lines: lines.iter().map(|l| l.to_string()).collect(),
        aloud: false,
    }
}

#[test]
fn a_no_is_kept_by_their_own_words_alone_and_a_never_stands() {
    let who = account("u-leave-said");
    anew(&who);
    let names = ["dentist".to_string(), "看牙".to_string()];
    let ask = said(&["别再提看牙了"]);
    for not_asked in [
        said(&["看牙好贵啊，烦死了"]),
        said(&[]),
        said(&["别再提看牙了", "吃饭了吗"]),
    ] {
        let kept = leave(&who, &not_asked, ("the dentist", &names, No::Never));
        assert_eq!(kept, Err(NotKept::NotAsked), "{not_asked:?}");
    }
    assert!(!file(&who).exists(), "nothing kept");
    assert_eq!(
        leave(&who, &ask, ("it", &[], No::Never)),
        Err(NotKept::NoName)
    );

    join(&who, &one_of_each("k")).unwrap();
    assert_eq!(
        leave(&who, &ask, ("the dentist", &names, No::Never)),
        Ok(true)
    );
    let kept = record::read(&who).document();
    assert_eq!(kept["promises"], json!([]), "the promise about it goes");
    assert!(!may_raise(Some(&who), "看牙顺利吗"));
    // A no for now does not weaken it; their plain word lifts it whole.
    assert_eq!(
        leave(&who, &ask, ("the dentist", &names, No::NotNow)),
        Ok(false)
    );
    assert!(!heard(&who, "the dentist was fine").unwrap());
    assert!(heard(&who, "You can talk about the dentist again").unwrap());
    assert!(may_raise(Some(&who), "看牙顺利吗") && !may_raise(Some(&who), "the exam"));
    // Asked again, it stands again, under an id of its own.
    assert_eq!(
        leave(&who, &ask, ("the dentist", &names, No::Never)),
        Ok(true)
    );
    assert!(!may_raise(Some(&who), "看牙顺利吗"));
}

#[test]
fn a_bare_word_lifts_only_what_is_plainly_meant() {
    let both = json!({ "topics": [
        { "id": "q1", "topic": "the exam", "words": ["exam"], "no": "never", "at": "2026-12-20T10:00:00Z" },
        { "id": "q2", "topic": "Alex", "words": ["alex"], "no": "never", "at": "2026-12-20T10:00:00Z" },
    ] });
    let gone = |line: &str| List::read(&both).unwrap().heard(line).document()["gone"].clone();
    assert_eq!(
        gone("The exam went fine. You can bring it up again."),
        json!(["q1"])
    );
    assert_eq!(
        gone("Alex passed the exam. You can bring it up again."),
        json!([])
    );
    assert_eq!(gone("You can bring it up again."), json!([]));
    assert_eq!(
        gone("You can mention the exam again, but not Alex"),
        json!(["q1"])
    );
}

#[test]
fn a_turn_is_told_to_keep_it_and_told_when_nothing_was_opened() {
    let (who, empty) = (account("u-leave-note"), account("u-leave-note-empty"));
    anew(&who);
    anew(&empty);
    join(&who, &one_of_each("n")).unwrap();
    let told = |who: &DataAccount, line: &str| told_of(who, &said(&[line]));
    assert!(told(&empty, "别再提看牙了")
        .unwrap()
        .contains("call leave_it"));
    assert!(told(&who, "可以提工作了")
        .unwrap()
        .contains("still left alone"));
    assert_eq!(told(&empty, "可以提工作了"), None);
    let kept = leave(&who, &said(&["考试能提吗"]), ("the exam", &[], No::Never));
    assert_eq!(kept, Err(NotKept::Already));
    // What a line opened is told to the turn that answers it, and to no other.
    let line = "You can talk about the exam again";
    assert!(heard(&who, line).unwrap());
    let kept = leave(&who, &said(&[line]), ("the exam", &[], No::Never));
    assert_eq!(kept, Err(NotKept::Opened));
    let opened = told(&who, line).unwrap();
    assert!(
        opened.contains("\"the exam\"") && opened.contains("open now"),
        "{opened}"
    );
    assert!(
        told(&empty, line).is_none() && !told(&who, "可以提工作了").unwrap().contains("the exam")
    );
    for plain in ["今天烦死了", "What is the weather?", "hi"] {
        assert_eq!(told(&who, plain), None, "{plain}");
    }
}
