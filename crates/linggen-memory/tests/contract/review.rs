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
