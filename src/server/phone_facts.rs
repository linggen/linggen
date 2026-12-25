//! What the phone keeps its own copy of, written out from this code so the
//! two are held equal by a test on each side, not by a comment: the ChatGPT
//! floors of a phone never paired, the cloud model a new person starts on,
//! the names of Ling's events, the order of the starter tips, and the one
//! question a newcomer is asked first (`first_question`: the phone's greeting
//! holds these words, `newcomer.dart` `_question`).
//!
//! `phone_facts.json` is what the engine says now (the lock below). The
//! phone's test reads that file from the engine's checkout and holds its own
//! `ChatgptCatalog`, `CloudStarter`, `LingEvent` and `StarterTopic` to it.

use crate::provider::models::{chatgpt_catalog::Snapshot, LINGGEN_CLOUD_MODEL_ID};
use serde_json::{json, Value};

const FILE: &str = "src/server/phone_facts.json";

fn exported() -> Value {
    let chatgpt = Snapshot::seed();
    let (shared, mac_only) = super::ling_events::names_for_the_phone();
    json!({
        "chatgpt": {
            "floor_client_version": chatgpt.client_version(),
            "floor_builtin": chatgpt.primary_id(),
        },
        "cloud_first_run_model": LINGGEN_CLOUD_MODEL_ID,
        "ling_events": { "shared": shared, "mac_only": mac_only },
        "starter_tips": super::welcome::tip_order(),
        "first_question": super::welcome::FIRST_QUESTION,
    })
}

#[test]
fn the_facts_file_for_the_phone_is_current() {
    let now = exported();
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(FILE);
    if std::env::var_os("LINGGEN_WRITE_CASES").is_some() {
        let text = format!("{}\n", serde_json::to_string_pretty(&now).unwrap());
        std::fs::write(&path, text).unwrap();
    }
    let kept: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap_or_default())
        .unwrap_or_default();
    assert_eq!(kept, now, "{FILE} is not what the engine says now: rewrite it (LINGGEN_WRITE_CASES=1), and change the phone with it");
}
