//! All data follows the account (doc/product-spec.md design principle 9):
//! the engine's own stores that carry a person's data — the activity log,
//! quests, the Photos backup, skill sync, retained topics — are the home
//! account's alone. Only the home account's devices reach them; a paired
//! phone of another account is refused `other-account`, a signed-out phone
//! `not-identified` (or `not_your_app` at a door that names an app, which it
//! may not use), and a topic either publishes is dropped. Each phone is
//! raised to edit, so no refusal here is its level's.
//!
//! The phones reach this Mac over plain HTTP from the LAN, with their device
//! tokens, as `person_lan` does; the accounts are invented ids, and the site
//! is a closed port.

use crate::app_index::{action, install_app_with};
use crate::person_lan::lan_address;
use crate::support::{Setup, World};
use serde_json::{json, Value};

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
/// raised to edit.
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
/// account by), writes the activity verb `wrote` and serves `sync_dir`.
async fn install_diary(w: &World) {
    let music = w.home.linggen_home().join("diary-sync");
    std::fs::create_dir_all(&music).unwrap();
    std::fs::write(music.join("a.mp3"), b"aa").unwrap();
    let front = format!(
        "data: per-account\nactivity-verbs: [wrote]\nsync:\n  dir: {}\n  items: [mp3]\n",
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

/// Each door into the engine's own stores, asked by the home account's
/// phone, another account's phone and a signed-out phone, with the daily
/// session off and on: the account decides, not the setting.
#[tokio::test]
async fn a_phone_of_another_account_reaches_none_of_the_engines_stores() {
    for daily_session in [false, true] {
        three_phones_at_each_door(daily_session).await;
    }
}

async fn three_phones_at_each_door(daily_session: bool) {
    let setup = Setup {
        lan: true,
        daily_session: Some(daily_session),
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
    let none = Value::Null;
    let wrote = json!({"app": "diary", "verb": "wrote", "object": "a page"});
    let manifest = json!({"assets": []});
    // (method, path, body, the signed-out phone's refusal)
    let doors: Vec<(&str, &str, Value, Value)> = vec![
        ("GET", "/api/activity", none.clone(), refused("not-identified")),
        ("POST", "/api/activity", wrote, not_your_app()),
        ("GET", "/api/quests/diary", none.clone(), not_your_app()),
        ("POST", "/api/media/manifest", manifest, refused("not-identified")),
        ("GET", "/api/media/pending-deletes", none.clone(), refused("not-identified")),
        ("GET", "/api/skill-sync/diary/items", none.clone(), not_your_app()),
        ("GET", "/api/skill-sync/diary/devices", none.clone(), not_your_app()),
    ];
    for (method, path, body, signed_out) in doors {
        let (status, answer) = lan.call(HOME_PHONE, method, path, body.clone()).await;
        assert_eq!(status, 200, "the home account's phone: {method} {path}: {answer}");
        let friend = lan.call(FRIENDS_PHONE, method, path, body.clone()).await;
        assert_eq!(friend, (403, refused("other-account")), "another account: {method} {path}");
        let out = lan.call(SIGNED_OUT_PHONE, method, path, body).await;
        assert_eq!(out, (403, signed_out), "a signed-out phone: {method} {path}");
    }

    // The sync ledger lists only the home account's devices.
    let (_, listed) = lan.call(HOME_PHONE, "GET", "/api/skill-sync/diary/devices", none.clone()).await;
    let ids: Vec<&str> = listed["devices"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|d| d["id"].as_str())
        .collect();
    assert_eq!(ids, vec!["phone-home"], "{listed}");

    // A topic: the home phone's reading is kept and read back; another
    // account's is dropped and the home reading stays; neither the other
    // account nor a signed-out phone reads it.
    let publish = |value: &str| json!({"topic": "probe", "op": "reading", "retain": true, "payload": {"v": value}});
    let latest = "/api/topic/latest?topic=probe&op=reading";
    assert_eq!(lan.call(HOME_PHONE, "POST", "/api/topic/publish", publish("home")).await.0, 200);
    let (status, dropped) = lan.call(FRIENDS_PHONE, "POST", "/api/topic/publish", publish("friend")).await;
    assert_eq!((status, dropped), (200, json!({"ok": true})), "answered ok, and dropped");
    let (status, read) = lan.call(HOME_PHONE, "GET", latest, none.clone()).await;
    assert_eq!((status, &read["payload"]), (200, &json!({"v": "home"})), "{read}");
    assert_eq!(lan.call(FRIENDS_PHONE, "GET", latest, none.clone()).await.0, 404);
    assert_eq!(lan.call(SIGNED_OUT_PHONE, "GET", latest, none.clone()).await.0, 404);
    // This Mac's own page, signed in to the home account, reads it too.
    let (status, read) = w.api.call("GET", latest).await;
    assert_eq!((status, &read["payload"]), (200, &json!({"v": "home"})), "{read}");
}

/// This Mac signed in to an account that is not its home: its own use of the
/// engine's stores is refused `other-account`, as another account's phone's
/// is, while the home account's own phone still reaches them; the home
/// account signed in again reaches them all.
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
    assert_eq!(w.api.call("GET", "/api/activity").await.0, 200);
    let manifest = json!({"assets": []});

    sign_in(&w, "u-other");
    assert_eq!(w.api.call("GET", "/api/activity").await, (403, refused("other-account")));
    let backup = w.api.post_with_status("/api/media/manifest", manifest.clone()).await;
    assert_eq!(backup, (403, refused("other-account")));
    assert_eq!(w.api.call("GET", "/api/quests/diary").await, (403, refused("other-account")));
    // The home account's own phone is now that account's, not the owner's
    // (it stands at read), and still reaches the home account's stores.
    let lan = Lan::new(&w);
    lan.known(HOME_PHONE).await;
    let (status, read) = lan.call(HOME_PHONE, "GET", "/api/activity", Value::Null).await;
    assert_eq!(status, 200, "the home account's own phone, whoever is signed in here: {read}");

    sign_in(&w, "u-home");
    assert_eq!(w.api.call("GET", "/api/activity").await.0, 200);
    assert_eq!(w.api.post_with_status("/api/media/manifest", manifest).await.0, 200);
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
}
