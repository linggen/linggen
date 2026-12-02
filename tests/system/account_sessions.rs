//! A chat at this Mac is its account's (doc/product-spec.md design principle
//! 9; doc/session.md § Whose a session is): a session made here belongs to
//! the account this Mac was signed in to when it was made, and sessions kept
//! from before belong to the home account. After a switch of account, the
//! other account's chats are not listed, not found as the day, and not
//! opened; switching back finds them as they were. A phone's own sessions
//! are its person's in every state.
//!
//! This Mac's own use reaches the engine over loopback and over its page's
//! channel; the phone over the LAN with its device token. The accounts are
//! invented ids.

use crate::app_index::{action, install_app_with};
use crate::person_lan::lan_address;
use crate::support::peer::Peer;
use crate::support::{Setup, World};
use serde_json::{json, Value};

const HOME: &str = "u-home";
const OTHER: &str = "u-other";
const FRIENDS_PHONE: &str = "tok-friend-phone";

fn sign_in(w: &World, id: &str) {
    std::fs::write(
        w.home.linggen_home().join("account.toml"),
        format!("api_token = \"test-token\"\nuser_id = \"{id}\"\n"),
    )
    .expect("sign in");
}

fn sign_out(w: &World) {
    std::fs::remove_file(w.home.linggen_home().join("account.toml")).expect("sign out");
}

/// A day's id for `person` today, as the engine names it.
fn day_of(today: &str, person: Option<&str>) -> String {
    match person {
        None => format!("sess-day-{today}"),
        Some(p) => format!("sess-day-{today}-p-{}", p.bytes().map(|b| format!("{b:02x}")).collect::<String>()),
    }
}

/// `method` on `path` over loopback, as this Mac's own use: the status and
/// the JSON answer (`null` if none).
async fn at_mac(w: &World, method: &str, path: &str, body: Value) -> (u16, Value) {
    send(&w.engine.base_url(), None, (method, path), body).await
}

/// The same from the friend's phone, over the LAN.
async fn at_phone(w: &World, method: &str, path: &str, body: Value) -> (u16, Value) {
    let base = format!("http://{}:{}", lan_address(), w.engine.port);
    send(&base, Some(FRIENDS_PHONE), (method, path), body).await
}

async fn send(base: &str, token: Option<&str>, (method, path): (&str, &str), body: Value) -> (u16, Value) {
    let method = reqwest::Method::from_bytes(method.as_bytes()).unwrap();
    let mut req = reqwest::Client::new().request(method, format!("{base}{path}"));
    if let Some(token) = token {
        req = req.header("x-linggen-device", token);
    }
    if !body.is_null() {
        req = req.json(&body);
    }
    let resp = req.send().await.expect("request");
    let status = resp.status().as_u16();
    let text = resp.text().await.unwrap_or_default();
    (status, serde_json::from_str(&text).unwrap_or(Value::Null))
}

/// A new plain chat, made at `at`: its id.
async fn new_chat(made: (u16, Value)) -> String {
    let (status, answer) = made;
    assert_eq!(status, 200, "{answer}");
    answer["id"].as_str().expect("a session id").to_string()
}

/// The sessions this Mac's page lists, as its channel is told them now.
async fn page_list(w: &World) -> Vec<String> {
    let mut peer = Peer::connect(&w.engine.base_url(), None).await;
    peer.send(json!({"type": "set_view_context", "view": "main"}));
    let pushed = peer
        .message(|msg| msg["kind"] == "page_state" && msg["data"]["all_sessions"].is_array())
        .await;
    let rows = pushed["data"]["all_sessions"].as_array().unwrap();
    rows.iter().filter_map(|r| r["id"].as_str().map(str::to_string)).collect()
}

/// The sessions the app's page lists for this Mac's own use.
async fn app_list(w: &World) -> Vec<String> {
    let (status, answer) = at_mac(w, "GET", "/api/skill-sessions?skill=diary", Value::Null).await;
    assert_eq!(status, 200, "{answer}");
    let rows = answer["sessions"].as_array().cloned().unwrap_or_default();
    rows.iter().filter_map(|r| r["id"].as_str().map(str::to_string)).collect()
}

/// A new plain chat made from this Mac's page, over its channel (the seam
/// names this Mac's account as its person): its id.
async fn page_chat(w: &World, title: &str) -> String {
    let mut peer = Peer::connect(&w.engine.base_url(), None).await;
    let body = json!({"title": title});
    peer.send(json!({"type": "http_request", "request_id": "make", "method": "POST", "url": "/api/sessions", "body": body}));
    let reply = peer.message(|msg| msg["request_id"] == "make").await;
    assert_eq!(reply["data"]["status"], 200, "{reply}");
    let made: Value = serde_json::from_str(reply["data"]["body"].as_str().unwrap()).unwrap();
    made["id"].as_str().expect("a session id").to_string()
}

/// A session opened directly from the page's channel: the status.
async fn page_opens(w: &World, sid: &str) -> u16 {
    let mut peer = Peer::connect(&w.engine.base_url(), None).await;
    let url = format!("/api/workspace/state?session_id={sid}&project_root=");
    peer.send(json!({"type": "http_request", "request_id": "open", "method": "GET", "url": url}));
    let reply = peer.message(|msg| msg["request_id"] == "open").await;
    reply["data"]["status"].as_u64().unwrap_or(0) as u16
}

/// What this Mac's own use is shown and may open, as the account it stands
/// as now: `own` all listed and opened, `others` none of them.
async fn sees(w: &World, own: &[&String], others: &[&String], state: &str) {
    let listed = Box::pin(page_list(w)).await;
    for sid in own {
        assert!(listed.contains(sid), "{state}: {sid} is listed: {listed:?}");
        let (status, _) = at_mac(w, "GET", &format!("/api/workspace/state?session_id={sid}&project_root="), Value::Null).await;
        assert_eq!(status, 200, "{state}: {sid} opens");
    }
    for sid in others {
        assert!(!listed.contains(sid), "{state}: {sid} is another account's: {listed:?}");
        let (status, answer) = at_mac(w, "GET", &format!("/api/workspace/state?session_id={sid}&project_root="), Value::Null).await;
        assert_eq!(status, 403, "{state}: {sid} is refused: {answer}");
        assert_eq!(answer["error"], "that session is another person's", "{state}");
        assert_eq!(Box::pin(page_opens(w, sid)).await, 403, "{state}: {sid} from the page");
    }
}

/// The friend's phone: its own session and day open in every state, and
/// nothing of this Mac's.
async fn phone_as_ever(w: &World, (chat, day): (&String, &String), mac_chats: &[&String], state: &str) {
    let (status, answer) = at_phone(w, "GET", "/api/sessions/day", Value::Null).await;
    assert_eq!((status, answer["id"].as_str()), (200, Some(day.as_str())), "{state}: the phone's day");
    let (status, _) = at_phone(w, "GET", &format!("/api/workspace/state?session_id={chat}&project_root="), Value::Null).await;
    assert_eq!(status, 200, "{state}: the phone opens its chat");
    for sid in mac_chats {
        let (status, _) = at_phone(w, "GET", &format!("/api/workspace/state?session_id={sid}&project_root="), Value::Null).await;
        assert_eq!(status, 403, "{state}: the phone never opens {sid}");
    }
}

#[tokio::test]
async fn a_chat_at_this_mac_is_the_account_signed_in_when_it_was_made() {
    // On the heap: the whole walk is one large future.
    Box::pin(switch_and_back()).await;
}

async fn switch_and_back() {
    let w = World::start_with_home(
        Setup {
            daily_session: Some(true),
            lan: true,
            env: vec![("LINGGEN_SITE_URL", "http://127.0.0.1:9".to_string())],
            ..Setup::default()
        },
        |home| {
            std::fs::write(
                home.linggen_home().join("account.toml"),
                format!("api_token = \"test-token\"\nuser_id = \"{HOME}\"\n"),
            )
            .expect("sign in");
            let rows = json!([{
                "id": "phone-friend", "name": "phone-friend", "secret": FRIENDS_PHONE, "created_at": 0,
                "kind": "phone", "contract": 1,
                "account": {"id": "u-friend", "name": "u-friend"}, "verified_account": "u-friend",
            }]);
            std::fs::write(home.linggen_home().join("paired-devices.json"), rows.to_string()).unwrap();
            // A chat kept before sessions were stamped: no stamp, no person.
            let legacy = home.linggen_home().join("sessions/sess-1-before");
            std::fs::create_dir_all(&legacy).unwrap();
            std::fs::write(legacy.join("session.yaml"), "id: sess-1-before\ntitle: Before\ncreated_at: 1\ncreator: user\ncwd: /tmp\n").unwrap();
            std::fs::write(legacy.join("messages.jsonl"), "").unwrap();
        },
    )
    .await;
    // An app that keeps its data per account, so another account may make its own chat of it.
    let front = "data: per-account\n";
    install_app_with(&w, "diary", "Keeps a diary.", front, &action("Read", "read", true, "echo read")).await;
    let today = {
        let (_, day) = at_mac(&w, "GET", "/api/sessions/day", Value::Null).await;
        day["id"].as_str().expect("the home account's day").trim_start_matches("sess-day-").to_string()
    };
    let legacy = "sess-1-before".to_string();

    // Signed in as home: a plain chat, the day, an app's own chat (a one-off
    // job of it, kept apart from the day).
    let home_chat = new_chat(at_mac(&w, "POST", "/api/sessions", json!({"title": "home chat"})).await).await;
    let home_day = day_of(&today, None);
    let home_app = new_chat(
        at_mac(&w, "POST", "/api/sessions", json!({"title": "diary", "skill": "diary", "withheld_tools": ["Write"]})).await,
    )
    .await;
    assert!(Box::pin(app_list(&w)).await.contains(&home_app));
    // The friend's phone: its own chat and day.
    let phone_chat = new_chat(at_phone(&w, "POST", "/api/sessions", json!({"title": "phone chat"})).await).await;
    let phone_day = day_of(&today, Some("u-friend"));
    let phone = (&phone_chat, &phone_day);
    let home_page_chat = Box::pin(page_chat(&w, "home page chat")).await;
    let homes = [&home_chat, &home_page_chat, &home_day, &home_app, &legacy];
    Box::pin(sees(&w, &homes, &[&phone_chat], "home")).await;
    Box::pin(phone_as_ever(&w, phone, &homes, "home")).await;

    // Another account signs in at this Mac: none of home's, its own day.
    sign_in(&w, OTHER);
    let other_day = day_of(&today, Some(OTHER));
    let (_, day) = at_mac(&w, "GET", "/api/sessions/day", Value::Null).await;
    assert_eq!(day["id"].as_str(), Some(other_day.as_str()), "its own day");
    let apps = Box::pin(app_list(&w)).await;
    assert!(!apps.contains(&home_app) && !apps.contains(&home_day), "{apps:?}");
    let other_chat = new_chat(at_mac(&w, "POST", "/api/sessions", json!({"title": "other chat"})).await).await;
    let other_page_chat = Box::pin(page_chat(&w, "other page chat")).await;
    let others = [&other_chat, &other_page_chat, &other_day];
    Box::pin(sees(&w, &others, &homes, "another account")).await;
    let (status, _) = at_mac(&w, "DELETE", "/api/sessions/all", json!({"session_id": home_chat})).await;
    assert_eq!(status, 403, "home's chat is not deleted by another account");
    let (status, _) = at_mac(&w, "PATCH", "/api/sessions", json!({"session_id": home_chat, "title": "renamed"})).await;
    assert_eq!(status, 403, "nor renamed");
    Box::pin(phone_as_ever(&w, phone, &[&home_chat, &other_chat], "another account")).await;

    // Signed out between the two: neither account's.
    sign_out(&w);
    let mut neither: Vec<&String> = homes.to_vec();
    neither.extend(others);
    Box::pin(sees(&w, &[], &neither, "signed out")).await;
    let (_, day) = at_mac(&w, "GET", "/api/sessions/day", Value::Null).await;
    let local_day = day_of(&today, Some("__local__"));
    assert_eq!(day["id"].as_str(), Some(local_day.as_str()), "a signed-out day of its own");
    let local_page_chat = Box::pin(page_chat(&w, "signed-out page chat")).await;
    let locals = [&local_page_chat, &local_day];
    Box::pin(sees(&w, &locals, &neither, "signed out, its own")).await;
    Box::pin(phone_as_ever(&w, phone, &neither, "signed out")).await;

    // Home signs back in: its chats as they were, the other's not listed.
    sign_in(&w, HOME);
    let mut not_homes: Vec<&String> = others.to_vec();
    not_homes.extend(locals);
    Box::pin(sees(&w, &homes, &not_homes, "home again")).await;
    let (_, day) = at_mac(&w, "GET", "/api/sessions/day", Value::Null).await;
    assert_eq!(day["id"].as_str(), Some(home_day.as_str()), "home's own day again");
    Box::pin(phone_as_ever(&w, phone, &homes, "home again")).await;
    let yaml = |sid: &str| std::fs::read_to_string(w.home.linggen_home().join(format!("sessions/{sid}/session.yaml"))).unwrap();
    assert!(yaml(&other_chat).contains(OTHER), "the other account's chat is kept, stamped as its own");
    // The page's chats named this Mac's account (or `__local__`) as their person.
    assert!(yaml(&home_page_chat).contains(&format!("user_id: {HOME}")), "{}", yaml(&home_page_chat));
    assert!(yaml(&other_page_chat).contains(&format!("user_id: {OTHER}")), "{}", yaml(&other_page_chat));
    assert!(yaml(&local_page_chat).contains("__local__"), "{}", yaml(&local_page_chat));
}
