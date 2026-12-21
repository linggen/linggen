//! The open-network switch through the real gate (`lan_gate` as a layer): a
//! handler below it reports who the engine's own checks say the caller is,
//! so a caller that is "let in" but is no one at the handler cannot pass.

use super::{lan_gate, open_lan::Gate};
use axum::{
    body::Body,
    extract::ConnectInfo,
    http::{HeaderMap, Request, StatusCode},
    routing::get,
    Json, Router,
};
use serde_json::{json, Value};
use std::net::SocketAddr;
use tower::ServiceExt;

/// What the engine's own "who is this" checks make of a request that got
/// past the gate: memory's caller, "at this Mac", the WHIP channel's reach,
/// the person a handler answers by.
async fn who(ConnectInfo(peer): ConnectInfo<SocketAddr>, headers: HeaderMap) -> Json<Value> {
    use crate::memory_host::caller::resolve;
    Json(json!({
        "owner": resolve(peer.ip(), &headers).is_owner(),
        "at_this_mac": crate::server::api::ling_mem_connect::is_at_this_mac(peer, &headers),
        "reach": format!("{:?}", crate::server::rtc::whip_reach(peer, &headers).0),
        "person": super::person::of_headers(&headers).wire(),
    }))
}

fn app(on: bool) -> Router {
    Router::new()
        .route("/echo", get(who))
        // A path a paired device may reach at chat level (`routes::classes`).
        .route("/api/user/language", get(who))
        .layer(axum::middleware::from_fn_with_state(
            Gate::new(9527, move || on),
            lan_gate,
        ))
}

async fn call(on: bool, peer: &str, path: &str, headers: &[(&str, &str)]) -> (StatusCode, Value) {
    let mut req = Request::builder().uri(path);
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    let mut req = req.body(Body::empty()).unwrap();
    req.extensions_mut().insert(ConnectInfo(
        format!("{peer}:50000").parse::<SocketAddr>().unwrap(),
    ));
    let res = app(on).oneshot(req).await.unwrap();
    let status = res.status();
    let bytes = axum::body::to_bytes(res.into_body(), 1 << 20)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

const AT: (&str, &str) = ("host", "192.168.1.2:9527");

#[tokio::test]
async fn off_a_lan_caller_gets_pairing_required() {
    let (status, body) = call(false, "192.168.1.5", "/echo", &[AT]).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["error"], "pairing_required");
    assert!(
        body["hint"]
            .as_str()
            .is_some_and(|h| h.contains("ling open-lan on")),
        "off, the refusal names the one way in: {body}"
    );
}

/// A browser opening the page while the switch is off is told, on a page, how to open it.
#[tokio::test]
async fn off_a_browser_is_told_to_run_open_lan_on() {
    let mut req = Request::builder().uri("/");
    for (k, v) in [AT, ("accept", "text/html,application/xhtml+xml")] {
        req = req.header(k, v);
    }
    let mut req = req.body(Body::empty()).unwrap();
    req.extensions_mut().insert(ConnectInfo(
        "192.168.1.5:50000".parse::<SocketAddr>().unwrap(),
    ));
    let res = app(false).oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    let page = String::from_utf8(
        axum::body::to_bytes(res.into_body(), 1 << 20)
            .await
            .unwrap()
            .to_vec(),
    )
    .unwrap();
    assert!(page.starts_with("<!doctype html>"), "{page}");
    assert!(page.contains("ling open-lan on"), "{page}");
}

#[tokio::test]
async fn on_a_private_network_caller_is_let_in_as_the_owner() {
    let (status, body) = call(true, "192.168.1.5", "/echo", &[AT]).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["owner"], true, "memory's door and /mcp");
    assert_eq!(body["at_this_mac"], true);
    assert_eq!(body["reach"], "ThisMachine", "the web UI's channel");
    assert_eq!(body["person"], super::person::owner().wire());
}

/// The browser's WHIP post carries `Bearer <whip token>`, which is no device's.
#[tokio::test]
async fn on_the_web_uis_whip_call_is_let_in() {
    let (status, body) = call(
        true,
        "10.0.0.7",
        "/echo",
        &[
            ("host", "10.0.0.2:9527"),
            ("origin", "http://10.0.0.2:9527"),
            ("authorization", "Bearer not-a-device"),
        ],
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["reach"], "ThisMachine");
}

#[tokio::test]
async fn on_a_public_address_is_refused() {
    let (status, body) = call(true, "8.8.8.8", "/echo", &[AT]).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["error"], "pairing_required");
    assert!(
        body["hint"].is_null(),
        "on, the switch is no answer for a refused caller: {body}"
    );
}

#[tokio::test]
async fn on_a_foreign_origin_or_host_is_refused() {
    let origin = call(
        true,
        "192.168.1.5",
        "/echo",
        &[AT, ("origin", "http://evil.example")],
    )
    .await;
    assert_eq!(origin.0, StatusCode::UNAUTHORIZED);
    let host = call(
        true,
        "192.168.1.5",
        "/echo",
        &[("host", "evil.example:9527")],
    )
    .await;
    assert_eq!(host.0, StatusCode::UNAUTHORIZED);
}

/// A paired device that presents its token is its own person, switch or no
/// switch; it is not made the owner.
#[tokio::test]
async fn a_paired_devices_token_still_acts_as_that_device() {
    use crate::state_fs::devices::{modify_devices, DeviceKind, PairedDevice};
    let (id, secret) = ("open-lan-gate-test-phone", "open-lan-gate-test-secret");
    modify_devices(|rows| {
        rows.retain(|d| d.id != id);
        rows.push(PairedDevice {
            id: id.into(),
            name: id.into(),
            secret: secret.into(),
            kind: Some(DeviceKind::Phone),
            ..Default::default()
        });
    })
    .unwrap();
    let theirs = super::person::of_token(secret).unwrap().wire();
    for on in [false, true] {
        let (status, body) = call(
            on,
            "192.168.1.5",
            "/api/user/language",
            &[AT, ("x-linggen-device", secret)],
        )
        .await;
        assert_eq!(status, StatusCode::OK, "on={on}");
        assert_eq!(body["person"], theirs, "on={on}");
        assert_ne!(body["person"], super::person::owner().wire(), "on={on}");
        assert_eq!(body["at_this_mac"], false, "on={on}");
    }
    modify_devices(|rows| rows.retain(|d| d.id != id)).unwrap();
}

#[tokio::test]
async fn loopback_is_unchanged() {
    for on in [false, true] {
        let (status, body) = call(on, "127.0.0.1", "/echo", &[("host", "127.0.0.1:9527")]).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["owner"], true);
        let (status, _) = call(on, "127.0.0.1", "/echo", &[("host", "evil.example")]).await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "a rebound Host stays refused"
        );
    }
}
