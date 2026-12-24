//! What this Mac's owner shares of an app's sync folder with the household
//! (doc/product-spec.md design principle 9, its one exception): off until the
//! owner turns it on at this Mac; on, another account whose group has the app
//! reads and downloads it, and changes nothing; taken back, nothing.
//!
//! The app is made up and installed by the test under the name the Guest group
//! is given (`dj`), its songs are a few letters; the accounts are invented ids.

use std::time::Duration;

use serde_json::{json, Value};

use crate::app_index::{action, install_app_with};
use crate::frame_account::{identify, phone, sign_in, world_with, FRIENDS_PHONE, HOME_PHONE};
use crate::support::peer::Peer;
use crate::support::World;

const LISTS: &str = "    lists: { file: library.json, key: playlists, items: files }\n";

/// The owner's library: two songs, one with its words, a file that is
/// neither, and a list of the two.
async fn install(w: &World) -> std::path::PathBuf {
    let folder = w.home.home().join("Music/Tapes");
    std::fs::create_dir_all(&folder).unwrap();
    for (name, body) in [
        ("A - One.mp3", "one"),
        ("A - One.lrc", "words"),
        ("B - Two.mp3", "two!"),
        ("diary.txt", "mine"),
    ] {
        std::fs::write(folder.join(name), body).unwrap();
    }
    let front = format!(
        "data: per-account\nsync:\n  dir: {}\n  items: [mp3]\n  companions:\n    - {{ name: lrc, exts: [lrc] }}\n  share:\n{LISTS}",
        folder.display()
    );
    install_app_with(
        w,
        "dj",
        "Plays tapes.",
        &front,
        &action("Read", "read", true, "echo read"),
    )
    .await;
    install_app_with(
        w,
        "ledger",
        "Keeps accounts.",
        "data: per-account\n",
        &action("Read", "read", true, "echo read"),
    )
    .await;
    let library = json!({
        "tracks": [{"file": "A - One.mp3", "plays": 9}],
        "playlists": [{"name": "Morning", "files": ["B - Two.mp3", "A - One.mp3"]}],
    });
    std::fs::write(
        w.home.linggen_home().join("skills/dj/library.json"),
        library.to_string(),
    )
    .unwrap();
    folder
}

async fn friend(w: &World) -> Peer {
    let mut friend = Box::pin(phone(w, FRIENDS_PHONE)).await;
    friend.send(identify(FRIENDS_PHONE, "u-friend", 3));
    Box::pin(friend.message(|m| m["kind"] == "user_info" && m["data"]["user"]["level"] == "chat"))
        .await;
    friend
}

/// A GET on the phone's channel: its status and its body, parsed.
///
/// Boxed: each wait holds a connection's buffers, and a test asks many times.
async fn get(peer: &mut Peer, url: &str) -> (u64, Value) {
    let rid = format!("r-{url}");
    peer.send(json!({"type": "http_request", "request_id": rid, "method": "GET", "url": url}));
    let answer = Box::pin(peer.message(|m| m["request_id"] == json!(rid))).await;
    let body = answer["data"]["body"].as_str().unwrap_or_default();
    (
        answer["data"]["status"].as_u64().unwrap_or(0),
        serde_json::from_str(body).unwrap_or(json!(body)),
    )
}

/// A file asked for on the media channel: the size it is given at, or the no.
async fn download(peer: &mut Peer, url: &str) -> Value {
    peer.send_media(json!({"type": "get", "id": url, "url": url}));
    let begun = Box::pin(peer.message(|m| m["id"] == json!(url))).await;
    json!([begun["status"], begun["size"]])
}

async fn switch(w: &World, on: bool) {
    assert_eq!(
        w.api
            .put_json("/api/skill-share/dj", json!({"on": on}))
            .await,
        (200, json!({"on": on}))
    );
}

const ITEMS: &str = "/api/skill-share/dj/items";
const SONG: &str = "/api/skill-share/dj/file?name=A%20-%20One.mp3";

#[tokio::test]
async fn the_owners_folder_is_read_by_another_account_only_while_it_is_shared() {
    let w = Box::pin(world_with(json!({}))).await;
    let folder = Box::pin(install(&w)).await;
    let mut friend = Box::pin(friend(&w)).await;
    let off = (403, json!({"error": "not_shared", "app": "dj"}));

    // Off until the owner turns it on.
    assert_eq!(
        w.api.get("/api/skill-share/dj").await,
        json!({"on": false, "at_this_mac": true})
    );
    assert_eq!(get(&mut friend, ITEMS).await, off);
    assert_eq!(get(&mut friend, SONG).await, off);

    // On: the phone in reach is told, and sees the songs and the lists alone.
    Box::pin(switch(&w, true)).await;
    Box::pin(friend.message(|m| {
        m["data"]["again"] == json!(true) && m["data"]["user"]["shares"] == json!(["dj"])
    }))
    .await;
    let (status, shown) = get(&mut friend, ITEMS).await;
    assert_eq!(status, 200, "{shown}");
    assert_eq!(
        shown,
        json!({
            "items": [
                {"name": "A - One.mp3", "size": 3, "lrc": "A - One.lrc", "lrc_size": 5},
                {"name": "B - Two.mp3", "size": 4, "lrc": null},
            ],
            "lists": [{"name": "Morning", "items": ["B - Two.mp3", "A - One.mp3"]}],
        })
    );
    assert_eq!(download(&mut friend, SONG).await, json!([200, 3]));
    assert_eq!(
        get(&mut friend, "/api/skill-share/dj/file?name=A%20-%20One.lrc").await,
        (200, json!("words"))
    );
    for beside in ["diary.txt", "library.json", "..%2Flibrary.json", ".."] {
        let (status, body) = get(
            &mut friend,
            &format!("/api/skill-share/dj/file?name={beside}"),
        )
        .await;
        assert_ne!(status, 200, "{beside}: {body}");
    }

    // Read only, and the owner's own doors are still the owner's.
    let song = folder.join("A - One.mp3");
    for url in ["/api/skill-sync/dj/items", "/api/skill-share/dj"] {
        assert_eq!(get(&mut friend, url).await.0, 403, "{url}");
    }
    friend.send(json!({"type": "http_request", "request_id": "put", "method": "PUT", "url": "/api/skill-share/dj", "body": {"on": false}}));
    assert_eq!(
        Box::pin(friend.message(|m| m["request_id"] == "put")).await["data"]["status"],
        403
    );
    assert_eq!(std::fs::read_to_string(song).unwrap(), "one");
    assert_eq!(
        std::fs::read_dir(&folder).unwrap().count(),
        4,
        "the owner's folder is as it was"
    );
    assert_eq!(
        get(&mut friend, "/api/skill-share/ledger/items").await.0,
        403,
        "an app off their list"
    );

    // The owner's own phone moves no switch: that is done at this Mac.
    let mut home = Box::pin(phone(&w, HOME_PHONE)).await;
    home.send(json!({"type": "http_request", "request_id": "put", "method": "PUT", "url": "/api/skill-share/dj", "body": {"on": false}}));
    assert_eq!(
        Box::pin(home.message(|m| m["request_id"] == "put")).await["data"]["status"],
        403
    );

    // Taken back: at once.
    Box::pin(switch(&w, false)).await;
    assert_eq!(get(&mut friend, ITEMS).await, off);
    assert_ne!(download(&mut friend, SONG).await, json!([200, 3]));
}

/// A group without the app sees nothing of the share, and is told it is the
/// app it lacks; a share is the account's that opened it, so this Mac signed
/// in to another shares nothing.
#[tokio::test]
async fn a_group_without_the_app_and_another_account_at_this_mac_share_nothing() {
    let w = Box::pin(world_with(
        json!({"u-friend": {"level": "chat", "apps": ["ledger"]}}),
    ))
    .await;
    Box::pin(install(&w)).await;
    Box::pin(switch(&w, true)).await;
    let mut friend = Box::pin(friend(&w)).await;
    assert_eq!(
        get(&mut friend, ITEMS).await,
        (403, json!({"error": "not_your_app", "app": "dj"}))
    );
    assert_ne!(download(&mut friend, SONG).await, json!([200, 3]));
    assert!(
        !Box::pin(friend.heard_within(Duration::from_millis(200), |m| {
            m["data"]["user"]["shares"].is_array()
        }))
        .await
    );

    let (status, _) = w
        .api
        .put_json("/api/people/u-friend", json!({"apps": ["dj"]}))
        .await;
    assert_eq!(status, 200);
    assert_eq!(get(&mut friend, ITEMS).await.0, 200, "given the app");

    sign_in(&w, "u-third");
    assert_eq!(
        get(&mut friend, ITEMS).await,
        (403, json!({"error": "not_shared", "app": "dj"}))
    );
    assert_eq!(
        w.api.get("/api/skill-share/dj").await["on"],
        false,
        "another account's own switch"
    );
}

/// A file asked for on the media channel is asked as the phone that asks:
/// the Mac's own account's phone downloads its songs by the sync's door, and
/// another account's is given nothing of the owner's there.
#[tokio::test]
async fn a_download_is_the_asking_phones() {
    let w = Box::pin(world_with(json!({}))).await;
    Box::pin(install(&w)).await;
    let url = "/api/skill-sync/dj/file?name=A%20-%20One.mp3";
    let mut home = Box::pin(phone(&w, HOME_PHONE)).await;
    home.send(identify(HOME_PHONE, "u-owner", 3));
    Box::pin(home.message(|m| m["kind"] == "user_info" && m["data"]["user"]["level"] == "admin"))
        .await;
    assert_eq!(download(&mut home, url).await, json!([200, 3]));
    let mut friend = Box::pin(friend(&w)).await;
    assert_ne!(download(&mut friend, url).await[0], 200);
}

/// A download that breaks off goes on from where it stopped: the phone names
/// the bytes it holds and the file they are of. Given up, it ends well before
/// the file does; of a file changed since, or asked by a phone that names no
/// file (one from before), the whole is sent.
#[tokio::test]
async fn a_download_goes_on_from_where_it_stopped() {
    let w = Box::pin(world_with(json!({}))).await;
    let folder = Box::pin(install(&w)).await;
    let song: Vec<u8> = (0..12_000_000u32).map(|i| (i % 251) as u8).collect();
    std::fs::write(folder.join("C - Long.mp3"), &song).unwrap();
    let url = "/api/skill-sync/dj/file?name=C%20-%20Long.mp3";
    let mut home = Box::pin(phone(&w, HOME_PHONE)).await;
    home.send(identify(HOME_PHONE, "u-owner", 3));
    Box::pin(home.message(|m| m["kind"] == "user_info" && m["data"]["user"]["level"] == "admin"))
        .await;

    let ask = json!({"type": "get", "id": "g1", "url": url});
    let (begin, held, end) = Box::pin(home.media_file(ask, Some(300_000))).await;
    assert_eq!(
        (&begin["status"], &begin["size"]),
        (&json!(200), &json!(song.len()))
    );
    assert_eq!(end["type"], "get_err", "{end}");
    assert!(
        held.len() < 6_000_000,
        "{} bytes after it was given up",
        held.len()
    );
    let tag = begin["tag"].clone();

    let ask = json!({"type": "get", "id": "g2", "url": url, "from": held.len(), "tag": tag});
    let (begin, rest, end) = Box::pin(home.media_file(ask, None)).await;
    assert_eq!(
        (&begin["from"], &begin["tag"]),
        (&json!(held.len()), &tag),
        "{begin}"
    );
    assert_eq!(end["type"], "get_end");
    assert!([held, rest].concat() == song, "the two parts are the song");

    let changed: Vec<u8> = song.iter().rev().copied().collect();
    std::fs::write(folder.join("C - Long.mp3"), &changed).unwrap();
    for ask in [
        json!({"type": "get", "id": "g3", "url": url, "from": 300_000, "tag": tag}),
        json!({"type": "get", "id": "g4", "url": url, "from": 300_000}),
    ] {
        let (begin, whole, _) = Box::pin(home.media_file(ask, None)).await;
        assert!(begin["from"].is_null(), "{begin}");
        assert!(whole == changed, "the whole of it as it is now");
    }
}

/// An app that does not say it can be shared has no switch.
#[tokio::test]
async fn only_an_app_that_declares_it_can_be_shared() {
    let w = Box::pin(world_with(json!({}))).await;
    Box::pin(install(&w)).await;
    for app in ["ledger", "nothere"] {
        let url = format!("/api/skill-share/{app}");
        assert_eq!(
            w.api.put_json(&url, json!({"on": true})).await.0,
            404,
            "{app}"
        );
    }
}
