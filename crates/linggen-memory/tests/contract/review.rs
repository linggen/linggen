//! What the dream's review turn is handed (`chains` kind `due`), and what it
//! may do to the person's own rows. A row's old `review_at` is kept and read
//! back, and decides nothing.

use crate::support::*;
use serde_json::{json, Value};

fn id(v: &Value) -> String {
    v["id"].as_str().unwrap().to_string()
}

/// A write carrying a key this build does not know is taken, the key
/// ignored: how an older primary answers a replica that forwards `review_at`
/// (the row is written, the date is not) — never a refusal. The MCP door is
/// the strict one, and a host only sends what its tool list showed it.
#[tokio::test]
async fn a_write_with_a_key_from_a_later_build_is_taken() {
    let m = Mem::start().await;
    let row = m
        .add(json!({"content": "Alex keeps bees", "from_a_later_build": "x"}))
        .await;
    let edited = m
        .ok(
            "update",
            json!({"id": id(&row), "summary": "bees", "from_a_later_build": "y"}),
        )
        .await;
    assert_eq!(edited["summary"], "bees");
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

// ── The review list (`chains` kind `due`) ───────────────────────────────────

/// Put a row straight into the store, last touched `days` ago.
async fn untouched(m: &Mem, content: &str, days: i64) -> String {
    row_touched(m, content, days, |_| ()).await
}

async fn row_touched(
    m: &Mem,
    content: &str,
    days: i64,
    with: impl FnOnce(&mut ling_mem::memory::Memory),
) -> String {
    use ling_mem::memory::{Memory, MemoryType, Origin, Tier};
    let mut row = Memory::new(content, MemoryType::Fact, Origin::User);
    row.tier = Tier::Semantic;
    row.created_at = chrono::Utc::now() - chrono::Duration::days(days);
    with(&mut row);
    m.state.store.insert(&[row.clone()]).await.unwrap();
    row.id
}

async fn due(m: &Mem) -> Vec<String> {
    let data = m.ok("chains", json!({"kind": "due", "limit": 50})).await;
    data["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| id(&c["row"]))
        .collect()
}

/// Each ruling takes the row off the front of the list: still true (also
/// the second time, on a row already `solved`), a doubt, new words, a move
/// down. Never more than ten a night; the rest are reached as they go.
#[tokio::test]
async fn a_ruled_row_leaves_the_front_of_the_review_list() {
    let m = Mem::start().await;
    // Ruled on once already, and its old review date has come and gone.
    let still = row_touched(&m, "the plan for May", 500, |row| {
        let ago = |days| Some(chrono::Utc::now() - chrono::Duration::days(days));
        row.status = ling_mem::memory::Status::Solved;
        row.updated_at = ago(400);
        row.review_at = ago(390);
    })
    .await;
    let doubted = untouched(&m, "the plan for June", 300).await;
    let moved = untouched(&m, "the plan for July", 200).await;
    let mut rest = Vec::new();
    for i in 0..9 {
        rest.push(untouched(&m, &format!("Alex likes tea number {i}"), 100 - i).await);
    }
    let front = due(&m).await;
    assert_eq!(front[..3], [still.clone(), doubted.clone(), moved.clone()]);
    assert_eq!(front[3..], rest[..7]);

    m.ok("update", json!({"id": still, "status": "solved", "dream": true})).await;
    m.ok("update", json!({"id": doubted, "status": "solve", "log_line": "held?", "dream": true})).await;
    m.ok("update", json!({"id": moved, "tier": "episodic", "user_directed": true})).await;
    assert_eq!(due(&m).await, rest);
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

/// The dream's replace of `victim` with a newer truth, refused in its own
/// words and sent to say its doubt on the row; nothing changes.
async fn the_dream_cannot_replace(m: &Mem, victim: &Value, tier: &str, text: &str) {
    let got = m
        .call(
            "add",
            json!({"content": "something newer", "from": "derived", "tier": "semantic",
                "dream": true, "replace_ids": [id(victim)]}),
        )
        .await;
    let why = error_of(&got);
    assert!(why.starts_with("NOT FOR THE DREAM"), "{why}");
    assert!(why.contains("status=solve and log_line"), "{why}");
    assert!(
        !why.contains("user_directed"),
        "teaches no retry flag: {why}"
    );
    let kept = m.ok("get", json!({"id": id(victim)})).await;
    assert_eq!(
        (kept["tier"].as_str(), kept["content"].as_str()),
        (Some(tier), Some(text))
    );
    assert!(kept.get("expired_at").is_none(), "{kept}");
}

#[tokio::test]
async fn the_dream_cannot_replace_a_core_row_of_his() {
    let m = Mem::start().await;
    let core = his(&m, "Alex lives in Lisbon", json!({"tier": "core"})).await;
    the_dream_cannot_replace(&m, &core, "core", "Alex lives in Lisbon").await;
}

#[tokio::test]
async fn the_dream_cannot_replace_a_standing_rule_of_his() {
    let m = Mem::start().await;
    let rule = his(
        &m,
        "Always run the tests first",
        json!({"indexed": true, "summary": "tests first"}),
    )
    .await;
    the_dream_cannot_replace(&m, &rule, "semantic", "Always run the tests first").await;
}

/// A short-term row is hard-deleted when replaced: not the dream's to take.
#[tokio::test]
async fn the_dream_cannot_replace_a_staged_row_of_his() {
    let m = Mem::start().await;
    let staged = m
        .add(json!({"content": "Maybe ship Friday", "from": "user", "tier": "episodic"}))
        .await;
    the_dream_cannot_replace(&m, &staged, "episodic", "Maybe ship Friday").await;
}

#[tokio::test]
async fn the_dream_cannot_rewrite_his_words_in_place() {
    let m = Mem::start().await;
    let plain = his(&m, "Ship 3.0 in December", json!({})).await;
    let got = m
        .call(
            "update",
            json!({"id": id(&plain), "content": "Ship 3.0 in January", "dream": true}),
        )
        .await;
    assert!(error_of(&got).starts_with("NOT FOR THE DREAM"));
    let kept = m.ok("get", json!({"id": id(&plain)})).await;
    assert_eq!(kept["content"], "Ship 3.0 in December");
}

/// The sweep would delete his words once they are short-term and old: only
/// the person moves them down (the dream replaces the row instead, which
/// archives it).
#[tokio::test]
async fn the_dream_cannot_move_his_words_down() {
    let m = Mem::start().await;
    let plain = his(&m, "Ship 3.0 in December", json!({})).await;
    let got = m
        .call(
            "update",
            json!({"id": id(&plain), "tier": "episodic", "dream": true}),
        )
        .await;
    assert!(error_of(&got).starts_with("NOT FOR THE DREAM"));
    assert_eq!(
        m.ok("get", json!({"id": id(&plain)})).await["tier"],
        "semantic"
    );
}

/// A caller with no warrant — not the dream, not the person — cannot
/// replace his words.
#[tokio::test]
async fn nobody_else_can_replace_his_words() {
    let m = Mem::start().await;
    let plain = his(&m, "Ship 3.0 in December", json!({})).await;
    let got = m
        .call(
            "add",
            json!({"content": "Ship 3.0 in January", "from": "derived", "tier": "semantic",
                "replace_ids": [id(&plain)]}),
        )
        .await;
    assert!(error_of(&got).starts_with("BLOCKED by the user-voice merge guard"));
    assert_eq!(m.ok("count", json!({})).await["count"], 1);
}

/// ... nor move them down, which the sweep would turn into deleting them.
#[tokio::test]
async fn nobody_else_can_move_his_words_down() {
    let m = Mem::start().await;
    let plain = his(&m, "Ship 3.0 in December", json!({})).await;
    let got = m
        .call("update", json!({"id": id(&plain), "tier": "episodic"}))
        .await;
    assert!(error_of(&got).starts_with("BLOCKED by the user-voice merge guard"));
    assert_eq!(
        m.ok("get", json!({"id": id(&plain)})).await["tier"],
        "semantic"
    );
}

/// The person may do all three, and outranks the dream stamp the memory
/// agent's calls carry (an attended solve's fix after the person answered).
#[tokio::test]
async fn the_person_may_change_his_words_and_outranks_the_dream() {
    let m = Mem::start().await;
    let plain = his(&m, "Ship 3.0 in December", json!({})).await;
    let moved = m
        .ok(
            "update",
            json!({"id": id(&plain), "tier": "episodic", "user_directed": true}),
        )
        .await;
    assert_eq!(moved["tier"], "episodic");

    let rule = his(&m, "Always run the tests first", json!({"indexed": true})).await;
    let rewritten = m
        .ok(
            "update",
            json!({"id": id(&rule), "content": "Always run the tests twice", "user_directed": true}),
        )
        .await;
    assert_eq!(rewritten["content"], "Always run the tests twice");

    let data = m
        .ok(
            "add",
            json!({"content": "Run the tests thrice", "from": "derived", "tier": "semantic",
                "replace_ids": [id(&rule)], "user_directed": true, "dream": true}),
        )
        .await;
    assert_eq!(data["replaced"], json!([id(&rule)]));
}
