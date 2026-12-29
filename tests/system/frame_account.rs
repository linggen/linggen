//! A device's request is judged as its own account (doc/product-spec.md
//! design principle 9; doc/webrtc-spec.md § Contract number): a frame a
//! paired phone sends on the channel may name the account it is signed in
//! to (`account`, contract 2). Naming another account than the one this Mac
//! vouched for on its device row, it is refused `other-account` and nothing
//! of it runs or is written; naming its own, or none (a phone at contract
//! 1), it runs as before. The media channel's `put_begin` and `get` are
//! judged the same way.
//!
//! When the account this Mac is signed in to changes, the phones connected to
//! it are greeted again, before anything is answered them as the new account's.
//!
//! The phones reach this Mac from the LAN with their device tokens; the
//! accounts are invented ids.

use std::path::Path;
use std::time::Duration;

use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::person_lan::lan_address;
use crate::support::peer::Peer;
use crate::support::{Setup, World};

pub(crate) const HOME_PHONE: &str = "tok-e3-home-phone";
pub(crate) const FRIENDS_PHONE: &str = "tok-e3-friend-phone";

/// This Mac signed in to `u-owner`, with two phones vouched for by the
/// relay: its own account's, and `u-friend`'s, raised to edit.
async fn world() -> World {
    world_with(json!({"u-friend": {"level": "edit"}})).await
}

/// [`world`], with these people set.
pub(crate) async fn world_with(people: Value) -> World {
    World::start_with_home(
        Setup {
            lan: true,
            ..Setup::default()
        },
        |home| {
            let root = home.linggen_home();
            let phone = |id: &str, token: &str, account: &str| {
                json!({
                    "id": id, "name": id, "secret": token, "created_at": 0,
                    "kind": "phone", "contract": 2,
                    "account": {"id": account, "name": account},
                    "verified_account": account,
                })
            };
            let rows = json!([
                phone("phone-home", HOME_PHONE, "u-owner"),
                phone("phone-friend", FRIENDS_PHONE, "u-friend"),
            ]);
            std::fs::write(root.join("paired-devices.json"), rows.to_string()).unwrap();
            let people = json!({"version": 1, "owner": {"mine_only": []}, "people": people});
            std::fs::write(root.join("people.json"), people.to_string()).unwrap();
            std::fs::write(
                root.join("account.toml"),
                "api_token = ''\nuser_id = 'u-owner'\n",
            )
            .unwrap();
        },
    )
    .await
}

pub(crate) async fn phone(w: &World, token: &str) -> Peer {
    let base = format!("http://{}:{}", lan_address(), w.engine.port);
    Peer::connect(&base, Some(token)).await
}

/// `frame` sent on the control channel with `account` beside it (none when
/// `None`), and the answer to its `request_id`.
async fn ask(peer: &mut Peer, mut frame: Value, account: Option<&str>) -> Value {
    if let Some(account) = account {
        frame["account"] = json!(account);
    }
    let rid = frame["request_id"].clone();
    peer.send(frame);
    peer.message(|msg| msg["request_id"] == rid).await
}

fn new_session(rid: &str, title: &str) -> Value {
    json!({"type": "http_request", "request_id": rid, "method": "POST", "url": "/api/sessions", "body": {"title": title}})
}

/// The friend's phone, vouched for as `u-friend`: a request naming this
/// Mac's own account is refused `other-account` and makes no session; its
/// own account, or none, makes one as before. A chat naming another account
/// is refused the same way, before any turn. Once the phone says it is
/// signed in to an account not vouched for, its old account is refused at
/// once.
#[tokio::test]
async fn a_request_naming_another_account_is_refused_and_nothing_runs() {
    let w = world().await;
    let mut friend = phone(&w, FRIENDS_PHONE).await;
    let mut wrong = Vec::new();

    let other = ask(
        &mut friend,
        new_session("r-other", "E3-OTHER"),
        Some("u-owner"),
    )
    .await;
    let refused = json!({"refused": "other-account"}).to_string();
    if other["data"]["status"] != 403 || other["data"]["body"] != json!(refused) {
        wrong.push(format!("another account's request: {other}"));
    }
    let own = ask(
        &mut friend,
        new_session("r-own", "E3-OWN"),
        Some("u-friend"),
    )
    .await;
    if own["data"]["status"] != 200 {
        wrong.push(format!("its own account's request: {own}"));
    }
    let none = ask(&mut friend, new_session("r-none", "E3-NONE"), None).await;
    if none["data"]["status"] != 200 {
        wrong.push(format!("a request naming no account: {none}"));
    }
    let chat = json!({"type": "chat", "request_id": "r-chat", "message": "E3-CHAT", "project_root": w.work()});
    let chat = ask(&mut friend, chat, Some("u-owner")).await;
    if chat != json!({"request_id": "r-chat", "refused": "other-account"}) {
        wrong.push(format!("a chat naming another account: {chat}"));
    }

    // The phone now says it is signed in to another account, which no relay
    // has vouched for: at once, a request naming its old account is not one
    // this Mac vouches for any more.
    friend.send(json!({"type": "identify", "device_token": FRIENDS_PHONE, "account": {"id": "u-pal"}, "contract": 2}));
    let stale = ask(
        &mut friend,
        new_session("r-stale", "E3-STALE"),
        Some("u-friend"),
    )
    .await;
    let not_identified = json!({"refused": "not-identified"}).to_string();
    if stale["data"]["status"] != 403 || stale["data"]["body"] != json!(not_identified) {
        wrong.push(format!(
            "a request naming the account it no longer has: {stale}"
        ));
    }

    let root = w.home.linggen_home();
    for (title, kept) in [
        ("E3-OTHER", false),
        ("E3-OWN", true),
        ("E3-NONE", true),
        ("E3-CHAT", false),
        ("E3-STALE", false),
    ] {
        if holds(&root, title) != kept {
            wrong.push(format!("{title} kept: {}", !kept));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The home phone, vouched for as this Mac's own account: a frame that asks
/// nothing back (a topic it keeps) naming another account is answered
/// `refused` and keeps nothing; naming its own, it keeps it as before.
#[tokio::test]
async fn a_frame_naming_another_account_keeps_nothing() {
    let w = world().await;
    let mut home = phone(&w, HOME_PHONE).await;
    let latest = "/api/topic/latest?topic=e3&op=state";
    let publish = |marker: &str, account: &str| json!({"type": "topic_publish", "topic": "e3", "op": "state", "retain": true, "payload": {"m": marker}, "account": account});
    home.send(publish("E3-OTHER", "u-friend"));
    let refused = home.message(|msg| msg["type"] == "refused").await;
    assert_eq!(
        refused,
        json!({"type": "refused", "frame": "topic_publish", "refused": "other-account"})
    );
    assert_eq!(
        w.api.call("GET", latest).await.0,
        404,
        "another account's topic was kept"
    );

    home.send(publish("E3-OWN", "u-owner"));
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    let kept = loop {
        let (status, body) = w.api.call("GET", latest).await;
        if status == 200 || std::time::Instant::now() > deadline {
            break body;
        }
        // The peer is driven only while it is read: read it a while.
        home.heard_within(Duration::from_millis(50), |_| false)
            .await;
    };
    assert_eq!(kept["payload"], json!({"m": "E3-OWN"}), "{kept}");
}

/// This Mac signs in to `id`, as its page or another process writes it.
pub(crate) fn sign_in(w: &World, id: &str) {
    let toml = format!("api_token = ''\nuser_id = '{id}'\n");
    std::fs::write(w.home.linggen_home().join("account.toml"), toml).unwrap();
}

pub(crate) fn identify(token: &str, account: &str, contract: u32) -> Value {
    json!({"type": "identify", "device_token": token, "account": {"id": account}, "contract": contract})
}

/// A connected phone is told when this Mac signs in to another account, and
/// again when it signs in to the phone's own: at once, before any answer
/// given it as the other's, and once each. A phone whose own standing did not
/// change, or that has not said who it is, hears nothing.
#[tokio::test]
async fn a_connected_phone_is_greeted_again_when_this_macs_account_changes() {
    let w = world().await;
    let greeting = |level: &'static str, again: bool| {
        move |msg: &Value| {
            msg["kind"] == "user_info"
                && msg["data"]["user"]["level"] == level
                && (msg["data"]["again"] == json!(true)) == again
        }
    };
    let mut home = phone(&w, HOME_PHONE).await;
    home.send(identify(HOME_PHONE, "u-owner", 3));
    home.message(greeting("admin", false)).await;
    let mut friend = phone(&w, FRIENDS_PHONE).await;
    friend.send(identify(FRIENDS_PHONE, "u-friend", 3));
    friend.message(greeting("edit", false)).await;

    sign_in(&w, "u-third");
    // The next answer is asked for straight away: the greeting is before it.
    home.send(json!({"type": "http_request", "request_id": "r-1", "method": "GET", "url": "/api/health", "account": "u-owner"}));
    let first = home
        .message(|msg| msg["kind"] == "user_info" || msg["request_id"] == "r-1")
        .await;
    assert_eq!(first["data"]["again"], json!(true), "the greeting first: {first}");
    assert_eq!(first["data"]["user"]["level"], "chat");
    assert_ne!(first["data"]["user"]["user_id"], "u-third", "never whose Mac it is");
    home.message(|msg| msg["request_id"] == "r-1").await;
    let again = home.heard_within(Duration::from_secs(5), |msg| msg["kind"] == "user_info").await;
    assert!(!again, "told once");
    assert!(
        !friend.heard_within(Duration::from_millis(500), |msg| msg["data"]["again"] == json!(true)).await,
        "the friend stands as before"
    );

    sign_in(&w, "u-owner");
    let back = home.message(greeting("admin", true)).await;
    assert_eq!(back["data"]["user"]["user_id"], "u-owner", "{back}");
}

/// A phone from before contract 3 counts its greetings, so it is let go
/// instead, and learns the same as it connects again: nothing is answered it
/// on the old channel.
#[tokio::test]
async fn an_older_phone_is_let_go_when_it_is_another_person_here() {
    let w = world().await;
    let mut home = phone(&w, HOME_PHONE).await;
    home.send(identify(HOME_PHONE, "u-owner", 2));
    let owner = |msg: &Value| msg["kind"] == "user_info" && msg["data"]["user"]["level"] == "admin";
    home.message(owner).await;
    home.heard_within(Duration::from_millis(300), |_| false).await;

    sign_in(&w, "u-third");
    home.send(json!({"type": "http_request", "request_id": "r-1", "method": "GET", "url": "/api/health"}));
    let heard = home
        .heard_within(Duration::from_secs(5), |msg| msg["kind"] == "user_info" || msg["request_id"] == "r-1")
        .await;
    assert!(!heard, "neither a greeting it did not ask for nor an answer");

    let mut home = phone(&w, HOME_PHONE).await;
    home.send(identify(HOME_PHONE, "u-owner", 2));
    home.message(|msg| msg["kind"] == "user_info" && msg["data"]["user"]["level"] == "chat")
        .await;
}

fn sha(bytes: &[u8]) -> String {
    linggen_engine::util::hex(Sha256::digest(bytes))
}

fn put_begin(id: &str, bytes: &[u8], account: Option<&str>) -> Value {
    let mut frame = json!({
        "type": "put_begin", "id": id, "local_id": format!("l-{id}"),
        "name": format!("{id}.jpg"), "size": bytes.len(), "sha256": sha(bytes),
    });
    if let Some(account) = account {
        frame["account"] = json!(account);
    }
    frame
}

/// One upload on the media channel, and the answer to it.
async fn upload(peer: &mut Peer, id: &str, account: Option<&str>) -> Value {
    let bytes = format!("bytes of {id}").into_bytes();
    peer.send_media(put_begin(id, &bytes, account));
    peer.send_media_bytes(&bytes);
    peer.send_media(json!({"type": "put_end", "id": id}));
    let id = id.to_string();
    peer.message(move |msg| msg["id"] == json!(id)).await
}

/// Whether any file under `dir` (its logs aside) is named with `marker` or
/// holds it: a session kept, an upload staged or in its ledger.
fn holds(dir: &Path, marker: &str) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    entries.flatten().any(|entry| {
        let path = entry.path();
        if path.is_dir() {
            return path.file_name().is_some_and(|n| n != "logs") && holds(&path, marker);
        }
        let small = entry.metadata().is_ok_and(|m| m.len() < 4 << 20);
        path.to_string_lossy().contains(marker)
            || (small
                && std::fs::read(&path).is_ok_and(|b| String::from_utf8_lossy(&b).contains(marker)))
    })
}

/// The media channel's opening message is judged the same way: a
/// `put_begin` naming another account is answered `put_err` refused, and its
/// bytes and `put_end` write nothing; its own account, or none, uploads as
/// before. A `get` naming another account is refused; its own is fetched.
#[tokio::test]
async fn the_media_channels_begin_is_judged_as_its_own_account() {
    let w = world().await;
    let mut home = phone(&w, HOME_PHONE).await;
    let mut wrong = Vec::new();

    let other = home_put(&mut home, "e3-other", Some("u-friend")).await;
    if other
        != json!({"type": "put_err", "id": "e3-other", "error": "other-account", "refused": "other-account"})
    {
        wrong.push(format!("another account's upload: {other}"));
    }
    let own = upload(&mut home, "e3-own", Some("u-owner")).await;
    if own["type"] != "put_ok" {
        wrong.push(format!("its own account's upload: {own}"));
    }
    let none = upload(&mut home, "e3-none", None).await;
    if none["type"] != "put_ok" {
        wrong.push(format!("an upload naming no account: {none}"));
    }
    let root = w.home.linggen_home();
    if holds(&root, "e3-other") {
        wrong.push("another account's upload was written".into());
    }
    if !holds(&root, "e3-own") {
        wrong.push("its own upload was not found where uploads land".into());
    }

    let get = |id: &str, account: &str| json!({"type": "get", "id": id, "url": "/api/health", "account": account});
    home.send_media(get("g-other", "u-friend"));
    let refused = home.message(|msg| msg["id"] == "g-other").await;
    if refused
        != json!({"type": "get_err", "id": "g-other", "error": "other-account", "refused": "other-account"})
    {
        wrong.push(format!("another account's get: {refused}"));
    }
    home.send_media(get("g-own", "u-owner"));
    let begun = home.message(|msg| msg["id"] == "g-own").await;
    if begun["type"] != "get_begin" || begun["status"] != 200 {
        wrong.push(format!("its own account's get: {begun}"));
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// An upload refused at its `put_begin`: the refusal, and no other answer
/// to its bytes and its `put_end`.
async fn home_put(peer: &mut Peer, id: &str, account: Option<&str>) -> Value {
    let refused = upload(peer, id, account).await;
    let id = id.to_string();
    let more = peer
        .heard_within(Duration::from_millis(500), move |msg| {
            msg["id"] == json!(id)
        })
        .await;
    assert!(!more, "a refused upload was answered again");
    refused
}

/// A file asked for on the media channel is asked as the phone that asks: the
/// Mac's own account's phone downloads what the app keeps for it, and another
/// account's is given nothing of the owner's.
#[tokio::test]
async fn a_download_is_the_asking_phones() {
    let w = Box::pin(world()).await;
    let folder = w.home.home().join("Music/Tapes");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("One.mp3"), "one").unwrap();
    crate::app_index::install_app_with(
        &w,
        "tapes",
        "Plays tapes.",
        &format!("data: per-account\nsync:\n  dir: {}\n  items: [mp3]\n", folder.display()),
        &crate::app_index::action("Read", "read", true, "echo read"),
    )
    .await;
    let url = "/api/skill-sync/tapes/file?name=One.mp3";
    let mut got = Vec::new();
    for (token, account, level) in [(HOME_PHONE, "u-owner", "admin"), (FRIENDS_PHONE, "u-friend", "edit")] {
        let mut peer = Box::pin(phone(&w, token)).await;
        peer.send(json!({"type": "identify", "device_token": token, "account": {"id": account}, "contract": 2}));
        Box::pin(peer.message(|m| m["kind"] == "user_info" && m["data"]["user"]["level"] == level)).await;
        peer.send_media(json!({"type": "get", "id": url, "url": url}));
        let begun = Box::pin(peer.message(|m| m["id"] == json!(url))).await;
        got.push(json!([begun["status"], begun["size"]]));
    }
    assert_eq!(got[0], json!([200, 3]), "the owner's own phone");
    assert_ne!(got[1], json!([200, 3]), "another account's");
}
