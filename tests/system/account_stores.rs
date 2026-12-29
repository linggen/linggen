//! All data follows the account (doc/product-spec.md design principle 9):
//! the engine's own stores that carry a person's data — the activity log,
//! quests, a phone's facts, the Photos backup, skill sync, retained topics —
//! keep each account's part in its own place. The home account's stay where
//! they always were; another account's lie under `accounts/<folder>/`. A
//! paired phone of another account writes and reads only its own; a
//! signed-out phone carries no account and is refused `not-identified` (or
//! `not_your_app` at a door that names an app, which it may not use). Each
//! phone is raised to edit, so no refusal here is its level's.
//!
//! The phones reach this Mac over plain HTTP from the LAN, with their device
//! tokens, as `person_lan` does, and over the channel as `frame_account`
//! does; the accounts are invented ids, and the site is a closed port.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::app_index::{action, install_app_with};
use crate::person_lan::lan_address;
use crate::support::peer::Peer;
use crate::support::{Setup, World};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

const HOME_PHONE: &str = "tok-home-phone";
const FRIENDS_PHONE: &str = "tok-friend-phone";
const SIGNED_OUT_PHONE: &str = "tok-signed-out-phone";

fn sign_in(w: &World, id: &str) {
    std::fs::write(
        w.home.linggen_home().join("account.toml"),
        format!("api_token = \"test-token\"\nuser_id = \"{id}\"\n"),
    )
    .expect("sign in");
}

/// A phone row as pairing keeps it: signed in to `account` (vouched for by
/// the relay), or signed out.
fn phone(id: &str, token: &str, account: Option<&str>) -> Value {
    let mut row = json!({
        "id": id, "name": id, "secret": token, "created_at": 0,
        "kind": "phone", "contract": 1,
    });
    if let Some(a) = account {
        row["account"] = json!({"id": a, "name": a});
        row["verified_account"] = json!(a);
    }
    row
}

/// Three phones paired to this Mac: its home account's own, another
/// account's, and a signed-out one; the two that are not the owner's are
/// raised to edit, and the home account is set at read for when this Mac is
/// signed in to another.
fn pair_three_phones(w: &World, home: &str) {
    let rows = json!([
        phone("phone-home", HOME_PHONE, Some(home)),
        phone("phone-friend", FRIENDS_PHONE, Some("u-friend")),
        phone("phone-out", SIGNED_OUT_PHONE, None),
    ]);
    std::fs::write(w.home.linggen_home().join("paired-devices.json"), rows.to_string()).unwrap();
    let people = json!({"version": 1, "owner": {"mine_only": []}, "people": {
        "u-friend": {"level": "edit"},
        "device:phone-out": {"level": "edit"},
        home: {"level": "read"},
    }});
    std::fs::write(w.home.linggen_home().join("people.json"), people.to_string()).unwrap();
}

/// The engine as a paired phone reaches it over the LAN.
struct Lan {
    base: String,
    client: reqwest::Client,
}

impl Lan {
    fn new(w: &World) -> Self {
        Self {
            base: format!("http://{}:{}", lan_address(), w.engine.port),
            client: reqwest::Client::new(),
        }
    }

    /// `method` on `path` as the phone holding `token`, with `body` when it
    /// is not null: the status and the JSON answer (`null` if none).
    async fn call(&self, token: &str, method: &str, path: &str, body: Value) -> (u16, Value) {
        let method = reqwest::Method::from_bytes(method.as_bytes()).unwrap();
        let mut req = self
            .client
            .request(method, format!("{}{path}", self.base))
            .header("x-linggen-device", token);
        if !body.is_null() {
            req = req.json(&body);
        }
        let resp = req.send().await.expect("LAN request");
        let status = resp.status().as_u16();
        let text = resp.text().await.unwrap_or_default();
        (status, serde_json::from_str(&text).unwrap_or(Value::Null))
    }

    /// Wait until the engine knows the phone holding `token`.
    async fn known(&self, token: &str) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while self.call(token, "GET", "/api/pair/me", Value::Null).await.0 != 200 {
            assert!(std::time::Instant::now() < deadline, "the phone is not known");
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
    }
}

/// An app that keeps its data per account (so its own rule lets another
/// account by), writes the activity verb `wrote`, serves `sync_dir`, and
/// stamps its quest `diary-q` from a phone's fact `diary-wrote` into the
/// quests of the account it runs for.
async fn install_diary(w: &World) {
    let music = w.home.linggen_home().join("diary-sync");
    std::fs::create_dir_all(&music).unwrap();
    std::fs::write(music.join("a.mp3"), b"aa").unwrap();
    let dir = w.home.linggen_home().join("skills/diary");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("stamp.sh"),
        "printf '{\"app\":\"diary\",\"quests\":[{\"id\":\"%s\",\"done_at\":\"%s\"}]}' \"$1\" \"$2\" > \"$LINGGEN_QUESTS_DIR/diary.json\"\n",
    )
    .unwrap();
    let front = format!(
        "data: per-account\nactivity-verbs: [wrote]\nsync:\n  dir: {}\n  items: [mp3]\nquests:\n  stamp: sh stamp.sh {{id}} {{at}}\n  facts:\n    diary-wrote: diary-q\n",
        music.display()
    );
    let read = action("Read", "read", true, "echo read");
    install_app_with(w, "diary", "Keeps a diary.", &front, &read).await;
}

fn refused(word: &str) -> Value {
    json!({"refused": word})
}

fn not_your_app() -> Value {
    json!({"error": "not_your_app", "app": "diary"})
}

fn sha(bytes: &[u8]) -> String {
    linggen_engine::util::hex(Sha256::digest(bytes))
}

/// One upload on the media channel, and the answer to it.
async fn upload(peer: &mut Peer, id: &str, bytes: &[u8]) -> Value {
    peer.send_media(json!({
        "type": "put_begin", "id": id, "local_id": format!("l-{id}"),
        "name": format!("{id}.jpg"), "size": bytes.len(), "sha256": sha(bytes),
    }));
    peer.send_media_bytes(bytes);
    peer.send_media(json!({"type": "put_end", "id": id}));
    let id = id.to_string();
    peer.message(move |msg| msg["id"] == json!(id)).await
}

/// A fact a phone tells on its channel: `kind` happened at `at`.
fn fact(kind: &str, at: &str) -> Value {
    json!({"type": "fact", "kind": kind, "at": at})
}

/// Every file under `dir`, by its path below `dir`, with its bytes.
fn files_under(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut out = BTreeMap::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&d) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if let Ok(bytes) = std::fs::read(&path) {
                out.insert(path.strip_prefix(dir).unwrap().to_path_buf(), bytes);
            }
        }
    }
    out
}

/// Whether any file under `dir` holds `marker`.
fn holds(dir: &Path, marker: &str) -> bool {
    files_under(dir)
        .values()
        .any(|b| String::from_utf8_lossy(b).contains(marker))
}

/// Wait until `ready` holds, reading `peer` meanwhile so its channel is driven.
async fn until(peer: &mut Peer, what: &str, ready: impl Fn() -> bool) {
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    while !ready() {
        assert!(std::time::Instant::now() < deadline, "{what}");
        peer.heard_within(Duration::from_millis(100), |_| false)
            .await;
    }
}

/// The home account's places of the engine's stores, as files a person's
/// data is kept in: its log's days, its quests, its facts, its sync ledger,
/// the probe topics, its Photos records and originals. What this Mac keeps
/// of its own beside them (perception's files, its own readings' topics) is
/// not a person's and is left out. The setup quests' file is checked on its
/// own: the setup tick writes it on its own clock.
fn home_places(w: &World) -> BTreeMap<PathBuf, Vec<u8>> {
    let root = w.home.linggen_home();
    let mut out = BTreeMap::new();
    for (dir, keep) in [
        (
            root.join("activity"),
            (|p: &Path| p.extension().is_some_and(|e| e == "jsonl")) as fn(&Path) -> bool,
        ),
        (root.join("quests"), |p: &Path| {
            p != Path::new("linggen.json")
        }),
        (root.join("facts"), |_: &Path| true),
        (root.join("sync"), |_: &Path| true),
        (root.join("topics/probe"), |_: &Path| true),
        (root.join("skills/apple-shifu/data/media"), |_: &Path| true),
        (w.home.home().join("Pictures/iPhone Backup"), |_: &Path| {
            true
        }),
    ] {
        for (path, bytes) in files_under(&dir) {
            if keep(&path) {
                out.insert(dir.join(path), bytes);
            }
        }
    }
    out
}

/// The writes of one phone into each store: an activity record, a kept
/// topic, its sync inventory, a photo uploaded and backed up, and a fact
/// that stamps its quest. Each answer is checked as it comes.
async fn write_each_store(lan: &Lan, (peer, token): (&mut Peer, &str), own: &str, at: &str) {
    let (status, answer) = lan
        .call(token, "POST", "/api/activity", wrote(&format!("{own}-ACT")))
        .await;
    assert_eq!(status, 200, "{own}'s activity: {answer}");
    let published = lan
        .call(
            token,
            "POST",
            "/api/topic/publish",
            publish(&format!("{own}-TOPIC"), "reading"),
        )
        .await;
    assert_eq!(published.0, 200);
    let have = json!({"files": [format!("{own}.mp3")]});
    assert_eq!(
        lan.call(token, "POST", "/api/skill-sync/diary/have", have)
            .await
            .0,
        200
    );
    let put = upload(peer, &format!("{}-photo", own.to_lowercase()), &photo(own)).await;
    assert_eq!(
        put["type"], "put_ok",
        "{own}'s upload, into its own place: {put}"
    );
    let (status, backed) = lan
        .call(token, "POST", "/api/media/backup", json!({}))
        .await;
    assert_eq!(
        (status, &backed["archived"]),
        (200, &json!(1)),
        "{own}'s backup: {backed}"
    );
    peer.send(fact("diary-wrote", at));
}

fn wrote(marker: &str) -> Value {
    json!({"app": "diary", "verb": "wrote", "object": marker})
}

fn publish(value: &str, op: &str) -> Value {
    json!({"topic": "probe", "op": op, "retain": true, "payload": {"v": value}})
}

fn photo(who: &str) -> Vec<u8> {
    format!("the bytes of {who}'s photo").into_bytes()
}

/// What each account reads back: its own activity, topic, sync devices and
/// items, quests and backup — and none of the other's. `ats`: the times of
/// the home phone's fact and the friend's.
async fn each_reads_its_own(lan: &Lan, ats: (&str, &str)) -> Vec<String> {
    let mut wrong = Vec::new();
    let none = Value::Null;
    for (token, own, other) in [
        (HOME_PHONE, "HOME", "FRIEND"),
        (FRIENDS_PHONE, "FRIEND", "HOME"),
    ] {
        let (status, log) = lan
            .call(token, "GET", "/api/activity?limit=50", none.clone())
            .await;
        let log = log.to_string();
        if status != 200
            || !log.contains(&format!("{own}-ACT"))
            || log.contains(&format!("{other}-ACT"))
        {
            wrong.push(format!("{own}'s activity: {status} {log}"));
        }
        let (status, read) = lan
            .call(
                token,
                "GET",
                "/api/topic/latest?topic=probe&op=reading",
                none.clone(),
            )
            .await;
        if (status, &read["payload"]) != (200, &json!({"v": format!("{own}-TOPIC")})) {
            wrong.push(format!("{own}'s topic: {status} {read}"));
        }
        let (status, devices) = lan
            .call(token, "GET", "/api/skill-sync/diary/devices", none.clone())
            .await;
        let rows = devices["devices"].as_array().cloned().unwrap_or_default();
        let ids: Vec<&str> = rows.iter().filter_map(|d| d["id"].as_str()).collect();
        let want = if own == "HOME" {
            "phone-home"
        } else {
            "phone-friend"
        };
        let files = rows.first().map(|d| d["files"].clone()).unwrap_or_default();
        if status != 200 || ids != vec![want] || files != json!([format!("{own}.mp3")]) {
            wrong.push(format!("{own}'s sync devices: {status} {devices}"));
        }
        let (status, items) = lan
            .call(token, "GET", "/api/skill-sync/diary/items", none.clone())
            .await;
        let listed = items["items"].as_array().map_or(0, Vec::len);
        let want = if own == "HOME" { 1 } else { 0 };
        if status != 200 || listed != want {
            wrong.push(format!(
                "{own}'s sync items, its own folder's: {status} {items}"
            ));
        }
        let (status, quests) = lan
            .call(token, "GET", "/api/quests/diary", none.clone())
            .await;
        let (mine, not_mine) = if own == "HOME" { ats } else { (ats.1, ats.0) };
        let quests = quests.to_string();
        if status != 200 || !quests.contains(mine) || quests.contains(not_mine) {
            wrong.push(format!("{own}'s quests: {status} {quests}"));
        }
        // A photo is verified only in the backup of the account that sent it.
        let ids = [
            format!("l-{}-photo", own.to_lowercase()),
            format!("l-{}-photo", other.to_lowercase()),
        ];
        let assets = json!({"assets": [
            one_file(&ids[0], &sha(&photo(own))),
            one_file(&ids[1], &sha(&photo(other))),
        ]});
        let (status, manifest) = lan.call(token, "POST", "/api/media/manifest", assets).await;
        if status != 200
            || manifest["verified"] != json!([ids[0]])
            || manifest["needed"] != json!([ids[1]])
        {
            wrong.push(format!("{own}'s backup: {status} {manifest}"));
        }
    }
    wrong
}

/// A photo of one file, as a phone declares it.
fn one_file(id: &str, sha: &str) -> Value {
    json!({"localId": id, "sha256": sha, "filename": "a.jpg",
        "parts": [{"role": "current", "sha256": sha, "byteSize": 1, "filename": "a.jpg"}]})
}

/// This Mac's own reading with a receiver view is taken from no other
/// account, however its name is written: neither kept nor heard.
async fn a_view_topic_is_this_macs_own(w: &World, lan: &Lan, home: &mut Peer) -> Vec<String> {
    let mut wrong = Vec::new();
    let mac_tools = "/api/topic/latest?topic=mac&op=tools";
    let before = w.api.call("GET", mac_tools).await;
    for (topic, op) in [("mac", "tools"), ("MAC", "TOOLS")] {
        let forged = json!({"topic": topic, "op": op, "retain": true, "payload": {"v": "FRIEND-TOOLS"}});
        let said = lan.call(FRIENDS_PHONE, "POST", "/api/topic/publish", forged).await;
        assert_eq!(said, (200, json!({"ok": true})), "answered as taken");
    }
    let forged = |msg: &Value| msg["data"]["payload"]["v"] == "FRIEND-TOOLS";
    if home.heard_within(Duration::from_secs(2), forged).await {
        wrong.push("the home account's peer heard another account's view topic".into());
    }
    let after = w.api.call("GET", mac_tools).await;
    if after != before || after.1.to_string().contains("FRIEND-TOOLS") {
        wrong.push(format!("this Mac's own reading was written by another account: {after:?}"));
    }
    wrong
}

/// A retained topic of one account is not replayed to the other's peer,
/// and a live publish reaches its own account's peers alone.
async fn topics_reach_their_own_account(
    lan: &Lan,
    home: &mut Peer,
    friend: &mut Peer,
) -> Vec<String> {
    let mut wrong = Vec::new();
    let only = publish("HOME-ONLY", "home-only");
    assert_eq!(
        lan.call(HOME_PHONE, "POST", "/api/topic/publish", only)
            .await
            .0,
        200
    );
    let url = "/api/topic/latest?topic=probe&op=home-only";
    friend
        .send(json!({"type": "http_request", "request_id": "replay", "method": "GET", "url": url}));
    let replay = friend.message(|msg| msg["request_id"] == "replay").await;
    if replay["data"]["status"] != 404 {
        wrong.push(format!(
            "the home account's topic was replayed to the friend: {replay}"
        ));
    }
    let live = |marker: &'static str| {
        move |msg: &Value| msg["kind"] == "device_topic" && msg["data"]["payload"]["v"] == marker
    };
    let said = lan
        .call(
            FRIENDS_PHONE,
            "POST",
            "/api/topic/publish",
            publish("FRIEND-LIVE", "live"),
        )
        .await;
    assert_eq!(said.0, 200);
    if !friend
        .heard_within(Duration::from_secs(5), live("FRIEND-LIVE"))
        .await
    {
        wrong.push("the friend's own peer did not hear its live topic".into());
    }
    if home
        .heard_within(Duration::from_secs(2), live("FRIEND-LIVE"))
        .await
    {
        wrong.push("the home account's peer heard the friend's live topic".into());
    }
    let said = lan
        .call(
            HOME_PHONE,
            "POST",
            "/api/topic/publish",
            publish("HOME-LIVE", "live"),
        )
        .await;
    assert_eq!(said.0, 200);
    if !home
        .heard_within(Duration::from_secs(5), live("HOME-LIVE"))
        .await
    {
        wrong.push("the home account's own peer did not hear its live topic".into());
    }
    if friend
        .heard_within(Duration::from_secs(2), live("HOME-LIVE"))
        .await
    {
        wrong.push("the friend's peer heard the home account's live topic".into());
    }
    wrong
}

/// A signed-out phone carries no account: refused at each door as before,
/// its topic dropped.
async fn a_signed_out_phone_is_refused(lan: &Lan, root: &Path) -> Vec<String> {
    let mut wrong = Vec::new();
    let none = Value::Null;
    let manifest = json!({"assets": []});
    for (method, path, body, refusal) in [
        (
            "GET",
            "/api/activity",
            none.clone(),
            refused("not-identified"),
        ),
        ("POST", "/api/activity", wrote("OUT-ACT"), not_your_app()),
        ("GET", "/api/quests/diary", none.clone(), not_your_app()),
        (
            "POST",
            "/api/media/manifest",
            manifest,
            refused("not-identified"),
        ),
        (
            "GET",
            "/api/media/pending-deletes",
            none.clone(),
            refused("not-identified"),
        ),
        (
            "GET",
            "/api/skill-sync/diary/items",
            none.clone(),
            not_your_app(),
        ),
        (
            "GET",
            "/api/skill-sync/diary/devices",
            none.clone(),
            not_your_app(),
        ),
    ] {
        let got = lan.call(SIGNED_OUT_PHONE, method, path, body).await;
        if got != (403, refusal.clone()) {
            wrong.push(format!("a signed-out phone at {method} {path}: {got:?}"));
        }
    }
    let dropped = lan
        .call(
            SIGNED_OUT_PHONE,
            "POST",
            "/api/topic/publish",
            publish("OUT-TOPIC", "reading"),
        )
        .await;
    let kept =
        holds(&root.join("topics"), "OUT-TOPIC") || holds(&root.join("accounts"), "OUT-TOPIC");
    if dropped != (200, json!({"ok": true})) || kept {
        wrong.push("a signed-out phone's topic was kept".into());
    }
    wrong
}

/// Each store, written by the home account's phone and then by another
/// account's: the friend's write lands under `accounts/u-friend/`, is read
/// back by the friend alone, and leaves every file of the home account's
/// byte for byte as it was; each reads none of the other's. A signed-out
/// phone is refused at each door as before.
#[tokio::test]
async fn each_account_keeps_its_own_part_of_every_store() {
    let setup = Setup {
        lan: true,
        env: vec![("LINGGEN_SITE_URL", "http://127.0.0.1:9".to_string())],
        ..Setup::default()
    };
    let w = World::start(setup).await;
    sign_in(&w, "u-home");
    install_diary(&w).await;
    pair_three_phones(&w, "u-home");
    let lan = Lan::new(&w);
    for token in [HOME_PHONE, FRIENDS_PHONE, SIGNED_OUT_PHONE] {
        lan.known(token).await;
    }
    let root = w.home.linggen_home();
    let theirs = root.join("accounts/u-friend");
    let now = chrono::Utc::now();
    let at = |hours: i64| {
        (now - chrono::Duration::hours(hours))
            .format("%Y-%m-%dT%H:%M:%SZ")
            .to_string()
    };
    let (home_at, friend_at) = (at(1), at(2));

    // The home account's phone writes into each store.
    let mut home = Peer::connect(&lan.base, Some(HOME_PHONE)).await;
    Box::pin(write_each_store(
        &lan,
        (&mut home, HOME_PHONE),
        "HOME",
        &home_at,
    ))
    .await;
    until(&mut home, "the home phone's fact stamped its quest", || {
        holds(&root.join("quests"), &home_at) && root.join("facts/phone-home.json").is_file()
    })
    .await;
    let before = home_places(&w);
    for marker in [
        "HOME-ACT",
        "HOME-TOPIC",
        "HOME.mp3",
        "home-photo",
        "HOME's photo",
        &home_at,
    ] {
        let kept = before
            .values()
            .any(|b| String::from_utf8_lossy(b).contains(marker));
        assert!(kept, "{marker} kept in the home account's places");
    }

    // Another account's phone writes into each store.
    let mut friend = Peer::connect(&lan.base, Some(FRIENDS_PHONE)).await;
    Box::pin(write_each_store(
        &lan,
        (&mut friend, FRIENDS_PHONE),
        "FRIEND",
        &friend_at,
    ))
    .await;
    until(
        &mut friend,
        "the friend's fact stamped its own quest",
        || {
            holds(&theirs.join("quests"), &friend_at)
                && theirs.join("facts/phone-friend.json").is_file()
        },
    )
    .await;

    // Each write of the friend's lies in its own place…
    let mut wrong = Vec::new();
    for (store, marker) in [
        ("activity", "FRIEND-ACT"),
        ("topics", "FRIEND-TOPIC"),
        ("sync", "FRIEND.mp3"),
        ("media", "friend-photo"),
        ("media/backup", "FRIEND's photo"),
        ("quests", friend_at.as_str()),
        ("facts", "diary-wrote"),
    ] {
        if !holds(&theirs.join(store), marker) {
            wrong.push(format!("{marker} is not in the friend's {store}"));
        }
    }
    // …and the home account's files are as they were, byte for byte.
    let after = home_places(&w);
    if after != before {
        let changed: Vec<_> = after
            .keys()
            .chain(before.keys())
            .filter(|p| after.get(*p) != before.get(*p))
            .collect();
        wrong.push(format!("the home account's files changed: {changed:?}"));
    }
    let setup_quests =
        std::fs::read_to_string(root.join("quests/linggen.json")).unwrap_or_default();
    if setup_quests.contains(&friend_at) {
        wrong.push("the friend's fact stamped the home account's setup quests".into());
    }
    wrong.extend(Box::pin(each_reads_its_own(&lan, (&home_at, &friend_at))).await);
    wrong.extend(Box::pin(a_view_topic_is_this_macs_own(&w, &lan, &mut home)).await);
    wrong.extend(Box::pin(topics_reach_their_own_account(&lan, &mut home, &mut friend)).await);
    wrong.extend(Box::pin(a_signed_out_phone_is_refused(&lan, &root)).await);
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// This Mac signed in to an account that is not its home: its own use of the
/// engine's stores is that account's own place, as another account's
/// phone's is, while the home account's own phone still reaches the home
/// account's; the home account signed in again reaches its own as before.
#[tokio::test]
async fn at_this_mac_the_engines_stores_follow_the_account_signed_in() {
    let setup = Setup {
        lan: true,
        env: vec![("LINGGEN_SITE_URL", "http://127.0.0.1:9".to_string())],
        ..Setup::default()
    };
    let w = World::start(setup).await;
    sign_in(&w, "u-home");
    install_diary(&w).await;
    pair_three_phones(&w, "u-home");
    // The home account, latched at its first use.
    assert_eq!(
        w.api
            .post_with_status("/api/activity", wrote("HOME-AT-MAC"))
            .await
            .0,
        200
    );

    sign_in(&w, "u-other");
    assert_eq!(
        w.api
            .post_with_status("/api/activity", wrote("OTHER-AT-MAC"))
            .await
            .0,
        200
    );
    let (status, log) = w.api.call("GET", "/api/activity?limit=50").await;
    let log = log.to_string();
    assert_eq!(status, 200);
    assert!(
        log.contains("OTHER-AT-MAC") && !log.contains("HOME-AT-MAC"),
        "{log}"
    );
    let root = w.home.linggen_home();
    assert!(holds(
        &root.join("accounts/u-other/activity"),
        "OTHER-AT-MAC"
    ));
    assert!(!holds(&root.join("activity"), "OTHER-AT-MAC"));
    let manifest = json!({"assets": []});
    assert_eq!(
        w.api
            .post_with_status("/api/media/manifest", manifest.clone())
            .await
            .0,
        200
    );
    // The home account's own phone is now that account's, not the owner's
    // (it stands at read), and still reaches the home account's stores.
    let lan = Lan::new(&w);
    lan.known(HOME_PHONE).await;
    let (status, read) = lan
        .call(HOME_PHONE, "GET", "/api/activity?limit=50", Value::Null)
        .await;
    let read = read.to_string();
    assert_eq!(
        status, 200,
        "the home account's own phone, whoever is signed in here: {read}"
    );
    assert!(
        read.contains("HOME-AT-MAC") && !read.contains("OTHER-AT-MAC"),
        "{read}"
    );

    sign_in(&w, "u-home");
    let (status, log) = w.api.call("GET", "/api/activity?limit=50").await;
    let log = log.to_string();
    assert_eq!(status, 200);
    assert!(
        log.contains("HOME-AT-MAC") && !log.contains("OTHER-AT-MAC"),
        "{log}"
    );
    assert_eq!(
        w.api
            .post_with_status("/api/media/manifest", manifest)
            .await
            .0,
        200
    );
}

/// A Mac that never signed in is its own home: its own use reaches the
/// stores; a signed-out phone paired to it carries no account and
/// reaches none of them.
#[tokio::test]
async fn a_mac_never_signed_in_is_home_and_a_signed_out_phone_is_not() {
    let setup = Setup {
        lan: true,
        env: vec![("LINGGEN_SITE_URL", "http://127.0.0.1:9".to_string())],
        ..Setup::default()
    };
    let w = World::start(setup).await;
    pair_three_phones(&w, "u-home");
    let manifest = json!({"assets": []});
    assert_eq!(w.api.call("GET", "/api/activity").await.0, 200);
    assert_eq!(w.api.post_with_status("/api/media/manifest", manifest.clone()).await.0, 200);
    let lan = Lan::new(&w);
    lan.known(SIGNED_OUT_PHONE).await;
    let got = lan.call(SIGNED_OUT_PHONE, "POST", "/api/media/manifest", manifest).await;
    assert_eq!(got, (403, refused("not-identified")));
    let got = lan.call(SIGNED_OUT_PHONE, "GET", "/api/activity", Value::Null).await;
    assert_eq!(got, (403, refused("not-identified")));
    assert!(
        !w.home.linggen_home().join("accounts/home.json").exists(),
        "a Mac signed out latches no home"
    );
    assert!(
        !w.home.linggen_home().join("accounts").exists(),
        "a Mac with one account keeps no other account's place"
    );
}
