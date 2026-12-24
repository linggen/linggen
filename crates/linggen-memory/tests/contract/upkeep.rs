//! The day calendar, the dream pass's verbs, the old rows to check, the session
//! block, stats, config, the sync protocol, the schema step, health.

use crate::support::*;
use serde_json::{json, Value};

fn id(v: &Value) -> String {
    v["id"].as_str().unwrap().to_string()
}

#[tokio::test]
async fn days_reports_each_day_and_the_first_undone_ones() {
    let m = Mem::start().await;
    let (d3, d2) = (days_ago(3), days_ago(2));
    m.add(json!({"content": "Alex hiked", "occurred_at": local_noon(&d3)}))
        .await;
    m.add(json!({"content": "Alex swam", "occurred_at": local_noon(&d2)}))
        .await;
    m.add(json!({"content": "Alex rested", "tier": "semantic", "user_directed": true, "occurred_at": local_noon(&d2)}))
        .await;
    let harvested = m.ok("harvest_day", json!({"date": d3})).await;
    assert_eq!(
        scrub(&harvested),
        json!({"date": d3, "record": {"harvested_at": "<time>", "judged": 0, "promoted": 0, "forgotten": 0}})
    );
    let remembered = m
        .ok(
            "remember_day",
            json!({"date": d3, "judged": 1, "promoted": 5}),
        )
        .await;
    assert_eq!(
        scrub(&remembered),
        json!({"date": d3, "record": {"harvested_at": "<time>", "remembered_at": "<time>", "judged": 1, "promoted": 0, "forgotten": 0}})
    );
    let data = m.ok("days", json!({})).await;
    // `promoted` is the store's count, not the 5 the caller sent: d2's
    // long-term row was written after d2, about d2.
    let day = |date: &str, scanned: bool, dreamed: bool, unjudged: u32, promoted: u32| {
        json!({
            "date": date, "scanned": scanned, "dreamed": dreamed, "rows": 1,
            "unjudged": unjudged, "past_ttl": 0,
            "harvested_at": if scanned { json!("<time>") } else { Value::Null },
            "remembered_at": if dreamed { json!("<time>") } else { Value::Null },
            "judged": if dreamed { 1 } else { 0 },
            "promoted": promoted,
            "forgotten": 0,
        })
    };
    assert_eq!(
        scrub(&data),
        json!({
            "today": today(),
            "ttl_days": 30,
            "open_issues": 0,
            "first_unscanned": d2,
            "first_undreamed": d2,
            "total_days": 2,
            "scanned_days": 1,
            "dreamed_days": 1,
            "row_days": {d3.clone(): 1, d2.clone(): 2},
            "days": [day(&d3, true, true, 0, 0), day(&d2, false, false, 1, 1)],
        })
    );
    let only = m.ok("days", json!({"undreamed_only": true})).await;
    assert_eq!(only["days"].as_array().unwrap().len(), 1);
    assert_eq!(only["days"][0]["date"], json!(d2));
    let ranged = m.ok("days", json!({"from": d2, "to": d2})).await;
    assert_eq!(ranged["days"][0]["date"], json!(d2));
    assert_refused(
        &m.call("days", json!({"from": "2026/11/01"})).await,
        400,
        "BAD_REQUEST",
        "invalid day \"2026/11/01\": expected YYYY-MM-DD",
    );
}

/// Sweep deletes staged rows past the TTL whose day was remembered after
/// they were written — and nothing else.
#[tokio::test]
async fn sweep_removes_judged_rows_past_the_ttl() {
    let m = Mem::start().await;
    let old = days_ago(40);
    let judged = m
        .add(json!({"type": "learned", "content": "Alex hiked", "occurred_at": local_noon(&old)}))
        .await;
    m.ok("remember_day", json!({"date": old})).await;
    m.add(json!({"type": "learned", "content": "Alex saw a lynx", "occurred_at": local_noon(&old)}))
        .await;
    m.add(json!({"type": "learned", "content": "Alex swam", "occurred_at": local_noon(&days_ago(41))}))
        .await;
    m.written_ago(&id(&judged), 40).await;
    m.add(json!({"content": "Alex kept a diary", "tier": "semantic", "user_directed": true, "occurred_at": local_noon(&old)})).await;
    assert_eq!(
        m.ok("sweep", json!({"dry_run": true})).await,
        json!({"removed": 1, "renewed": [], "dry_run": true, "days": {old.clone(): 1}})
    );
    assert_eq!(m.ok("count", json!({})).await["count"], 4);
    assert_eq!(
        m.ok("sweep", json!({})).await,
        json!({"removed": 1, "renewed": [], "dry_run": false, "days": {old.clone(): 1}})
    );
    assert_refused(
        &m.call("get", json!({"id": id(&judged)})).await,
        404,
        "NOT_FOUND",
        &format!("no fact with id {}", id(&judged)),
    );
    let days = m.ok("days", json!({"from": old, "to": old})).await;
    assert_eq!(days["days"][0]["forgotten"], 1);
    assert_eq!(m.ok("sweep", json!({})).await["removed"], 0);
}

/// A page's stamp covers only what it read: a row filed after the page
/// was handed out stays unjudged, the day is not stamped over it, and the
/// sweep deletes nothing of the day until the late row's own page is done.
#[tokio::test]
async fn a_row_filed_while_a_day_is_dreamed_stays_unjudged() {
    let m = Mem::start().await;
    let old = days_ago(40);
    let seen = m
        .add(json!({"type": "learned", "content": "Alex hiked", "occurred_at": local_noon(&old)}))
        .await;
    let page = m
        .ok("remember_day", json!({"date": old, "page": "open"}))
        .await;
    assert_eq!(page["rows"][0]["id"], json!(id(&seen)));
    let late = m
        .add(json!({"type": "learned", "content": "Alex saw a lynx", "occurred_at": local_noon(&old)}))
        .await;
    let done = m
        .ok(
            "remember_day",
            json!({"date": old, "page": "done", "page_no": page["page_no"]}),
        )
        .await;
    assert_eq!(
        (done["done"].clone(), done["remaining"].clone()),
        (json!(false), json!(1))
    );

    let unjudged = m.ok("list", json!({"day": old, "unjudged": true})).await;
    assert_eq!(
        unjudged
            .as_array()
            .unwrap()
            .iter()
            .map(id)
            .collect::<Vec<_>>(),
        vec![id(&late)]
    );
    assert_eq!(m.ok("sweep", json!({})).await["removed"], 0);
    let page = m
        .ok("remember_day", json!({"date": old, "page": "open"}))
        .await;
    assert_eq!(page["rows"][0]["id"], json!(id(&late)));
    let done = m
        .ok(
            "remember_day",
            json!({"date": old, "page": "done", "page_no": page["page_no"]}),
        )
        .await;
    assert_eq!(done["done"], json!(true));
    for row in [&seen, &late] {
        m.written_ago(&id(row), 40).await;
    }
    assert_eq!(m.ok("sweep", json!({})).await["removed"], 2);
}

/// A thing told months after it happened, and dated so: its day is long
/// past, but the night that judges it does not sweep it. It has a full
/// period from the telling, as any row has.
#[tokio::test]
async fn a_row_told_late_is_not_swept_the_night_it_is_judged() {
    let m = Mem::start().await;
    let june = days_ago(205);
    let told = m
        .add(json!({"content": "Alex moved from Toronto to Halifax that day, for a new job",
            "from": "user", "occurred_at": local_noon(&june)}))
        .await;
    m.ok("remember_day", json!({"date": june})).await;
    let days = m.ok("days", json!({"from": june, "to": june})).await;
    assert_eq!((&days["days"][0]["dreamed"], &days["days"][0]["past_ttl"]), (&json!(true), &json!(0)));
    assert_eq!(m.ok("list", json!({"past_ttl": true})).await, json!([]));
    assert_eq!(m.ok("sweep", json!({})).await["removed"], 0);

    m.written_ago(&id(&told), 366).await;
    assert_eq!(m.ok("list", json!({"past_ttl": true})).await[0]["id"], json!(id(&told)));
    assert_eq!(m.ok("sweep", json!({})).await["removed"], 1);
}

#[tokio::test]
async fn chains_finds_rows_that_cite_each_other() {
    let m = Mem::start().await;
    assert_eq!(
        m.ok("chains", json!({})).await,
        json!({"chains": [], "kind": "cited", "offset": 0, "scanned": 0, "total": 0, "ruled_skipped": 0})
    );
    let first = m
        .add(json!({"content": "OPEN: the backup job fails on Sundays", "tier": "semantic", "user_directed": true}))
        .await;
    let second = m
        .add(json!({"content": format!("fixed the backup job (closes {})", id(&first)), "tier": "semantic", "user_directed": true}))
        .await;
    let data = m.ok("chains", json!({"kind": "cited"})).await;
    assert_eq!(data["total"], 1, "{data}");
    assert_eq!(data["scanned"], 2);
    let members: Vec<String> = data["chains"][0]["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(id)
        .collect();
    assert_eq!(members, vec![id(&first), id(&second)], "{data}");
    assert_eq!(data["chains"][0]["derived_only"], true, "{data}");
    let marker = m.ok("chains", json!({"kind": "marker"})).await;
    assert_eq!(marker["kind"], "marker", "{marker}");
    assert_refused(
        &m.call("chains", json!({"kind": "loops"})).await,
        400,
        "BAD_REQUEST",
        "invalid kind \"loops\": expected \"cited\", \"marker\", \"subject\", \"due\", or \"solve\"",
    );
}

/// The long-term rows with `status: todo`, whatever directory they are
/// about: one list, and one count under the name hosts read — in `days`,
/// `stats` and the session's upkeep line. A short-term one is the person's
/// unfinished business and in neither.
#[tokio::test]
async fn the_old_rows_to_check_are_one_list_and_one_count() {
    let m = Mem::start().await;
    let mut ids = Vec::new();
    for (content, extra) in [
        ("Alex lives in Lisbon", json!({"tier": "core"})),
        ("Alex keeps two hives", json!({"tier": "semantic", "cwd": "/srv/hives"})),
        ("Alex sells honey", json!({"tier": "semantic"})),
        ("Alex talks of a new smoker", json!({"tier": "episodic"})),
    ] {
        let mut body = json!({"content": content, "from": "user", "user_directed": true, "type": "fact"});
        body.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        ids.push(id(&m.add(body).await));
    }
    let count = |v: &Value| v["open_issues"].clone();
    assert_eq!(count(&m.ok("days", json!({})).await), json!(0));
    for (row, doubt) in [(0, "still Lisbon?"), (1, "two or four?")] {
        m.ok("update", json!({"id": ids[row], "status": "todo", "log_line": doubt, "dream": true}))
            .await;
    }
    m.ok("update", json!({"id": ids[3], "status": "todo", "log_line": "a task, not a doubt", "user_directed": true})).await;

    let list = m.ok("chains", json!({"kind": "solve"})).await;
    assert_eq!((&list["kind"], &list["total"]), (&json!("solve"), &json!(2)), "{list}");
    let rows: Vec<&str> = list["rows"].as_array().unwrap().iter().map(|r| r["id"].as_str().unwrap()).collect();
    assert_eq!(rows, [&ids[0], &ids[1]]);
    let doubted = list["rows"][1]["content"].as_str().unwrap();
    assert!(doubted.ends_with("] two or four?"), "{doubted}");
    assert_eq!(count(&m.ok("days", json!({})).await), json!(2));
    assert_eq!(count(&m.ok("stats", json!({})).await), json!(2));
    let upkeep = m.ok("session_start", json!({"upkeep": "local"})).await["upkeep"].clone();
    assert_eq!(
        upkeep,
        json!("memory upkeep: 2 item(s) awaiting review — offer /linggen:solve (memory_upkeep op=chains kind=solve has the facts)")
    );

    // Settled: the person's answer, then the word that it is fine as it is.
    m.ok("update", json!({"id": ids[1], "content": "Alex keeps four hives", "status": "close", "user_directed": true})).await;
    m.ok("update", json!({"id": ids[0], "status": "close"})).await;
    assert_eq!(m.ok("chains", json!({"kind": "solve"})).await["total"], 0);
    assert_eq!(count(&m.ok("stats", json!({})).await), json!(0));
}

/// A doubted row, the ones its doubt names and rows all ruled on are not
/// served again by a merge scan, and the scan says so. An edit brings a row
/// back, and a newer row brings a ruled one back beside it: it may be what
/// overtakes it.
#[tokio::test]
async fn a_doubted_or_settled_row_is_not_served_by_a_merge_scan() {
    let m = Mem::start().await;
    let a = id(&m.add(json!({"content": "the hive build is in progress", "tier": "semantic", "dream": true})).await);
    let b = id(&m.add(json!({"content": format!("the hive stands (see {a})"), "tier": "semantic", "dream": true})).await);
    let c = id(&m.add(json!({"content": "the smoker is uncommitted", "tier": "semantic", "dream": true})).await);
    let total = |kind: &'static str| {
        let m = &m;
        async move {
            let data = m.ok("chains", json!({"kind": kind})).await;
            (data["total"].as_u64().unwrap(), data["ruled_skipped"].as_u64().unwrap())
        }
    };
    assert_eq!((total("cited").await, total("marker").await), ((1, 0), (1, 0)));
    let doubt = json!({"id": b, "status": "todo", "log_line": format!("one with {c}?"), "dream": true});
    m.ok("update", doubt).await;
    assert_eq!((total("marker").await, total("cited").await), ((0, 3), (0, 3)));
    for (row, status) in [(&a, "close"), (&b, "close"), (&c, "todo")] {
        m.ok("update", json!({"id": row, "status": status, "log_line": format!("{status} again"), "dream": true})).await;
    }
    for kind in ["cited", "marker", "subject"] {
        assert_eq!(total(kind).await, (0, 3), "{kind}");
    }
    m.ok("update", json!({"id": a, "content": "the hive build is in progress again", "dream": true})).await;
    assert_eq!((total("cited").await, total("marker").await), ((1, 2), (0, 2)));
    m.ok("update", json!({"id": a, "status": "close"})).await;
    let d = id(&m.add(json!({"content": "the hive is not started", "tier": "semantic", "dream": true})).await);
    assert_eq!((total("cited").await, total("marker").await), ((0, 3), (1, 3)));
    m.ok("update", json!({"id": d, "content": format!("the hive is done, closes {a}"), "dream": true})).await;
    assert_eq!(total("cited").await, (1, 3));
    let chain = m.ok("chains", json!({"kind": "cited"})).await["chains"][0].clone();
    assert_eq!(chain["rows"].as_array().unwrap().len(), 3, "{chain}");
}

/// A write that lost on another machine, as it comes to the primary: a line
/// on the row that won (an archived one's successor), which turns `todo`
/// without counting as an edit; with no such row, an open short-term row of
/// its own words; nothing when it had none. Sent twice, kept once.
#[tokio::test]
async fn a_lost_write_is_kept_on_the_row_that_won_or_on_its_own() {
    let m = Mem::start().await;
    let said = json!({"tier": "semantic", "from": "user", "user_directed": true});
    let add = |content: &str| {
        let mut body = said.clone();
        body["content"] = json!(content);
        body
    };
    let old = id(&m.add(add("Alex keeps two hives")).await);
    let now = m.ok("add", {
        let mut body = add("Alex keeps four hives");
        body["replace_ids"] = json!([old]);
        body
    }).await["fact"].clone();

    let lost = json!({"kind": "replica-conflict", "row_ids": [old], "note": "it said:\nthree hives"});
    for _ in 0..2 {
        let kept = m.ok("issue_add", lost.clone()).await;
        assert_eq!(kept["fact"]["id"], now["id"], "{kept}");
    }
    let won = m.ok("get", json!({"id": now["id"]})).await;
    assert_eq!(unstamped(&won["content"]), "Alex keeps four hives\n[stamp] it said: three hives");
    assert_eq!((&won["status"], &won["updated_at"]), (&json!("todo"), &now["updated_at"]));

    // Deleted here: kept as the write said it, in its writer's words.
    let gone = json!({"row_ids": ["deleted"], "note": "not taken — it said: three hives",
        "row": {"content": "Alex keeps three hives", "from": "user", "type": "preference"}});
    for _ in 0..2 {
        m.ok("issue_add", gone.clone()).await;
    }
    let open = m.ok("list", json!({"episodic": true, "status": "todo"})).await;
    assert_eq!(open.as_array().unwrap().len(), 1, "{open}");
    assert_eq!((&open[0]["from"], &open[0]["type"]), (&json!("user"), &json!("preference")));
    assert_eq!(unstamped(&open[0]["content"]), "Alex keeps three hives\n[stamp] not taken — it said: three hives");
    // A change of fields alone has no words of its own.
    let none = m.ok("issue_add", json!({"row_ids": ["deleted"], "note": "delete this row", "row": {}})).await;
    assert_eq!(none["action"], "none");
    // An older replica sends its note alone.
    m.ok("issue_add", json!({"kind": "replica-conflict", "row_ids": [], "note": "refused: too long"})).await;
    assert_eq!(m.ok("count", json!({"episodic": true})).await["count"], 2);
    assert_refused(
        &m.call("issue_add", json!({"note": " "})).await,
        400,
        "BAD_REQUEST",
        "note is required",
    );
}

#[tokio::test]
async fn session_start_answers_core_memory_as_a_block() {
    let m = Mem::start().await;
    assert_eq!(
        m.ok("session_start", json!({})).await,
        json!({
            "block": "", "candidates": [], "candidates_line": "", "chars": 0,
            "core": [], "core_block": "", "index": [], "index_block": "", "index_skipped": 0,
            "open": [], "open_block": "", "open_skipped": 0, "upkeep": "",
            "rules_block": ling_mem::reminders::RULES_BLOCK,
        })
    );
    let core = m
        .add(json!({"content": "Alex lives in Lisbon", "tier": "core", "user_directed": true, "from": "user"}))
        .await;
    m.add_given(json!({"content": "the guest lives in Porto", "tier": "core", "user_directed": true, "account_id": "u-guest"}))
        .await;
    m.add(json!({"content": "Alex keeps bees", "tier": "semantic", "user_directed": true}))
        .await;
    let block = format!(
        "## Profile — who the user is\n\n- Alex lives in Lisbon (id={})",
        id(&core)
    );
    assert_eq!(
        m.ok("session_start", json!({})).await,
        json!({
            "block": block, "candidates": [], "candidates_line": "", "chars": block.chars().count(),
            "core": [core], "core_block": block, "index": [], "index_block": "", "index_skipped": 0,
            "open": [], "open_block": "", "open_skipped": 0, "upkeep": "",
            "rules_block": ling_mem::reminders::RULES_BLOCK,
        })
    );
    let guests = m
        .ok_given("session_start", json!({"account": "u-guest"}))
        .await;
    assert_eq!(guests["core"][0]["content"], "the guest lives in Porto");
    assert_eq!(
        m.ok("session_start", json!({"core": false})).await["core"],
        json!([])
    );
}

/// The open tasks a session is told of: the short-term ones about its project,
/// and of the others only the count (Hanli 2026-12-23); none of another
/// account, a closed row, an ordinary row or a long-term one.
#[tokio::test]
async fn session_start_lists_the_open_tasks_of_its_project() {
    let m = Mem::start().await;
    // A task takes no folder from where it is written: each is filed after.
    let filed = async |content: &str, dir: &str| {
        let row = m.add(json!({"content": format!("{content}\n[2026-12-01] asked"), "status": "todo"})).await;
        m.ok("update", json!({"id": id(&row), "scope": dir})).await;
        row
    };
    let here = filed("move the vet visit to Wednesday", "/opt/alex/proj").await;
    let below = filed("pick the router brand", "/opt/alex/proj/sub").await;
    let above = filed("renew the passport in spring", "/opt/alex").await;
    let person = m
        .add(json!({"content": "learn to bake sourdough\n[2026-12-01] asked", "global": true, "status": "todo"}))
        .await;
    let other_project = filed("sell the old bicycle", "/opt/other/shed").await;
    filed("water the ferns on Sunday", "/opt/alex/proj").await;
    let done = filed("book the dentist", "/opt/alex/proj").await;
    m.ok("update", json!({"id": id(&done), "status": "close"}))
        .await;
    m.add(json!({"content": "Alex keeps goats", "cwd": "/opt/alex/proj"}))
        .await;
    let long_term = m
        .add(json!({"content": "Alex plans a long hike\n[2026-12-01] asked", "cwd": "/opt/alex/proj", "tier": "semantic", "user_directed": true, "status": "todo"}))
        .await;
    // It was stored as not settled: leaving it out below is the tier's doing.
    assert_eq!(long_term["tier"], "semantic");
    assert_eq!(long_term["status"], "todo");
    let guests = m
        .add_given(json!({"content": "the guest plans a boat trip\n[2026-12-01] asked", "status": "todo", "account_id": "u-guest"}))
        .await;
    m.ok_given("update", json!({"id": id(&guests), "scope": "/opt/alex/proj", "account": "u-guest"})).await;

    let start = m
        .ok(
            "session_start",
            json!({"cwd": "/opt/alex/proj/sub", "root": "/opt/alex/proj"}),
        )
        .await;
    let shown: Vec<String> = start["open"].as_array().unwrap().iter().map(id).collect();
    // The ferns row is the sixth: same directory as the vet row, also open.
    assert_eq!(shown.len(), 4, "{start}");
    for w in [&here, &below, &above] {
        assert!(shown.contains(&id(w)), "{} missing from {start}", id(w));
    }
    for w in [&person, &other_project] {
        assert!(!shown.contains(&id(w)), "{} in {start}", id(w));
    }
    // The three filed under the root come first.
    let first: Vec<&String> = shown.iter().take(3).collect();
    for w in [&here, &below] {
        assert!(first.contains(&&id(w)), "{} not first in {start}", id(w));
    }
    let block = start["open_block"].as_str().unwrap();
    assert!(
        block.starts_with("## Open tasks\nThese are your open tasks (active first)"),
        "{block}"
    );
    assert!(
        block.contains(&format!(
            "- move the vet visit to Wednesday ({}, id={})",
            local_day_of(&here),
            id(&here)
        )),
        "{block}"
    );
    assert!(block.contains("(2 open tasks are about other folders"), "{block}");
    for gone in [
        "sell the old bicycle",
        "book the dentist",
        "Alex keeps goats",
        "long hike",
        "boat trip",
    ] {
        assert!(!block.contains(gone), "{gone} in {block}");
    }
    assert!(start["block"].as_str().unwrap().contains(block));
    // No cwd, no open rows; another root sees its own.
    assert_eq!(m.ok("session_start", json!({})).await["open"], json!([]));
    let other = m
        .ok(
            "session_start",
            json!({"cwd": "/opt/other/shed", "root": "/opt/other/shed"}),
        )
        .await;
    assert!(other["open_block"]
        .as_str()
        .unwrap()
        .contains("sell the old bicycle"));
    let other_block = other["open_block"].as_str().unwrap();
    assert!(!other_block.contains("vet visit"), "{other_block}");
    // The guest sees the guest's row only.
    let guest = m
        .ok_given(
            "session_start",
            json!({"account": "u-guest", "cwd": "/opt/alex/proj", "root": "/opt/alex/proj"}),
        )
        .await;
    let text = guest["open_block"].as_str().unwrap();
    assert!(
        text.contains("boat trip") && !text.contains("vet visit"),
        "{text}"
    );
}

#[tokio::test]
async fn session_start_indexes_the_whole_project_nearest_first() {
    let m = Mem::start().await;
    for dir in [
        "/opt/alex/w",
        "/opt/alex/w/a",
        "/opt/alex/w/b/c",
        "/opt/alex",
        "/opt/other",
    ] {
        m.add(json!({"content": format!("rule {dir}"), "cwd": dir, "summary": format!("line {dir}"), "tier": "semantic", "user_directed": true}))
            .await;
    }
    let shown = |start: &Value| -> Vec<String> {
        start["index_block"]
            .as_str()
            .unwrap()
            .lines()
            .filter_map(|l| l.strip_prefix("- line "))
            .map(|l| l.split(" (id=").next().unwrap().to_string())
            .collect()
    };
    // From the root: its own, the parent above, then the project's other
    // folders by distance — never another project.
    let at_root = m
        .ok("session_start", json!({"cwd": "/opt/alex/w", "root": "/opt/alex/w"}))
        .await;
    assert_eq!(
        shown(&at_root),
        ["/opt/alex/w", "/opt/alex", "/opt/alex/w/a", "/opt/alex/w/b/c"],
        "{at_root}"
    );
    // From a folder: it first, then its parents, then the rest of the project.
    let in_a = m
        .ok("session_start", json!({"cwd": "/opt/alex/w/a", "root": "/opt/alex/w"}))
        .await;
    assert_eq!(
        shown(&in_a),
        ["/opt/alex/w/a", "/opt/alex/w", "/opt/alex", "/opt/alex/w/b/c"],
        "{in_a}"
    );
}

fn local_day_of(row: &Value) -> String {
    let at: chrono::DateTime<chrono::Utc> = row["updated_at"]
        .as_str()
        .or(row["created_at"].as_str())
        .unwrap()
        .parse()
        .unwrap();
    at.with_timezone(&chrono::Local)
        .format("%Y-%m-%d")
        .to_string()
}

/// The upkeep line comes only when the host asks, and an engine on another
/// machine is not offered `dream_run`.
#[tokio::test]
async fn session_start_says_the_upkeep_line_only_when_asked() {
    let m = Mem::start().await;
    let (d3, d2) = (days_ago(3), days_ago(2));
    m.add(json!({"content": "Alex hiked", "occurred_at": local_noon(&d3)}))
        .await;
    m.add(json!({"content": "Alex swam", "occurred_at": local_noon(&d2)}))
        .await;
    assert_eq!(m.ok("session_start", json!({})).await["upkeep"], "");
    let local = m.ok("session_start", json!({"upkeep": "local"})).await;
    let line = local["upkeep"].as_str().unwrap();
    assert_eq!(
        line,
        format!("memory upkeep: 2 days undreamed (oldest {d3}) — offer to run the dream: /linggen:dream runs it with this session's model; memory_upkeep op=dream_run offloads it to the Linggen engine")
    );
    assert_eq!(local["block"], json!(line));
    let remote = m.ok("session_start", json!({"upkeep": "remote"})).await;
    assert!(
        !remote["upkeep"].as_str().unwrap().contains("dream_run"),
        "{remote}"
    );
    assert!(remote["upkeep"]
        .as_str()
        .unwrap()
        .starts_with("memory upkeep: 2 days undreamed"));
    // One day is noise.
    let quiet = Mem::start().await;
    quiet
        .add(json!({"content": "Alex hiked", "occurred_at": local_noon(&d3)}))
        .await;
    assert_eq!(
        quiet.ok("session_start", json!({"upkeep": "local"})).await["upkeep"],
        ""
    );
}

#[tokio::test]
async fn stats_counts_each_tier() {
    let m = Mem::start().await;
    m.add(json!({"content": "Alex lives in Lisbon", "tier": "core", "user_directed": true}))
        .await;
    let kept = m
        .add(json!({"content": "Alex uses vim", "tier": "semantic", "user_directed": true}))
        .await;
    m.add(json!({"content": "Alex uses helix", "replace_ids": [id(&kept)]}))
        .await;
    m.add(json!({"content": "Alex tried emacs"})).await;
    let mut data = m.ok("stats", json!({})).await;
    let disk = data.as_object_mut().unwrap().remove("disk_bytes").unwrap();
    for k in ["semantic", "episodic", "total"] {
        assert!(disk[k].as_u64().unwrap() > 0, "{disk}");
    }
    assert_eq!(
        data,
        json!({
            "embedding_model": "Qwen/Qwen3-Embedding-0.6B",
            "expired": 1,
            "last_remembered_at": null,
            "open_issues": 0,
            "per_tier": {"core": 1, "semantic": 1, "episodic": 1},
            "remembered_days": 0,
            "schema_version": 4,
            "total": 3,
            "ttl_days": 30,
        })
    );
}

/// The two knobs. (`network` rides in the same file; another change owns
/// it, so it is left out here.)
#[tokio::test]
async fn config_reads_and_writes_the_two_knobs() {
    let m = Mem::start().await;
    let knobs = |mut v: Value| {
        v.as_object_mut().unwrap().remove("network");
        v
    };
    let (status, env) = m.get("/api/config").await;
    assert_eq!(status, 200);
    assert_eq!(env["ok"], true);
    assert_eq!(env.as_object().unwrap().len(), 2);
    assert_eq!(
        knobs(env["data"].clone()),
        json!({"episodic_ttl_days": 30, "recall_min_score": 0.699999988079071})
    );
    let (status, env) = m
        .put(
            "/api/config",
            json!({"episodic_ttl_days": 14, "recall_min_score": 0.5}),
        )
        .await;
    assert_eq!(status, 200);
    let mut want = json!({"episodic_ttl_days": 14, "recall_min_score": 0.5});
    assert_eq!(knobs(env["data"].clone()), want);
    assert_eq!(knobs(m.get("/api/config").await.1["data"].clone()), want);
    // A field left out takes its default.
    m.put("/api/config", json!({"episodic_ttl_days": 3})).await;
    want = json!({"episodic_ttl_days": 3, "recall_min_score": 0.699999988079071});
    assert_eq!(knobs(m.get("/api/config").await.1["data"].clone()), want);
    assert_refused(
        &m.put("/api/config", json!({"episodic_ttl_days": 4000}))
            .await,
        400,
        "BAD_REQUEST",
        "episodic_ttl_days must be from 1 to 365",
    );
    assert_refused(
        &m.put("/api/config", json!({"recall_min_score": 1.5})).await,
        400,
        "BAD_REQUEST",
        "recall_min_score must be between 0.0 and 1.0",
    );
}

/// What a replica pulls: rows with their vectors and table, tombstones,
/// the calendar, paged by sequence.
#[tokio::test]
async fn sync_serves_changes_rows_and_role() {
    let m = Mem::start().await;
    let (status, env) = m.get("/api/sync/role").await;
    assert_eq!(status, 200);
    let primary = json!({
        "role": "primary", "upstream": null, "approved": false, "waiting_for_approval": false,
        "online": false, "last_sync": null, "queued": 0, "error": null,
    });
    assert_eq!(env, json!({"ok": true, "data": primary}));
    assert_eq!(m.ok("role", json!({})).await, primary);

    let a = m
        .add(json!({"content": "Alex keeps bees", "tier": "semantic", "user_directed": true}))
        .await;
    let b = m.add(json!({"content": "Alex checked the hive"})).await;
    m.ok("delete", json!({"id": id(&b)})).await;
    let (_, env) = m.get("/api/sync/changes?since=0&limit=1").await;
    let page = &env["data"];
    assert_eq!(page["model"], "Qwen/Qwen3-Embedding-0.6B");
    assert_eq!(
        (
            page["head"].clone(),
            page["next"].clone(),
            page["more"].clone()
        ),
        (json!(3), json!(1), json!(true))
    );
    assert_eq!(page["rows"][0]["table"], "semantic");
    assert_eq!(page["rows"][0]["row"]["id"], json!(id(&a)));
    assert_eq!(
        page["rows"][0]["row"]["vector"].as_array().unwrap().len(),
        1024
    );
    assert_eq!(page["days"], Value::Null);
    // What a replica one release older reads: an empty review queue.
    assert_eq!(page["issues"], json!({"issues": []}));

    let (_, env) = m.get("/api/sync/changes?since=1").await;
    let page = &env["data"];
    assert_eq!(
        (page["next"].clone(), page["more"].clone()),
        (json!(3), json!(false))
    );
    // The staged row was written and deleted: one tombstone for it.
    assert_eq!(page["rows"], json!([]));
    assert_eq!(page["tombstones"], json!([id(&b)]));

    let (_, env) = m
        .get(&format!("/api/sync/rows?ids={},{},zz", id(&a), id(&b)))
        .await;
    let data = &env["data"];
    assert_eq!(data["rows"].as_array().unwrap().len(), 1);
    assert_eq!(data["rows"][0]["row"]["content"], "Alex keeps bees");
    assert_eq!(data["tombstones"], json!([id(&b), "zz"]));
}

#[tokio::test]
async fn the_schema_step_runs_on_a_scratch_store_and_backs_it_up() {
    let m = Mem::start().await;
    m.add(json!({"content": "Alex keeps bees", "tier": "semantic", "user_directed": true}))
        .await;
    assert_refused(
        &m.post("/api/schema/apply", json!({})).await,
        400,
        "BAD_REQUEST",
        "the v2 step drops the contexts and tags columns — pass confirm:true",
    );
    let (status, env) = m.post("/api/schema/apply", json!({"confirm": true})).await;
    assert_eq!(status, 200, "{env}");
    let data = &env["data"];
    assert_eq!(data["schema_version"], 4);
    let backup = std::path::PathBuf::from(data["backup_dir"].as_str().unwrap());
    assert!(
        backup.starts_with(m.data_dir().join("memory/backups")),
        "{backup:?}"
    );
    assert!(backup.join("memory.lancedb").is_dir());
    assert_eq!(m.ok("count", json!({})).await["count"], 1, "rows survive");
}

#[tokio::test]
async fn health_answers_the_version() {
    let m = Mem::start().await;
    assert_eq!(
        m.get("/api/health").await,
        (
            200,
            json!({"ok": true, "data": {"status": "healthy", "version": env!("CARGO_PKG_VERSION")}})
        )
    );
}
