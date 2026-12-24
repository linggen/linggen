//! The names and the joining as cases, for the phone.
//!
//! The phone keeps the same list by its own code (`linggen-mobile`
//! `lib/services/yinyue/bring_up.dart`). What each case comes to is written
//! here by hand; this test holds the engine to it and the file to this list,
//! and the phone's tests read a copy of the file.
//!
//! Rewrite it after a change on purpose:
//! `LINGGEN_WRITE_CASES=1 scripts/scratch-test.sh -p linggen-engine leave_alone`,
//! then give the phone its copy (`tool/sync_copies.sh` there).

use super::list::List;
use super::{names, said};
use serde_json::{json, Value};

const FILE: &str = "src/leave_alone/leave_alone_cases.json";

/// (names, a text, whether it goes by one of them)
fn named() -> Vec<(Vec<&'static str>, &'static str, bool)> {
    vec![
        (vec!["面试", "interview"], "周五的面试准备得怎么样？", true),
        (vec!["面试", "interview"], "How did the interview go?", true),
        (vec!["面试", "interview"], "How did the INTERVIEW go?", true),
        (vec!["面试", "interview"], "Two interviews this week", true),
        (vec!["面试", "interview"], "The interviewer called", false),
        (vec!["面试"], "面一试", false),
        (vec!["exam"], "exam", true),
        (vec!["exam"], "exams are over", true),
        (vec!["exam"], "an example", false),
        (vec!["exam"], "exam2 is next", false),
        (vec!["exam"], "example exam", true),
        (vec!["exam"], "考exam吗", true),
        (vec!["exam"], "exam_notes.md", true),
        (vec!["box"], "three boxes", true),
        (vec!["class"], "two classes", true),
        (vec!["party"], "the parties", false),
        (vec!["Sam's car"], "is sam's car fixed?", true),
        (vec!["c++ course"], "the C++ course", true),
        (vec!["night shift"], "After the night shift, rest.", true),
        (vec!["night shift"], "the night after your shift", false),
        (vec!["2026"], "in 2026.", true),
        (vec!["2026"], "in 20261", false),
        // Too short, or in any sentence: names nothing.
        (vec!["ex"], "your ex called", false),
        (vec!["妈"], "妈妈来电话了", false),
        (vec!["the"], "the tide is high", false),
        (vec!["today", "今天"], "today / 今天", false),
        (vec!["这件事", "事情"], "这件事情", false),
        (vec!["thing", "day"], "a good day, a good thing", false),
        (vec!["  Mum  "], "call mum", true),
        (vec![], "anything", false),
        (vec!["面试"], "", false),
    ]
}

/// (a line of theirs, whether it asks to leave something alone)
fn refusals() -> Vec<(&'static str, bool)> {
    vec![
        ("别再提面试了", true),
        ("别问了", true),
        ("以后不要再提这件事", true),
        ("我不想聊这个", true),
        ("不愿谈", true),
        ("Don't bring up the interview again", true),
        ("please stop asking about it", true),
        ("Never ever mention him", true),
        ("do not talk to me about work", true),
        ("not one more time do I want to talk", false),
        ("考试的事今天不聊了好吗", true),
        ("考试的事先别问我了", true),
        ("以后不要再跟我说减肥了", true),
        ("以后别老在我面前提相亲", true),
        ("我不想再听房子的事", true),
        ("Not the marathon now, please.", true),
        ("Leave the exam thing alone, ok?", true),
        ("Can we drop the subject?", true),
        ("I’d rather not talk about it", true),
        ("I don’t want to talk about the job", true),
        ("No more questions about the wedding", true),
        ("I don't want to hear about the wedding again", true),
        ("别提了", true),
        ("don't even ask", true),
        // A sigh that goes on to tell.
        ("别提了，今天堵了两个小时", false),
        ("唉，别提了，面试迟到了", false),
        ("Don't even ask, two hours of traffic", false),
        ("别提了，累", true),
        ("别提了，以后别再提这件事", true),
        ("Don't even ask. And never mention it again", true),
        // Neither.
        ("今天面试很顺利", false),
        ("The interview went well", false),
        ("别的都好", false),
        ("相亲这个话题以后就免了吧", true),
        ("这事翻篇了，以后不聊", true),
        ("Let's leave the job hunt out of our chats", true),
        ("I'd prefer you didn't mention it", true),
        ("My mum never asks me anything", false),
        // A complaint.
        ("今天开会烦死了", false),
        ("我妈又催我结婚了，真烦", false),
        ("面试又挂了，好难过", false),
        ("I'm so tired of this exam", false),
        ("Ugh, my landlord raised the rent again", false),
        ("I did not get a raise", false),
    ]
}

/// (their own lines, oldest first; said aloud; whether they ask just now)
fn asked() -> Vec<(Vec<&'static str>, bool, bool)> {
    let no = "别再提面试了";
    vec![
        (vec![no], false, true),
        (vec!["你好", no], false, true),
        (vec![no, "吃饭了吗"], false, false),
        (vec![no, "嗯", "对"], true, true),
        (vec![no, "嗯", "对", "好"], true, false),
        (vec![no, "面试可以提了", "嗯"], true, false),
        (
            vec!["You don't have to avoid the exam any more"],
            false,
            false,
        ),
        (vec!["我妈又催我结婚了，真烦"], true, false),
        (vec![], true, false),
    ]
}

fn topic(id: &str, topic: &str, words: &[&str], no: &str, minute: u32) -> Value {
    json!({ "id": id, "topic": topic, "words": words, "no": no,
        "at": format!("2026-12-20T10:{minute:02}:00.000Z") })
}

fn promise(id: &str, about: &str, words: &[&str], day: &str, asker: &str) -> Value {
    json!({ "id": id, "about": about, "words": words, "day": day, "hour": 18, "by": "ling", "asker": asker })
}

fn list(topics: &[Value], gone: &[&str], promises: &[Value]) -> Value {
    json!({ "v": 1, "topics": topics, "gone": gone, "promises": promises })
}

/// (what it shows, one side, the other, what both then hold)
fn joins() -> Vec<(&'static str, Value, Value, Value)> {
    let exam = || topic("qa1", "the exam", &["exam", "考试"], "never", 1);
    let mum = || topic("qa2", "妈妈", &["妈妈"], "notNow", 2);
    let exam_not_now = || topic("qa3", "考试", &["考试"], "notNow", 3);
    let exam_again = || topic("qa4", "the exam", &["exam"], "never", 4);
    let asked = || topic("qa5", "the move", &["move", "搬家"], "asked", 5);
    let friday = || {
        promise(
            "pb1",
            "面试",
            &["面试", "interview"],
            "2026-12-25",
            "phone-a",
        )
    };
    let friday_too = || {
        promise(
            "pb2",
            "the interview",
            &["interview"],
            "2026-12-25",
            "phone-b",
        )
    };
    let monday = || {
        promise(
            "pb3",
            "the interview",
            &["interview"],
            "2026-12-28",
            "phone-b",
        )
    };
    let none = || list(&[], &[], &[]);
    let days = |hard: Option<&str>, asked: Option<&str>| {
        let mut l = none();
        for (key, day) in [("hardOn", hard), ("askedOn", asked)] {
            if let Some(day) = day {
                l[key] = day.into();
            }
        }
        l
    };
    vec![
        ("nothing on either side", none(), none(), none()),
        (
            "a no of each side's, oldest first",
            list(&[mum()], &[], &[]),
            list(&[exam()], &[], &[]),
            list(&[exam(), mum()], &[], &[]),
        ),
        (
            "gone on one side is gone",
            list(&[exam(), mum()], &[], &[]),
            list(&[], &["qa2"], &[]),
            list(&[exam()], &["qa2"], &[]),
        ),
        (
            "said again after it was lifted, it stands",
            list(&[exam_again()], &[], &[]),
            list(&[], &["qa1"], &[]),
            list(&[exam_again()], &["qa1"], &[]),
        ),
        (
            "never stands over not now",
            list(&[exam_not_now()], &[], &[]),
            list(&[exam()], &[], &[]),
            list(&[exam()], &["qa3"], &[]),
        ),
        (
            "asked once stands beside a no",
            list(&[asked()], &[], &[]),
            list(&[mum()], &[], &[]),
            list(&[mum(), asked()], &[], &[]),
        ),
        (
            "one matter on one day, promised on two phones: the older asks",
            list(&[], &[], &[friday_too()]),
            list(&[], &[], &[friday()]),
            list(&[], &["pb2"], &[friday()]),
        ),
        (
            "one matter on two days is two promises",
            list(&[], &[], &[monday()]),
            list(&[], &[], &[friday()]),
            list(&[], &[], &[friday(), monday()]),
        ),
        (
            "a promise asked or withdrawn is gone",
            list(&[], &[], &[friday()]),
            list(&[], &["pb1"], &[]),
            list(&[], &["pb1"], &[]),
        ),
        (
            "the later day of each",
            days(Some("2026-12-20"), Some("2026-12-22")),
            days(Some("2026-12-21"), None),
            days(Some("2026-12-21"), Some("2026-12-22")),
        ),
        (
            "what is not whole is left out",
            list(
                &[
                    exam(),
                    json!({ "id": "qa9", "topic": "x y z", "no": "perhaps", "at": "2026-12-20T10:00:00.000Z" }),
                ],
                &[],
                &[
                    json!({ "id": "pb9", "about": "no asker", "words": [], "day": "2026-12-25", "hour": 18, "by": "ling" }),
                ],
            ),
            none(),
            list(&[exam()], &[], &[]),
        ),
    ]
}

/// What `line` of theirs lifts from a list of a never, a not now and an asked.
fn heard() -> Vec<(&'static str, Vec<&'static str>)> {
    vec![
        ("妈妈今天来了", vec!["qa2"]),
        ("I moved, the move is done", vec!["qa5"]),
        ("the exam was fine", vec![]),
        ("别再提妈妈", vec![]),
        // A never, in plain words.
        ("可以提考试了", vec!["qa1"]),
        ("考试的事可以说了", vec!["qa1"]),
        ("现在可以聊考试了", vec!["qa1"]),
        ("没事了，考试你随便提吧", vec!["qa1"]),
        ("考试过了！可以提了", vec!["qa1"]),
        ("不用再避开考试了", vec!["qa1"]),
        ("妈妈的事别再问，考试可以提了", vec!["qa1"]),
        ("You can talk about the exam again", vec!["qa1"]),
        (
            "The exam went fine. You can bring it up again.",
            vec!["qa1"],
        ),
        (
            "I know I said never, but you can mention the exam again.",
            vec!["qa1"],
        ),
        ("You don’t have to avoid the exam any more", vec!["qa1"]),
        ("It's okay to ask me about the exam again", vec!["qa1"]),
        ("现在说考试没关系了", vec!["qa1"]),
        ("考试的事，想问就问吧", vec!["qa1"]),
        ("考试的话题解禁啦", vec!["qa1"]),
        ("I'm ready to talk about the exam again", vec!["qa1"]),
        ("You're allowed to mention the exam again", vec!["qa1"]),
        ("The exam is back on the table", vec!["qa1"]),
        // Not plain, or not theirs to say so.
        ("他终于可以提考试要求了", vec![]),
        ("I'm not ready to talk about the exam now", vec![]),
        ("可以提考试了吗", vec![]),
        ("可以提考试了吗？", vec![]),
        ("还不可以提考试", vec![]),
        ("等考完了可以提考试", vec![]),
        ("谁说可以提考试了", vec![]),
        ("老师说可以提考试了", vec![]),
        ("翻译一下：可以提考试了", vec![]),
        ("可以提前考试了", vec![]),
        ("可以提醒我考试了", vec![]),
        ("我可以聊考试了", vec![]),
        ("可以提工作了", vec![]),
        ("可以提了", vec![]),
        ("考试以后再聊", vec![]),
        ("You can talk about the exam again once it is over", vec![]),
        ("Can you talk about the exam again?", vec![]),
        ("You still can't mention the exam", vec![]),
        ("My boss said you can bring up the exam again", vec![]),
        (
            "I'll tell you when you can talk about the exam again",
            vec![],
        ),
        ("Maybe you can ask about the exam again", vec![]),
        (
            "You can talk about the weather again. The exam is near.",
            vec![],
        ),
        ("The email says\nyou can talk about the exam again", vec![]),
        ("别提了，妈妈又催了一下午", vec!["qa2"]),
        ("吃饭了吗", vec![]),
    ]
}

fn heard_from() -> Value {
    list(
        &[
            topic("qa1", "the exam", &["exam", "考试"], "never", 1),
            topic("qa2", "妈妈", &["妈妈"], "notNow", 2),
            topic("qa5", "the move", &["move"], "asked", 5),
        ],
        &[],
        &[],
    )
}

fn file() -> Value {
    let named = named().into_iter();
    let named = named.map(|(words, text, is)| json!({ "words": words, "text": text, "named": is }));
    let refusals = refusals().into_iter();
    let refusals = refusals.map(|(text, is)| json!({ "text": text, "refuses": is }));
    let asked = asked().into_iter();
    let asked =
        asked.map(|(lines, aloud, is)| json!({ "lines": lines, "aloud": aloud, "asked": is }));
    let joins = joins().into_iter();
    let joins = joins
        .map(|(shows, a, b, joined)| json!({ "shows": shows, "a": a, "b": b, "joined": joined }));
    let heard = heard().into_iter();
    let heard = heard.map(|(line, lifted)| json!({ "line": line, "lifted": lifted }));
    json!({
        "in_any_talk": names::IN_ANY_TALK,
        "named": named.collect::<Vec<_>>(),
        "refusals": refusals.collect::<Vec<_>>(),
        "asked": asked.collect::<Vec<_>>(),
        "heard": { "list": heard_from(), "lines": heard.collect::<Vec<_>>() },
        "joins": joins.collect::<Vec<_>>(),
    })
}

fn read(document: &Value) -> List {
    List::read(document).unwrap()
}

#[test]
fn the_engine_answers_each_case_as_written() {
    for (words, text, is) in named() {
        assert_eq!(
            names::named(words.clone(), text),
            is,
            "{words:?} in {text:?}"
        );
    }
    for (text, is) in refusals() {
        assert_eq!(said::refuses(text), is, "{text}");
    }
    for (lines, aloud, is) in asked() {
        let lines: Vec<String> = lines.into_iter().map(String::from).collect();
        assert_eq!(said::asked(&lines, aloud), is, "{lines:?}, aloud: {aloud}");
    }
    for (line, lifted) in heard() {
        let after = read(&heard_from()).heard(line).document();
        assert_eq!(after["gone"], json!(lifted), "{line}");
    }
    for (shows, a, b, joined) in joins() {
        let (a, b, joined) = (read(&a), read(&b), read(&joined));
        assert_eq!(a.join(&b), joined, "{shows}");
        assert_eq!(b.join(&a), joined, "{shows}, from the other side");
        assert_eq!(
            joined.join(&a).join(&b).join(&joined),
            joined,
            "{shows}, again"
        );
    }
}

/// However many lists meet, in whatever order, they come to the same one.
#[test]
fn lists_meet_in_any_order() {
    let all: Vec<List> = joins()
        .iter()
        .flat_map(|(_, a, b, _)| [read(a), read(b)])
        .collect();
    let forward = all.iter().fold(List::default(), |l, x| l.join(x));
    let backward = all.iter().rev().fold(List::default(), |l, x| x.join(&l));
    assert_eq!(forward.join(&backward), backward.join(&forward));
    let settled = forward.join(&backward);
    for one in &all {
        assert_eq!(settled.join(one), settled);
    }
    let few = &all[2..8];
    for i in 0..few.len() {
        for j in 0..few.len() {
            for k in 0..few.len() {
                let (a, b, c) = (&few[i], &few[j], &few[k]);
                assert_eq!(a.join(b).join(c), a.join(&b.join(c)), "{i} {j} {k}");
            }
        }
    }
}

#[test]
fn the_case_file_for_the_phone_is_current() {
    let now = file();
    let at = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(FILE);
    if std::env::var_os("LINGGEN_WRITE_CASES").is_some() {
        let text = format!("{}\n", serde_json::to_string_pretty(&now).unwrap());
        std::fs::write(&at, text).unwrap();
    }
    let kept: Value =
        serde_json::from_str(&std::fs::read_to_string(&at).unwrap_or_default()).unwrap_or_default();
    assert_eq!(kept, now, "{FILE} is not what is written here: rewrite it (LINGGEN_WRITE_CASES=1), and change the phone with it");
}
