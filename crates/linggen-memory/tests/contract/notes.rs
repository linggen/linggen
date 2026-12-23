//! By night, a day's notes of the person's life become facts
//! (`ops::notes`, `doc/memory-spec.md` § "By night: notes become facts").

use crate::support::{days_ago, local_noon, Mem};
use serde_json::{json, Value};

fn id(v: &Value) -> String {
    v["id"].as_str().expect("id").to_string()
}

async fn note(m: &Mem, day: &str, text: &str) -> Value {
    m.add(json!({"content": text, "type": "fact", "from": "user", "global": true, "occurred_at": local_noon(day)})).await
}

/// The dream's own add: a fact written from `notes`, in place of `old`.
async fn fact(m: &Mem, day: &str, text: &str, notes: &[&Value], old: &[&Value]) -> (u16, Value) {
    let ids = |rows: &[&Value]| rows.iter().map(|r| id(r)).collect::<Vec<_>>();
    m.call("add", json!({"content": text, "type": "fact", "from": "agent", "tier": "semantic", "global": true, "dream": true,
        "occurred_at": local_noon(day), "notes": ids(notes), "replace_ids": ids(old)}))
    .await
}

async fn page(m: &Mem, day: &str, step: &str, dropped: Value) -> Value {
    m.ok("remember_day", json!({"date": day, "page": step, "dropped": dropped})).await
}

/// The fact a live note is under.
async fn under(m: &Mem, note: &Value) -> Value {
    m.ok("get", json!({"id": id(note)})).await["superseded_by"].clone()
}

/// A page closes only when every life note is in a fact or was dropped with a
/// reason, and the record keeps the reason. Work is asked nothing.
#[tokio::test]
async fn a_day_closes_only_when_each_life_note_is_accounted_for() {
    let m = Mem::start().await;
    let day = days_ago(3);
    let looked = note(&m, &day, "Alex looked for a vacuum cleaner").await;
    let bought = note(&m, &day, "Alex bought the Arlo 2 vacuum cleaner for 180 euros").await;
    let fetch = note(&m, &day, "Alex had to fetch Theo at three").await;
    m.add(json!({"content": "The parser needs two passes", "type": "learned", "occurred_at": local_noon(&day)})).await;

    let open = page(&m, &day, "open", json!([])).await;
    let life = |r: &&Value| r["life"] == json!(true);
    assert_eq!(open["rows"].as_array().unwrap().iter().filter(life).count(), 3, "{open}");

    let (status, wrote) = fact(&m, &day, "Vacuum cleaner: bought the Arlo 2 for 180 euros.", &[&looked, &bought], &[]).await;
    assert_eq!(status, 200, "{wrote}");
    assert_eq!(wrote["data"]["notes"].as_array().unwrap().len(), 2);
    let refused = page(&m, &day, "done", json!([])).await;
    assert_eq!((&refused["closed"], &refused["owed"]), (&json!(false), &json!([id(&fetch)])));
    assert_eq!(refused["done"], json!(false));
    let no_reason = page(&m, &day, "done", json!([{"id": id(&fetch), "why": " "}])).await;
    assert_eq!(no_reason["owed"], json!([id(&fetch)]));
    let done = page(&m, &day, "done", json!([{"id": id(&fetch), "why": "over the same day"}])).await;
    assert_eq!((&done["closed"], &done["done"]), (&json!(true), &json!(true)));
    assert_eq!(done["dropped"], json!([{"note": "Alex had to fetch Theo at three", "why": "over the same day"}]));
    let record = std::fs::read_to_string(m.data_dir().join("memory/.days.json")).unwrap();
    assert!(record.contains("over the same day"), "{record}");
    // The notes are still there, each found by its own words.
    for row in [&looked, &bought, &fetch] {
        assert_eq!(m.ok("get", json!({"id": id(row)})).await["tier"], json!("episodic"));
    }
}

/// A run that never answers does not hold up every later day: the page
/// closes at the third ask, and says so.
#[tokio::test]
async fn a_run_that_gives_no_reason_is_named_in_the_record() {
    let m = Mem::start().await;
    let day = days_ago(3);
    note(&m, &day, "Alex was late at the garage").await;
    page(&m, &day, "open", json!([])).await;
    for _ in 0..2 {
        assert_eq!(page(&m, &day, "done", json!([])).await["closed"], json!(false));
    }
    let done = page(&m, &day, "done", json!([])).await;
    assert_eq!(done["done"], json!(true));
    assert_eq!(done["dropped"][0]["why"], json!("the run gave no reason"));
}

/// One subject, one row: the next day's page hands out the fact that stands,
/// its newer version replaces it, and all the notes are under the newer one.
/// Forgotten, it takes them along.
#[tokio::test]
async fn a_subject_has_one_fact_and_its_notes_go_with_it() {
    let m = Mem::start().await;
    let (first, second) = (days_ago(5), days_ago(4));
    let looked = note(&m, &first, "Alex looked for a vacuum cleaner").await;
    let (_, old) = fact(&m, &first, "Alex looked for a vacuum cleaner on the 5th.", &[&looked], &[]).await;
    let old = old["data"]["fact"].clone();
    let bought = note(&m, &second, "Alex looked for a vacuum cleaner and bought one").await;
    let open = page(&m, &second, "open", json!([])).await;
    assert_eq!(open["facts"], json!([{"id": id(&old), "content": old["content"]}]));

    let (_, new) = fact(&m, &second, "Vacuum cleaner: looked on the 5th, bought on the 6th.", &[&bought], &[&old]).await;
    let new = new["data"]["fact"].clone();
    assert_eq!((under(&m, &looked).await, under(&m, &bought).await), (json!(id(&new)), json!(id(&new))));
    assert!(m.ok("get", json!({"id": id(&old)})).await["expired_at"].is_string(), "the older version is archived");

    // A note says which fact still holds it; the fact goes with its notes.
    let said = m.ok("delete", json!({"id": id(&bought)})).await;
    assert_eq!(said["still_said_by"], json!(id(&new)));
    let gone = m.ok("delete", json!({"id": id(&new)})).await;
    assert_eq!(gone["notes_removed"], json!(1));
    assert_eq!(m.call("get", json!({"id": id(&looked)})).await.0, 404);
}

/// A note that says something new is in no fact yet.
#[tokio::test]
async fn a_note_put_right_is_owed_again() {
    let m = Mem::start().await;
    let day = days_ago(3);
    let paid = note(&m, &day, "Alex paid 95 euros at the dentist").await;
    fact(&m, &day, "Dentist: paid 95 euros.", &[&paid], &[]).await;
    m.ok("update", json!({"id": id(&paid), "content": "Alex paid 59 euros at the dentist", "user_directed": true})).await;
    assert_eq!(under(&m, &paid).await, Value::Null);
}

/// What the person said themselves is not rewritten while a day is judged,
/// and nobody but the dream puts a note under a fact.
#[tokio::test]
async fn a_row_in_the_persons_words_stays_beside_the_fact() {
    let m = Mem::start().await;
    let day = days_ago(3);
    let theirs = m
        .add(json!({"content": "My dentist is Dr. Boyle", "from": "user", "tier": "semantic", "global": true, "user_directed": true}))
        .await;
    let paid = note(&m, &day, "Alex paid 95 euros at the dentist").await;
    let (status, refused) = fact(&m, &day, "Dentist: Dr. Boyle, 95 euros.", &[&paid], &[&theirs]).await;
    assert_eq!(status, 400, "{refused}");
    let open = page(&m, &day, "open", json!([])).await;
    assert!(open.get("facts").is_none(), "{open}");
    m.ok("add", json!({"content": "Alex likes the dentist", "global": true, "notes": [id(&paid)]})).await;
    assert_eq!(under(&m, &paid).await, Value::Null);
}

/// Another person's note is not put under the owner's fact.
#[tokio::test]
async fn a_note_of_another_account_stays_its_own() {
    let m = Mem::start().await;
    let day = days_ago(3);
    let guest = m
        .add_given(json!({"content": "Robin keeps bees", "type": "fact", "from": "user", "global": true, "account_id": "acc-robin",
            "occurred_at": local_noon(&day)}))
        .await;
    fact(&m, &day, "Bees: Robin keeps them.", &[&guest], &[]).await;
    let held = m.state.episodic.get(&id(&guest)).await.unwrap().unwrap();
    assert_eq!(held.superseded_by, None);
}
