//! Every top-level entry a fresh Linggen home holds is classified for reads
//! (`engine::permission` `sensitive::HOME_ENTRIES`, or a secret, control
//! file or `config/`): a new folder the engine starts writing fails here
//! until the table says what it is. What the table does not name stays a
//! protected place, so this keeps the table whole, not the gate closed.

use crate::support::model::Agent;
use crate::support::{text, Setup, World};
use serde_json::json;

/// A fresh install that has started, taken a chat and answered it.
#[tokio::test]
async fn a_fresh_home_has_no_unlisted_entry() {
    let w = World::start(
        Setup {
            fixture: Some("fresh"),
            ..Setup::default()
        }
        .script(Agent::Ling, vec![text("Hello.")]),
    )
    .await;
    let root = w.work();
    let sid = w
        .api
        .create_session(json!({"title": "chat", "project_root": root}))
        .await;
    let mark = w.mark();
    w.api.chat(&sid, &root, "hi").await;
    w.finish_run(&sid, Agent::Ling, mark).await;

    let home = w.home.linggen_home();
    let mut entries: Vec<String> = std::fs::read_dir(&home)
        .expect("the home")
        .map(|entry| {
            entry
                .expect("an entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    entries.sort();
    let unlisted: Vec<&String> = entries
        .iter()
        .filter(|name| !linggen_engine::engine::permission::home_entry_is_listed(name))
        .collect();
    assert!(
        unlisted.is_empty(),
        "entries of {} the home table does not name: {unlisted:?} (all: {entries:?})",
        home.display()
    );
    w.assert_all_scripted();
}
