//! Which sessions a connected device is sent, by the one rule
//! (`day_session::may_be_sent`): its own person's, a session made after it
//! connected among them; never another person's.

use std::time::Duration;

use serde_json::json;

use crate::person_lan::{lan_address, pair_friends_phone_with, wait_for_the_phone, Lan};
use crate::support::model::Agent;
use crate::support::peer::Peer;
use crate::support::{text, Setup, World};

/// A friend's phone, connected and showing no chat, starts one: that chat's
/// status reaches it though it never opened the chat's own channel. A chat
/// the owner has meanwhile sends it nothing, nor does its chat the owner.
#[tokio::test]
async fn a_device_is_sent_its_persons_new_session_and_no_other() {
    let setup = Setup {
        lan: true,
        ..Setup::default()
    }
    .script(
        Agent::Ling,
        vec![text("OWNER-REPLY."), text("FRIEND-REPLY.")],
    );
    let w = World::start(setup).await;
    let people = json!({"version": 1, "owner": {"mine_only": []}, "people": {"u-friend": {"models": ["fake-ling"]}}});
    std::fs::write(
        w.home.linggen_home().join("people.json"),
        people.to_string(),
    )
    .unwrap();
    pair_friends_phone_with(&w, json!({"contract": 2}));
    wait_for_the_phone(&Lan::new(&w)).await;
    let base = format!("http://{}:{}", lan_address(), w.engine.port);
    let mut phone = Peer::connect(&base, Some("tok-friend-phone")).await;
    phone.send(json!({"type": "set_view_context", "view": "main", "session_id": null, "project_root": null}));
    phone.message(|m| m["kind"] == "page_state").await;

    let owners = w.api.create_session(json!({"title": "Owner's"})).await;
    let mark = w.mark();
    w.api.chat(&owners, &w.work(), "OWNER-WORDS").await;
    w.finish_run(&owners, Agent::Ling, mark).await;
    let of_owners = |m: &serde_json::Value| m.to_string().contains(&owners);
    assert!(
        !phone.heard_within(Duration::from_secs(2), of_owners).await,
        "sent the owner's session"
    );

    let mut mac = Peer::connect(&w.engine.base_url(), None).await;
    mac.send(json!({"type": "set_view_context", "view": "main", "session_id": null, "project_root": null}));
    mac.message(|m| m["kind"] == "page_state").await;
    phone.send(json!({"type": "chat", "request_id": "r-chat", "message": "FRIEND-WORDS", "project_root": w.work()}));
    let made = phone
        .message(|m| m["data"]["kind"] == "session_created")
        .await;
    let friends = made["data"]["session_id"].as_str().unwrap().to_string();
    let status = phone.heard_within(Duration::from_secs(20), |m| {
        assert!(!of_owners(m), "sent the owner's session: {m}");
        m["kind"] == "activity" && m["session_id"] == friends.as_str()
    });
    assert!(status.await, "its own new session's status never came");
    let of_friends = |m: &serde_json::Value| m.to_string().contains(&friends);
    assert!(
        !mac.heard_within(Duration::from_secs(3), of_friends).await,
        "the Mac's page is sent a friend's session"
    );
}
