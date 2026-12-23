//! Two stores on two loopback ports, B made a replica of A through the
//! real routes: B asks (`PUT /api/sync/primary`), A allows
//! (`/api/connect/{id}/allow`), B picks the token up on its own 2 s poll.
//! Then a write on B is forwarded to A, B pulls A's rows, and B's write
//! while A is unreachable waits in B's outbox and replays when A returns;
//! a queued edit of a row A changed meanwhile ends as a log line on it.
//!
//! What this does not cover: B's 30 s background loop (`replica::spawn`
//! is not started by `open_quiet`; this test calls `replica::sync_once`
//! where that loop would), and the engine's own `/mem` admission (machine
//! tokens, `machine_may`) — A here is memory's router alone.

use crate::support::*;
use serde_json::{json, Value};
use std::time::{Duration, Instant};

async fn role(m: &Mem) -> Value {
    m.ok("role", json!({})).await
}

/// A and B, B approved as A's replica; A is reached through `front`.
async fn paired() -> (Mem, Mem, Front) {
    let a = Mem::start_under("/mem").await;
    let b = Mem::start().await;
    let front = Front::to(a.addr()).await;

    let (status, env) = b
        .put(
            "/api/sync/primary",
            json!({"primary": front.addr.to_string()}),
        )
        .await;
    assert_eq!(status, 200, "{env}");
    assert_eq!(env["data"]["role"], "replica");
    assert_eq!(env["data"]["upstream"], json!(front.addr.to_string()));
    assert_eq!(env["data"]["waiting_for_approval"], true);
    assert_eq!(env["data"]["approved"], false);

    let (_, env) = a.get("/api/connect/pending").await;
    let pending = &env["data"]["pending"];
    assert_eq!(pending["ip"], "127.0.0.1", "{env}");
    assert_eq!(pending["known"], false);
    let rid = pending["id"]
        .as_str()
        .expect("a pending request")
        .to_string();
    let (status, env) = a
        .post(&format!("/api/connect/{rid}/allow"), json!({}))
        .await;
    assert_eq!(status, 200, "{env}");

    let deadline = Instant::now() + Duration::from_secs(15);
    while role(&b).await["approved"] != true {
        assert!(
            Instant::now() < deadline,
            "B never saw the approval: {}",
            role(&b).await
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(role(&b).await["waiting_for_approval"], false);
    (a, b, front)
}

fn outbox_len(m: &Mem) -> usize {
    std::fs::read_to_string(m.data_dir().join("memory/.outbox.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<Vec<Value>>(&t).ok())
        .map_or(0, |q| q.len())
}

async fn contents(m: &Mem) -> Vec<String> {
    let rows = m.ok("list", json!({"sort": "oldest"})).await;
    rows.as_array()
        .unwrap()
        .iter()
        .map(|r| r["content"].as_str().unwrap().to_string())
        .collect()
}

#[tokio::test]
async fn a_replica_forwards_pulls_and_replays_its_outbox() {
    let (a, b, front) = paired().await;

    // A write on B is A's write: forwarded, answered by A, then pulled.
    let (status, headers, env) = b
        .post_with_headers(
            "/api/memory/add",
            json!({"content": "Alex keeps bees", "tier": "semantic", "user_directed": true}),
        )
        .await;
    assert_eq!(status, 200, "{env}");
    assert!(headers.get("x-ling-mem-queued").is_none());
    let id = env["data"]["fact"]["id"].clone();
    assert_eq!(
        a.ok("get", json!({"id": id})).await["content"],
        "Alex keeps bees"
    );
    assert_eq!(
        b.ok("get", json!({"id": id})).await["content"],
        "Alex keeps bees"
    );
    assert_eq!(outbox_len(&b), 0);
    let r = role(&b).await;
    assert_eq!(
        (r["online"].clone(), r["error"].clone(), r["queued"].clone()),
        (json!(true), Value::Null, json!(0))
    );

    // A row written on A reaches B on B's next sync.
    let on_a = a
        .add(json!({"content": "Alex sells honey", "tier": "semantic", "user_directed": true}))
        .await;
    ling_mem::replica::sync_once(&b.state).await;
    assert_eq!(b.ok("get", json!({"id": on_a["id"]})).await, on_a);
    assert_eq!(contents(&b).await, contents(&a).await);

    // A unreachable: B's write lands locally and waits in the outbox.
    front.set_up(false);
    let (status, headers, env) = b
        .post_with_headers(
            "/api/memory/add",
            json!({"content": "Alex bought a smoker", "tier": "semantic", "user_directed": true}),
        )
        .await;
    assert_eq!(status, 200, "{env}");
    assert_eq!(headers.get("x-ling-mem-queued").unwrap(), "1");
    let local = env["data"]["fact"]["id"].clone();
    assert_eq!(outbox_len(&b), 1);
    assert_eq!(contents(&a).await, ["Alex keeps bees", "Alex sells honey"]);
    let r = role(&b).await;
    assert_eq!(
        (r["online"].clone(), r["error"].clone(), r["queued"].clone()),
        (json!(false), json!("primary offline"), json!(1))
    );

    // A back: the replay lands on A, B's local copy gives way to A's row.
    front.set_up(true);
    ling_mem::replica::sync_once(&b.state).await;
    assert_eq!(outbox_len(&b), 0);
    assert_eq!(
        contents(&a).await,
        [
            "Alex keeps bees",
            "Alex sells honey",
            "Alex bought a smoker"
        ]
    );
    assert_eq!(contents(&b).await, contents(&a).await);
    let rows_a = a.ok("list", json!({"sort": "oldest"})).await;
    let rows_b = b.ok("list", json!({"sort": "oldest"})).await;
    assert_eq!(rows_a, rows_b, "B holds A's rows, ids and all");
    assert_ne!(
        rows_a[2]["id"], local,
        "A wrote its own row for the replayed write"
    );
    assert_refused(
        &b.call("get", json!({"id": local})).await,
        404,
        "NOT_FOUND",
        &format!("no fact with id {}", local.as_str().unwrap()),
    );
    let r = role(&b).await;
    assert_eq!(
        (r["online"].clone(), r["error"].clone(), r["queued"].clone()),
        (json!(true), Value::Null, json!(0))
    );
}

/// An edit B queued while A was unreachable, of a row A changed in the
/// meantime: A's version stands with what B's edit said in a log line under
/// it, `todo`, and B gets that row back.
#[tokio::test]
async fn a_queued_edit_of_a_row_the_primary_changed_is_a_conflict() {
    let (a, b, front) = paired().await;
    let row = b
        .post(
            "/api/memory/add",
            json!({"content": "Alex keeps two hives", "tier": "semantic", "user_directed": true}),
        )
        .await
        .1["data"]["fact"]
        .clone();
    let id = row["id"].as_str().unwrap().to_string();

    front.set_up(false);
    let (_, headers, _) = b
        .post_with_headers(
            "/api/memory/update",
            json!({"id": id, "content": "Alex keeps three hives"}),
        )
        .await;
    assert_eq!(headers.get("x-ling-mem-queued").unwrap(), "1");
    // The primary's own edit, a moment later than the queued one.
    tokio::time::sleep(Duration::from_millis(5)).await;
    a.ok(
        "update",
        json!({"id": id, "content": "Alex keeps four hives"}),
    )
    .await;

    front.set_up(true);
    ling_mem::replica::sync_once(&b.state).await;
    assert_eq!(outbox_len(&b), 0);
    let device = b.state.replica.snapshot().device_id.unwrap();
    let won = a.ok("get", json!({"id": id})).await;
    assert_eq!(
        unstamped(&won["content"]),
        format!("Alex keeps four hives\n[stamp] changed on the primary while this machine was offline; the primary's version stands (/api/memory/update from replica {device}) — it said: Alex keeps three hives")
    );
    assert_eq!(won["status"], "todo");
    let back = b.ok("get", json!({"id": id})).await;
    assert_eq!((&back["content"], &back["status"]), (&won["content"], &won["status"]));
}

/// What B queued is kept whatever became of it at A: the words of an edit of
/// a row deleted there and of a write A refuses become open rows of their
/// own, in the account they were written in; a heat count is no conflict.
#[tokio::test]
async fn no_queued_words_are_thrown_away() {
    use ling_mem::{Home, Machine, Person};
    let (a, b, front) = paired().await;
    let home = || Machine {
        signed_in: Some(Person { id: "u-home".into(), name: None }),
        home: Home::Account("u-home".into()),
    };
    a.state.set_machine(std::sync::Arc::new(home));
    b.state.set_machine(std::sync::Arc::new(home));
    let long_term = |content: &str| json!({"content": content, "tier": "semantic", "user_directed": true});
    let gone = a.add(long_term("Alex keeps two hives")).await["id"].clone();
    let hot = a.add(long_term("Alex sells honey")).await["id"].clone();
    ling_mem::replica::sync_once(&b.state).await;

    front.set_up(false);
    b.ok("update", json!({"id": gone, "content": "Alex keeps three hives"})).await;
    b.ok("recalled", json!({"counts": {hot.as_str().unwrap(): 1}})).await;
    tokio::time::sleep(Duration::from_millis(5)).await;
    a.ok("delete", json!({"id": gone})).await;
    a.ok("update", json!({"id": hot, "summary": "honey"})).await;
    front.set_up(true);
    ling_mem::replica::sync_once(&b.state).await;

    assert_eq!(outbox_len(&b), 0);
    let sold = a.ok("get", json!({"id": hot})).await;
    assert_eq!((&sold["content"], &sold["recalled"]), (&json!("Alex sells honey"), &json!(1)));
    assert_eq!(sold.get("status"), None, "{sold}");
    let open = a.ok("list", json!({"episodic": true, "status": "todo"})).await;
    assert_eq!(open.as_array().unwrap().len(), 1, "{open}");
    assert!(open[0]["content"].as_str().unwrap().starts_with("Alex keeps three hives\n["), "{open}");
    assert_eq!(contents(&b).await, contents(&a).await);
}

/// A replica's searches are counted on its primary's rows: the sweep that
/// reads the count is there. While it is away they wait in the queue.
#[tokio::test]
async fn what_a_replica_recalls_is_counted_on_the_primary() {
    let (a, b, front) = paired().await;
    let row = a.add(json!({"content": "Alex sells honey", "tier": "semantic", "user_directed": true})).await;
    ling_mem::replica::sync_once(&b.state).await;
    let count = |m: &Mem| {
        let state = std::sync::Arc::clone(&m.state);
        let id = row["id"].as_str().unwrap().to_string();
        async move { state.store.get(&id).await.unwrap().unwrap().recalled }
    };
    // What `ops::recalls` sends after a while.
    let counted = json!({"counts": {row["id"].as_str().unwrap(): 1}});
    b.ok("recalled", counted.clone()).await;
    assert_eq!((count(&a).await, count(&b).await), (1, 1));

    front.set_up(false);
    b.ok("recalled", counted).await;
    assert_eq!((count(&a).await, outbox_len(&b)), (1, 1));
    front.set_up(true);
    ling_mem::replica::sync_once(&b.state).await;
    assert_eq!((count(&a).await, outbox_len(&b)), (2, 0));
    assert_eq!(count(&b).await, 2);
}

/// The primary names its home account on every pull; a replica that was
/// never signed in reads the rows the primary's home account wrote —
/// stamped or not — as that home's, and another account's rows never.
#[tokio::test]
async fn a_replica_learns_its_primarys_home_on_the_pull() {
    use ling_mem::{Home, Machine, Person};
    let (a, b, _front) = paired().await;
    let home = Machine {
        signed_in: Some(Person {
            id: "u-home".into(),
            name: None,
        }),
        home: Home::Account("u-home".into()),
    };
    a.state
        .set_machine(std::sync::Arc::new(move || home.clone()));
    let stamped = a
        .add(json!({"content": "Alex keeps bees", "tier": "semantic", "user_directed": true}))
        .await;
    assert_eq!(stamped["account_id"], "u-home");
    a.add_given(json!({"content": "a guest's row", "tier": "semantic", "user_directed": true, "account_id": "u-guest"})).await;
    ling_mem::replica::sync_once(&b.state).await;
    assert_eq!(
        b.state.replica.snapshot().primary_home.as_deref(),
        Some("u-home")
    );
    assert_eq!(contents(&b).await, ["Alex keeps bees"]);
}

/// What the primary's dream says a fact is for reaches a replica on its next
/// pull, vector and all, though the fact itself was not edited; so the replica
/// finds it as the primary does. The replica is refused the dream's verb.
#[tokio::test]
async fn what_a_fact_is_for_reaches_a_replica() {
    let (a, b, _front) = paired().await;
    let row = a
        .add(json!({"content": "Alex moved in June", "tier": "semantic", "user_directed": true}))
        .await;
    ling_mem::replica::sync_once(&b.state).await;
    let id = row["id"].as_str().unwrap();
    let said = json!({"rows": [{"id": id, "keywords": ["relocation"], "uses": ["taxes"]}]});
    let (status, _) = b.call("cues", said.clone()).await;
    assert_ne!(status, 200, "the primary's alone");
    a.ok("cues", said).await;
    ling_mem::replica::sync_once(&b.state).await;
    let [here, there] = [&a, &b].map(|m| std::sync::Arc::clone(&m.state));
    let (here, there) = (
        here.store.get(id).await.unwrap().unwrap(),
        there.store.get(id).await.unwrap().unwrap(),
    );
    assert_eq!(there.uses, ["taxes"]);
    assert_eq!(there.keywords, ["relocation"]);
    assert!(there.keywords_vector.is_some());
    assert_eq!(there.keywords_vector, here.keywords_vector);
    assert_eq!(there.updated_at, None);
    let found = b.ok("list", json!({"uses": ["taxes"]})).await;
    assert_eq!(found[0]["id"], json!(id));
}
