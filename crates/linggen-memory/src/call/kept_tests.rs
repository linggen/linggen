//! Locks on the keeping of writes while the model warms (`call::kept`): a
//! write during the warm-up is answered at once as kept, appears after it,
//! survives a restart, keeps the account of its call and lands once.

use super::*;
use crate::call::{Home, Machine, Person, Reply, Who};
use crate::hosted::{hold_embedding_warmup, open_quiet_fake};
use crate::http::state::SharedState;
use crate::memory::{AccountScope, Filters, Memory as Row, SortOrder};
use serde_json::json;
use std::time::Duration;

/// The warm-up's bound in these tests: past it a write is kept at once.
const BOUND: Duration = Duration::from_millis(50);

/// Every live row of both tables, whatever its account.
async fn rows(state: &SharedState) -> Vec<Row> {
    let mut out = Vec::new();
    for store in [&state.store, &state.episodic] {
        let all = Filters::of(AccountScope::Any);
        out.extend(store.list(&all, SortOrder::Newest, 100, 0).await.unwrap());
    }
    out
}

async fn contents(state: &SharedState) -> Vec<String> {
    let mut out: Vec<String> = rows(state).await.into_iter().map(|r| r.content).collect();
    out.sort();
    out
}

/// A call that must answer while the warm-up is still held.
async fn at_once(
    state: &SharedState,
    who: &Who,
    verb: &str,
    args: Value,
) -> Result<Reply, MemError> {
    tokio::time::timeout(Duration::from_secs(1), state.call(who, verb, args))
        .await
        .expect("a write must not wait for the warm-up")
}

fn kept_answer(reply: Reply) -> Value {
    let Reply::Kept(data) = reply else {
        panic!("not kept: {reply:?}");
    };
    assert_eq!(data["action"], "kept", "{data}");
    assert_eq!(data["note"], KEPT_NOTE, "{data}");
    data
}

#[tokio::test]
async fn a_write_during_the_warmup_is_kept_and_appears_after_it() {
    let dir = tempfile::tempdir().unwrap();
    let state = open_quiet_fake(dir.path(), String::new()).await.unwrap();
    let mut old = Row::new(
        "Alex keeps bees",
        crate::memory::MemoryType::Fact,
        Default::default(),
    );
    old.tier = crate::memory::Tier::Semantic;
    state.store.insert(&[old.clone()]).await.unwrap();
    let (release, warmup) = hold_embedding_warmup(&state, BOUND).await;

    let add =
        json!({"content": "Alex was born in Chengdu", "tier": "semantic", "user_directed": true});
    kept_answer(at_once(&state, &Who::Owner, "add", add).await.unwrap());
    let batch = json!({"facts": [{"content": "Alex has a cat named Mochi"}]});
    kept_answer(
        at_once(&state, &Who::Owner, "add_batch", batch)
            .await
            .unwrap(),
    );
    let update = json!({"id": old.id, "content": "Alex keeps bees and hens"});
    kept_answer(
        at_once(&state, &Who::Owner, "update", update)
            .await
            .unwrap(),
    );
    assert_eq!(len(dir.path()), 3);
    assert_eq!(
        contents(&state).await,
        ["Alex keeps bees"],
        "nothing applied yet"
    );

    release.send(()).unwrap();
    warmup.await.unwrap();
    assert_eq!(len(dir.path()), 0, "every kept write was applied");
    assert_eq!(
        contents(&state).await,
        [
            "Alex has a cat named Mochi",
            "Alex keeps bees and hens",
            "Alex was born in Chengdu"
        ]
    );
    for row in rows(&state).await {
        assert!(row.vector.is_some(), "{} has its embedding", row.content);
    }
    let hits = state
        .call(
            &Who::Owner,
            "search",
            json!({"query": "Alex was born in Chengdu"}),
        )
        .await
        .unwrap()
        .into_result()
        .unwrap();
    assert_eq!(hits[0]["content"], "Alex was born in Chengdu", "{hits}");

    // Warm and drained: a write runs at once again.
    let now = state
        .call(&Who::Owner, "add", json!({"content": "Alex likes oolong"}))
        .await
        .unwrap();
    assert!(matches!(now, Reply::Done(_)), "{now:?}");
}

#[tokio::test]
async fn a_kept_write_survives_a_restart_and_lands_once() {
    let dir = tempfile::tempdir().unwrap();
    {
        let first = open_quiet_fake(dir.path(), String::new()).await.unwrap();
        let (release, warmup) = hold_embedding_warmup(&first, BOUND).await;
        let add = json!({"content": "Alex teaches piano on Sundays"});
        kept_answer(at_once(&first, &Who::Owner, "add", add).await.unwrap());
        // The engine stops before the model is warm: nothing is applied.
        warmup.abort();
        let _ = warmup.await;
        drop(release);
    }
    let second = open_quiet_fake(dir.path(), String::new()).await.unwrap();
    assert_eq!(len(dir.path()), 1, "kept on disk across the restart");
    assert!(contents(&second).await.is_empty());
    let (release, warmup) = hold_embedding_warmup(&second, BOUND).await;
    release.send(()).unwrap();
    warmup.await.unwrap();
    assert_eq!(contents(&second).await, ["Alex teaches piano on Sundays"]);
    assert_eq!(len(dir.path()), 0);
    drop(second);

    // Another start applies nothing again.
    let third = open_quiet_fake(dir.path(), String::new()).await.unwrap();
    let (release, warmup) = hold_embedding_warmup(&third, BOUND).await;
    release.send(()).unwrap();
    warmup.await.unwrap();
    assert_eq!(
        contents(&third).await,
        ["Alex teaches piano on Sundays"],
        "no double write"
    );
}

#[tokio::test]
async fn a_kept_write_keeps_the_account_of_its_call() {
    let dir = tempfile::tempdir().unwrap();
    let state = open_quiet_fake(dir.path(), String::new()).await.unwrap();
    let person = |id: &str| Person {
        id: id.into(),
        name: Some(format!("name of {id}")),
    };
    let now = std::sync::Arc::new(std::sync::Mutex::new(Machine {
        signed_in: Some(person("u-home")),
        home: Home::Account("u-home".into()),
    }));
    let answer = std::sync::Arc::clone(&now);
    state.set_machine(std::sync::Arc::new(move || answer.lock().unwrap().clone()));
    let (release, warmup) = hold_embedding_warmup(&state, BOUND).await;

    let add = json!({"content": "Alex's daughter is named Lily"});
    kept_answer(at_once(&state, &Who::Owner, "add", add).await.unwrap());
    let phone = Who::Person(person("u-phone"));
    kept_answer(
        at_once(
            &state,
            &phone,
            "add",
            json!({"content": "Sam runs at dawn"}),
        )
        .await
        .unwrap(),
    );
    // Another account signs in here before the model is warm.
    now.lock().unwrap().signed_in = Some(person("u-b"));

    release.send(()).unwrap();
    warmup.await.unwrap();
    let mut whose: Vec<(String, Option<String>)> = rows(&state)
        .await
        .into_iter()
        .map(|r| (r.content, r.account_id))
        .collect();
    whose.sort();
    assert_eq!(
        whose,
        [
            (
                "Alex's daughter is named Lily".to_string(),
                Some("u-home".to_string())
            ),
            ("Sam runs at dawn".to_string(), Some("u-phone".to_string())),
        ]
    );
    let theirs = state
        .call(&Who::Owner, "list", json!({}))
        .await
        .unwrap()
        .into_result()
        .unwrap();
    assert_eq!(
        theirs.as_array().unwrap().len(),
        0,
        "u-b sees none of them: {theirs}"
    );
}

#[tokio::test]
async fn a_kept_write_refused_when_applied_is_set_aside_and_the_rest_land() {
    let dir = tempfile::tempdir().unwrap();
    let state = open_quiet_fake(dir.path(), String::new()).await.unwrap();
    let (release, warmup) = hold_embedding_warmup(&state, BOUND).await;
    let update = json!({"id": "no-such-row", "content": "anything"});
    kept_answer(
        at_once(&state, &Who::Owner, "update", update)
            .await
            .unwrap(),
    );
    kept_answer(
        at_once(
            &state,
            &Who::Owner,
            "add",
            json!({"content": "Alex flies kites"}),
        )
        .await
        .unwrap(),
    );

    release.send(()).unwrap();
    warmup.await.unwrap();
    assert_eq!(contents(&state).await, ["Alex flies kites"]);
    assert_eq!(len(dir.path()), 0);
    let refused: Vec<Value> =
        serde_json::from_str(&std::fs::read_to_string(refused_path(dir.path())).unwrap()).unwrap();
    assert_eq!(refused.len(), 1, "{refused:?}");
    assert_eq!(refused[0]["verb"], "update");
    assert!(
        refused[0]["why"].as_str().unwrap().contains("no-such-row"),
        "{refused:?}"
    );
}

#[tokio::test]
async fn a_failed_warmup_keeps_writes_for_the_next_start() {
    let dir = tempfile::tempdir().unwrap();
    let state = open_quiet_fake(dir.path(), String::new()).await.unwrap();
    let warmup = state
        .embedder
        .start_warmup_once(crate::embed::WARM_WAIT, |_| anyhow::bail!("the model could not be fetched"))
        .unwrap();
    warmup.await.unwrap();
    kept_answer(
        at_once(
            &state,
            &Who::Owner,
            "add",
            json!({"content": "Alex speaks Cantonese"}),
        )
        .await
        .unwrap(),
    );
    assert_eq!(len(dir.path()), 1);
    assert!(contents(&state).await.is_empty());
}

#[tokio::test]
async fn a_store_with_no_warmup_keeps_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let state = open_quiet_fake(dir.path(), String::new()).await.unwrap();
    let reply = state
        .call(&Who::Owner, "add", json!({"content": "Alex sails"}))
        .await
        .unwrap();
    assert!(matches!(reply, Reply::Done(_)), "{reply:?}");
    assert_eq!(len(dir.path()), 0);
}

#[tokio::test]
async fn an_unreadable_kept_file_is_set_aside_and_writes_go_on() {
    let dir = tempfile::tempdir().unwrap();
    let state = open_quiet_fake(dir.path(), String::new()).await.unwrap();
    std::fs::create_dir_all(dir.path().join("memory")).unwrap();
    std::fs::write(path(dir.path()), "").unwrap();
    let (release, warmup) = hold_embedding_warmup(&state, BOUND).await;
    kept_answer(
        at_once(
            &state,
            &Who::Owner,
            "add",
            json!({"content": "Alex paints"}),
        )
        .await
        .unwrap(),
    );
    let aside = std::fs::read_dir(dir.path().join("memory"))
        .unwrap()
        .filter(|e| {
            e.as_ref()
                .unwrap()
                .file_name()
                .to_string_lossy()
                .contains("unreadable")
        })
        .count();
    assert_eq!(aside, 1, "the cut-short file is kept aside");
    release.send(()).unwrap();
    warmup.await.unwrap();
    assert_eq!(contents(&state).await, ["Alex paints"]);
}

/// In the warm-up's first moments a write waits for it, as a search does,
/// and lands with its id — an ordinary restart answers as before.
#[tokio::test]
async fn a_write_in_the_first_moments_waits_and_lands_with_its_id() {
    let dir = tempfile::tempdir().unwrap();
    let state = open_quiet_fake(dir.path(), String::new()).await.unwrap();
    let (release, warmup) = hold_embedding_warmup(&state, crate::embed::WARM_WAIT).await;
    let writer = state.clone();
    let add = tokio::spawn(async move {
        writer
            .call(&Who::Owner, "add", json!({"content": "Alex hikes"}))
            .await
    });
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!add.is_finished(), "the write waits for the warm-up");
    release.send(()).unwrap();
    let reply = add.await.unwrap().unwrap();
    let Reply::Done(data) = reply else {
        panic!("not run: {reply:?}")
    };
    assert!(data["fact"]["id"].is_string(), "{data}");
    warmup.await.unwrap();
    assert_eq!(len(dir.path()), 0, "nothing kept");
}

/// An update that brings no new words needs no model: it runs at once
/// during the warm-up, even one that failed.
#[tokio::test]
async fn an_update_without_words_runs_at_once_while_warming() {
    let dir = tempfile::tempdir().unwrap();
    let state = open_quiet_fake(dir.path(), String::new()).await.unwrap();
    let mut row = Row::new(
        "Alex keeps bees",
        crate::memory::MemoryType::Fact,
        Default::default(),
    );
    row.tier = crate::memory::Tier::Semantic;
    state.store.insert(&[row.clone()]).await.unwrap();
    let warmup = state
        .embedder
        .start_warmup_once(crate::embed::WARM_WAIT, |_| anyhow::bail!("the model could not be fetched"))
        .unwrap();
    warmup.await.unwrap();
    let args = json!({"id": row.id, "status": "close"});
    let reply = at_once(&state, &Who::Owner, "update", args).await.unwrap();
    assert!(matches!(reply, Reply::Done(_)), "{reply:?}");
    assert_eq!(len(dir.path()), 0);
    let now = state.store.get(&row.id).await.unwrap().unwrap();
    assert_eq!(now.status, crate::memory::Status::Close);
}
