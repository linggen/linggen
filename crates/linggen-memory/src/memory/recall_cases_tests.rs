//! What decides a recall, exported for the phone.
//!
//! With its Mac away the phone searches the facts it keeps by itself
//! (`linggen-mobile` `lib/services/yinyue/memory_search.dart`,
//! doc/phone-memory-spec.md § Recall). It has no embeddings, so its scores are
//! its own; what it must share is here, built through the functions that decide
//! it: the two bars, which one a row gets, how a text falls into words and
//! which of them count, and what is too little to recall by. The phone's tests read a copy of `recall_cases.json`;
//! this test fails when the file is not what memory does now.
//!
//! Rewrite it after a change on purpose:
//! `LINGGEN_WRITE_CASES=1 scripts/scratch-test.sh -p linggen-memory recall_cases`.

use super::bars::{about_the_person, says_enough, Bar, LIFE_BAR, WORK_BAR};
use super::hybrid::{boostable, tokenize};
use super::scope::own_talk_dirs;
use super::types::Memory;
use super::{MemoryType, Origin, Status, Tier};
use serde_json::{json, Value};
use std::path::Path;

const FILE: &str = "src/memory/recall_cases.json";

/// Rows as the phone is sent them, and whether each is held to the lower bar.
/// Their folders are written from `~`, so the file is the same on every machine.
fn rows() -> Vec<Value> {
    let own_talk = own_talk_dirs(Path::new("~")).next().unwrap();
    let own_talk = own_talk.to_str().unwrap();
    let cfo = "~/.linggen/skills/cfo";
    let (fact, liked, decided) = (
        MemoryType::Fact,
        MemoryType::Preference,
        MemoryType::Decision,
    );
    let (none, todo, done) = (Status::None, Status::Todo, Status::Close);
    let (long, short, core) = (Tier::Semantic, Tier::Episodic, Tier::Core);
    [
        ("Alex keeps bees", None, fact, none, long),
        ("Alex likes the window seat", None, liked, none, long),
        ("Alex moved in June", None, fact, none, short),
        ("Alex moved in May", Some(own_talk), fact, none, short),
        ("Alex works from home", None, fact, done, long),
        ("Alex saves for a car", Some(cfo), fact, none, long),
        (
            "Alex's build runs at night",
            Some("~/w/shop"),
            fact,
            none,
            long,
        ),
        ("Alex takes the smaller hall", None, decided, none, long),
        ("Alex calls the dentist", None, fact, todo, short),
        ("Alex", None, fact, none, core),
    ]
    .into_iter()
    .map(|(content, scope, r#type, status, tier)| {
        let row = Memory {
            scope: scope.map(str::to_string),
            status,
            tier,
            ..Memory::new(content, r#type, Origin::User)
        };
        let life = about_the_person(&row);
        let between = (LIFE_BAR + WORK_BAR) / 2.0;
        assert_eq!(Bar::Unasked.admits(&row, between), life);
        let mut said = json!({
            "content": content, "type": r#type, "tier": tier, "life": life,
        });
        if status != Status::None {
            said["status"] = json!(status);
        }
        if let Some(scope) = scope {
            said["scope"] = json!(scope);
        }
        said
    })
    .collect()
}

/// Questions, and the words of each that can earn a match.
fn words() -> Vec<Value> {
    [
        "What's the capital of Portugal?",
        "Did I move this year?",
        "我今年搬家了吗",
        "和move有什么关系",
        "Élodie's vélo, v2, GO",
        "牙",
    ]
    .into_iter()
    .map(|text| {
        let mut counts = tokenize(text);
        counts.retain(|t| boostable(t));
        json!({ "text": text, "words": counts })
    })
    .collect()
}

/// What a person says, and whether it holds enough to recall by.
const SAID: [(&str, bool); 18] = [
    ("ok", false),
    ("Thanks!", false),
    ("Hi there!!!", true),
    ("My taxes", true),
    ("好的", false),
    ("好的！！！！！！", false),
    ("你好", false),
    ("早上好", false),
    ("谢谢你", false),
    ("晚安 ❤️❤️❤️", false),
    ("ありが", false),
    ("我要报税", true),
    ("牙又疼了", true),
    ("我今年搬过家吗", true),
    ("好的ok", false),
    ("猫 vet?", false),
    ("이사했나요", true),
    ("", false),
];

#[test]
fn the_cases_the_phone_reads_are_what_memory_does() {
    let tenth = |bar: f32| (f64::from(bar) * 100.0).round() / 100.0;
    let now = json!({
        "bars": { "life": tenth(LIFE_BAR), "work": tenth(WORK_BAR) },
        "rows": rows(),
        "words": words(),
        "enough": SAID.map(|(text, enough)| {
            assert_eq!(says_enough(text), enough, "{text}");
            json!({ "text": text, "enough": enough })
        }),
    });
    let now = format!("{}\n", serde_json::to_string_pretty(&now).unwrap());
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join(FILE);
    if std::env::var_os("LINGGEN_WRITE_CASES").is_some() {
        std::fs::write(&file, &now).unwrap();
    }
    let kept = std::fs::read_to_string(&file).unwrap_or_default();
    assert_eq!(
        kept, now,
        "{FILE} is not what memory does now: see the top of this file"
    );
}
