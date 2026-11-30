//! A long-term row that is true only for a period carries a date on which
//! the nightly dream looks at it again (`review_at`): what writes it, what
//! reads it back, and what the dream's review turn is handed and may do.

use crate::support::*;
use serde_json::{json, Value};

fn id(v: &Value) -> String {
    v["id"].as_str().unwrap().to_string()
}

/// A date alone is a date: the writer says it the way a model does, the
/// row keeps it as that day's start, an update moves it, and a row with no
/// date reads exactly as it did before the field existed.
#[tokio::test]
async fn a_row_keeps_the_date_it_is_to_be_looked_at_again() {
    let m = Mem::start().await;
    let plan = m
        .add(json!({"content": "3.0 ships in December", "tier": "semantic", "dream": true, "review_at": "2026-12-30"}))
        .await;
    assert_eq!(plan["review_at"], "2026-12-30T00:00:00Z");
    assert_eq!(
        m.ok("get", json!({"id": id(&plan)})).await["review_at"],
        "2026-12-30T00:00:00Z"
    );

    let moved = m
        .ok(
            "update",
            json!({"id": id(&plan), "review_at": "2027-02-01"}),
        )
        .await;
    assert_eq!(moved["review_at"], "2027-02-01T00:00:00Z");
    assert_eq!(moved["content"], "3.0 ships in December");

    let plain = m
        .add(json!({"content": "Alex keeps bees", "tier": "semantic", "dream": true}))
        .await;
    assert!(
        plain.get("review_at").is_none(),
        "a row without a date reads as before: {plain}"
    );
    // Not a date: refused, never stored as something else.
    let (status, _) = m
        .call("add", json!({"content": "x", "review_at": "next spring"}))
        .await;
    assert!(status >= 400, "{status}");
    assert_eq!(m.ok("count", json!({})).await["count"], 2);
}

/// The dream carries the date forward when it promotes a staged row.
#[tokio::test]
async fn a_promote_carries_the_staged_rows_date() {
    let m = Mem::start().await;
    let staged = m
        .add(json!({"content": "Price is $9 until the 3.0 release", "tier": "episodic", "review_at": "2026-12-15"}))
        .await;
    assert_eq!(staged["review_at"], "2026-12-15T00:00:00Z");
    let promoted = m
        .ok(
            "add",
            json!({"content": "Price is $9 until the 3.0 release", "tier": "semantic", "dream": true, "review_at": staged["review_at"]}),
        )
        .await;
    assert_eq!(promoted["fact"]["tier"], "semantic", "{promoted}");
    assert_eq!(promoted["fact"]["review_at"], "2026-12-15T00:00:00Z");
}

// ── The review list (`chains` kind `due`) ───────────────────────────────────

/// A long-term row dated `days` from today (negative = already due).
async fn dated(m: &Mem, content: &str, days: i64) -> Value {
    m.add(json!({"content": content, "tier": "semantic", "dream": true, "review_at": days_ago(-days)}))
        .await
}

fn due_ids(data: &Value) -> Vec<String> {
    data["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| id(&c["row"]))
        .collect()
}

/// Oldest date first; a date still ahead waits; and a night is never more
/// than ten rows, whatever the caller asks.
#[tokio::test]
async fn the_review_list_is_oldest_first_and_never_more_than_ten() {
    let m = Mem::start().await;
    let mut ids = Vec::new();
    for i in 0..12 {
        // Row i is due i days ago... written newest-date first on purpose.
        ids.push(id(&dated(&m, &format!("plan number {i}"), -(i + 1)).await));
    }
    let later = dated(&m, "plan later", 30).await;

    let data = m.ok("chains", json!({"kind": "due", "limit": 50})).await;
    let got = due_ids(&data);
    assert_eq!(got.len(), 10, "{data}");
    assert!(!got.contains(&id(&later)));
    // Row 11 has the oldest date, row 2 the tenth oldest.
    let want: Vec<String> = ids.iter().rev().take(10).cloned().collect();
    assert_eq!(got, want, "{data}");
    assert_eq!(data["total"], 12);
    assert_eq!(data["candidates"][0]["why"], "review_at");
    assert_eq!(
        m.ok("chains", json!({"kind": "due", "limit": 3})).await["candidates"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
}

/// Each ruling takes the row out of the next night's list: a new date, an
/// open item, a closed item, a move down, an update that gives it new words
/// and a new date.
#[tokio::test]
async fn a_ruled_row_leaves_the_review_list() {
    let m = Mem::start().await;
    let still = dated(&m, "plan still true", -5).await;
    let queued = dated(&m, "plan cannot be told", -4).await;
    let closed = dated(&m, "plan was replaced", -3).await;
    let moved = dated(&m, "plan is just a progress note", -2).await;
    let waiting = dated(&m, "plan waiting for nobody", -1).await;
    assert_eq!(
        due_ids(&m.ok("chains", json!({"kind": "due"})).await).len(),
        5
    );

    // Still true: a later date.
    m.ok(
        "update",
        json!({"id": id(&still), "review_at": days_ago(-60), "dream": true}),
    )
    .await;
    // Cannot tell: an open item names it.
    m.ok(
        "issue_add",
        json!({"kind": "review", "row_ids": [id(&queued)], "note": "is the plan finished?"}),
    )
    .await;
    // Ruled: a closed item.
    let issue = m
        .ok(
            "issue_add",
            json!({"kind": "review", "row_ids": [id(&closed)], "note": "replaced by a newer plan"}),
        )
        .await;
    m.ok(
        "issue_resolve",
        json!({"id": issue["issue"]["id"], "outcome": "resolved"}),
    )
    .await;
    // Moved down: no longer long-term.
    m.ok(
        "update",
        json!({"id": id(&moved), "tier": "episodic", "dream": true}),
    )
    .await;

    let left = due_ids(&m.ok("chains", json!({"kind": "due"})).await);
    assert_eq!(left, vec![id(&waiting)]);

    // The solve answers the open item: closed, the row's date still past —
    // the item was filed after its date came, so it stays ruled.
    let open = m.ok("issues", json!({})).await;
    let item = open["issues"][0]["id"].clone();
    m.ok("issue_resolve", json!({"id": item, "outcome": "dismissed"}))
        .await;
    assert_eq!(
        due_ids(&m.ok("chains", json!({"kind": "due"})).await),
        vec![id(&waiting)]
    );
}

/// A row moved down from long-term is a row the dream judged: its day is
/// not pending again (the dream would promote it every night), and the
/// forget sweep ages it out like any judged row.
#[tokio::test]
async fn a_row_moved_down_is_judged_and_not_handed_out_again() {
    let m = Mem::start().await;
    let day = days_ago(3);
    let row = m
        .add(json!({
            "content": "the 3.0 plan ships Friday", "tier": "semantic", "dream": true,
            "occurred_at": local_noon(&day),
        }))
        .await;
    assert!(m.ok("days", json!({"undreamed_only": true})).await["days"]
        .as_array()
        .unwrap()
        .is_empty());

    let moved = m
        .ok(
            "update",
            json!({"id": id(&row), "tier": "episodic", "dream": true}),
        )
        .await;
    assert_eq!(moved["tier"], "episodic");
    // Staged, yet no day is waiting for a dream pass because of it.
    let days = m.ok("days", json!({"undreamed_only": true})).await;
    assert!(days["days"].as_array().unwrap().is_empty(), "{days}");
    let page = m
        .ok("remember_day", json!({"date": day, "page": "open"}))
        .await;
    assert!(page["rows"].as_array().unwrap().is_empty(), "{page}");
}

// ── The dream and the owner's own words ─────────────────────────────────────

/// One of his statements, long-term, as the person's "remember this" puts it.
async fn his(m: &Mem, content: &str, extra: Value) -> Value {
    let mut body =
        json!({"content": content, "from": "user", "tier": "semantic", "user_directed": true});
    for (k, v) in extra.as_object().unwrap() {
        body[k] = v.clone();
    }
    m.add(body).await
}

fn error_of(got: &(u16, Value)) -> String {
    assert_eq!(got.0, 400, "{:?}", got.1);
    got.1["error"].as_str().unwrap().to_string()
}

/// The dream replaces one of his plain long-term rows with a newer truth;
/// the old row is archived and recoverable, never deleted.
#[tokio::test]
async fn the_dream_replaces_a_plain_row_of_his_and_archives_it() {
    let m = Mem::start().await;
    let old = his(&m, "Ship 3.0 in December", json!({})).await;
    let said = m
        .ok(
            "add",
            json!({
                "content": "3.0 shipped on 2026-12-02 (was, 2026-11-20: ship 3.0 in December)",
                "from": "derived", "tier": "semantic", "dream": true,
                "replace_ids": [id(&old)],
            }),
        )
        .await;
    assert_eq!(said["replaced"], json!([id(&old)]), "{said}");
    let kept = m.ok("get", json!({"id": id(&old)})).await;
    assert_eq!(kept["superseded_by"], said["fact"]["id"], "{kept}");
    assert!(kept["expired_at"].is_string(), "{kept}");
    assert_eq!(kept["content"], "Ship 3.0 in December");
    // Out of every default read.
    let live = m.ok("list", json!({"tier": "semantic"})).await;
    assert_eq!(live.as_array().unwrap().len(), 1, "{live}");

    // A newer statement of his overtakes the older one: the same words as
    // the newer row, replacing the older — its content is not rewritten.
    let older = his(&m, "Price is $9 a month", json!({})).await;
    let newer = m
        .ok(
            "add",
            json!({
                "content": "Price is $12 a month", "from": "user", "tier": "semantic",
                "dream": true, "replace_ids": [id(&older)],
            }),
        )
        .await;
    assert_eq!(newer["fact"]["from"], "user");
    assert_eq!(newer["replaced"], json!([id(&older)]));
}

/// If nothing is true in its place, the replacement is a note in staging;
/// his row is archived pointing at it.
#[tokio::test]
async fn an_expired_row_of_his_is_archived_behind_a_staged_note() {
    let m = Mem::start().await;
    let old = his(&m, "Offer ends on the 30th", json!({})).await;
    let note = m
        .ok(
            "add",
            json!({
                "content": "The offer ended on the 30th (was, 2026-11-01: offer ends on the 30th)",
                "from": "derived", "tier": "episodic", "dream": true,
                "replace_ids": [id(&old)],
            }),
        )
        .await;
    assert_eq!(note["fact"]["tier"], "episodic");
    let kept = m.ok("get", json!({"id": id(&old)})).await;
    assert_eq!(kept["superseded_by"], note["fact"]["id"], "{kept}");
    assert!(kept["expired_at"].is_string());
}

/// What the dream may not do to his words is refused, said as such, and
/// nothing changes: a core row, an indexed row (a standing rule), a staged
/// row, a rewrite in place, a move down.
#[tokio::test]
async fn the_dream_is_refused_what_it_may_not_do_to_his_words() {
    let m = Mem::start().await;
    let core = his(&m, "Alex lives in Lisbon", json!({"tier": "core"})).await;
    let rule = his(
        &m,
        "Always run the tests first",
        json!({"indexed": true, "summary": "tests first"}),
    )
    .await;
    let plain = his(&m, "Ship 3.0 in December", json!({})).await;
    let staged = m
        .add(json!({"content": "Maybe ship Friday", "from": "user", "tier": "episodic"}))
        .await;

    for victim in [&core, &rule, &staged] {
        let got = m
            .call(
                "add",
                json!({"content": "something newer", "from": "derived", "tier": "semantic",
                    "dream": true, "replace_ids": [id(victim)]}),
            )
            .await;
        let text = error_of(&got);
        assert!(text.starts_with("NOT FOR THE DREAM"), "{text}");
        assert!(text.contains("kind=review"), "{text}");
        assert!(
            !text.contains("user_directed"),
            "teaches no retry flag: {text}"
        );
    }
    let rewrite = m
        .call(
            "update",
            json!({"id": id(&plain), "content": "Ship 3.0 in January", "dream": true}),
        )
        .await;
    assert!(error_of(&rewrite).starts_with("NOT FOR THE DREAM"));
    let down = m
        .call(
            "update",
            json!({"id": id(&plain), "tier": "episodic", "dream": true}),
        )
        .await;
    assert!(error_of(&down).starts_with("NOT FOR THE DREAM"));

    // Nothing moved: all four rows are as they were.
    for (row, tier, text) in [
        (&core, "core", "Alex lives in Lisbon"),
        (&rule, "semantic", "Always run the tests first"),
        (&plain, "semantic", "Ship 3.0 in December"),
        (&staged, "episodic", "Maybe ship Friday"),
    ] {
        let got = m.ok("get", json!({"id": id(row)})).await;
        assert_eq!(
            (got["tier"].as_str(), got["content"].as_str()),
            (Some(tier), Some(text))
        );
        assert!(got.get("expired_at").is_none(), "{got}");
    }
}

/// Only the dream, or the person, may touch his words: a caller with no
/// warrant cannot replace them or move them down; the person can do all
/// three (and outranks the dream stamp the memory agent's calls carry).
#[tokio::test]
async fn only_the_dream_or_the_person_may_change_his_words() {
    let m = Mem::start().await;
    let plain = his(&m, "Ship 3.0 in December", json!({})).await;
    let replace =
        json!({"content": "Ship 3.0 in January", "from": "derived", "replace_ids": [id(&plain)]});
    let got = m.call("add", replace.clone()).await;
    assert!(error_of(&got).starts_with("BLOCKED by the user-voice merge guard"));
    let down = m
        .call("update", json!({"id": id(&plain), "tier": "episodic"}))
        .await;
    assert!(error_of(&down).starts_with("BLOCKED by the user-voice merge guard"));
    assert_eq!(
        m.ok("get", json!({"id": id(&plain)})).await["tier"],
        "semantic"
    );

    // The person: move down, rewrite, replace.
    let moved = m
        .ok(
            "update",
            json!({"id": id(&plain), "tier": "episodic", "user_directed": true}),
        )
        .await;
    assert_eq!(moved["tier"], "episodic");
    let rule = his(&m, "Always run the tests first", json!({"indexed": true})).await;
    let rewritten = m
        .ok("update", json!({"id": id(&rule), "content": "Always run the tests twice", "user_directed": true}))
        .await;
    assert_eq!(rewritten["content"], "Always run the tests twice");
    let mut person_and_dream = replace;
    person_and_dream["replace_ids"] = json!([id(&rule)]);
    person_and_dream["user_directed"] = json!(true);
    person_and_dream["dream"] = json!(true);
    let data = m.ok("add", person_and_dream).await;
    assert_eq!(data["replaced"], json!([id(&rule)]));
}
