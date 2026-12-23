//! The two revisions at the door: which one a request speaks, what a bad one
//! is told, how each is answered, and who a host with no hook is known as.

use super::*;
use crate::mcp_revision::client_meta;

/// A 2026-07-28 request as a client of name `client` sends it.
fn modern(method: &str, mut params: Value, client: &str) -> (HeaderMap, Value) {
    params["_meta"] = Value::Object(client_meta(json!({"name": client, "version": "1"})));
    let body = json!({"jsonrpc": "2.0", "id": 7, "method": method, "params": params});
    let mut headers = HeaderMap::new();
    for (name, value) in mirrored(&body) {
        headers.insert(name, value.parse().unwrap());
    }
    (headers, body)
}

fn refused(headers: &HeaderMap, body: &Value) -> i64 {
    let refusal = revision_of(headers, body).expect_err("refused");
    assert_eq!(refusal["id"], body["id"], "{refusal}");
    refusal["error"]["code"].as_i64().unwrap()
}

/// What every client sent before 2026-07-28 is still served as it was: a
/// bare call, `initialize`, a later request with any older version header.
#[test]
fn a_request_that_names_no_version_is_the_handshakes() {
    let bare = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "x", "_meta": {"progressToken": 1}}});
    assert_eq!(
        revision_of(&HeaderMap::new(), &bare),
        Ok(Revision::Handshake)
    );
    for version in ["2024-11-05", "2025-03-26", "2025-06-18", "2025-11-25"] {
        let mut headers = HeaderMap::new();
        headers.insert(header::VERSION, version.parse().unwrap());
        assert_eq!(
            revision_of(&headers, &bare),
            Ok(Revision::Handshake),
            "{version}"
        );
    }
}

#[test]
fn a_whole_modern_request_is_served_and_a_broken_one_is_told_why() {
    let (headers, body) = modern("tools/call", json!({"name": "memory_search"}), "cursor");
    assert_eq!(revision_of(&headers, &body), Ok(Revision::PerRequest));

    for name in [header::VERSION, header::METHOD, header::NAME] {
        let mut missing = headers.clone();
        missing.remove(name);
        assert_eq!(
            refused(&missing, &body),
            code::HEADER_MISMATCH,
            "{name} missing"
        );
        let mut wrong = headers.clone();
        wrong.insert(name, "other".parse().unwrap());
        assert_eq!(
            refused(&wrong, &body),
            code::HEADER_MISMATCH,
            "{name} wrong"
        );
        let mut twice = headers.clone();
        twice.append(name, "other".parse().unwrap());
        assert_eq!(
            refused(&twice, &body),
            code::HEADER_MISMATCH,
            "{name} twice"
        );
    }
    // A name in the spec's Base64 wrapping is the same name.
    let mut wrapped = headers.clone();
    wrapped.insert(
        header::NAME,
        "=?base64?bWVtb3J5X3NlYXJjaA==?=".parse().unwrap(),
    );
    assert_eq!(revision_of(&wrapped, &body), Ok(Revision::PerRequest));

    let mut no_capabilities = body.clone();
    no_capabilities["params"]["_meta"]
        .as_object_mut()
        .unwrap()
        .remove(meta::CLIENT_CAPABILITIES);
    assert_eq!(refused(&headers, &no_capabilities), code::INVALID_PARAMS);
    let mut no_meta = body.clone();
    no_meta["params"].as_object_mut().unwrap().remove("_meta");
    assert_eq!(refused(&headers, &no_meta), code::INVALID_PARAMS);
}

#[test]
fn an_unknown_version_is_told_the_ones_we_speak() {
    let (mut headers, mut body) = modern("tools/list", json!({}), "cursor");
    body["params"]["_meta"][meta::VERSION] = json!("2099-01-01");
    headers.insert(header::VERSION, "2099-01-01".parse().unwrap());
    let refusal = revision_of(&headers, &body).unwrap_err();
    assert_eq!(refusal["error"]["code"], code::UNSUPPORTED_VERSION);
    assert_eq!(
        refusal["error"]["data"],
        json!({"supported": ["2026-07-28", "2025-06-18"], "requested": "2099-01-01"})
    );
}

/// The opening, `ping` and the session belong to the handshake; discovery to
/// the other; the tools to both.
#[test]
fn each_revision_has_its_own_methods() {
    let has = |r: Revision| {
        [
            "initialize",
            "ping",
            "server/discover",
            "tools/list",
            "tools/call",
            "resources/list",
        ]
        .into_iter()
        .filter(|m| r.method(m).is_some())
        .collect::<Vec<_>>()
    };
    assert_eq!(
        has(Revision::Handshake),
        ["initialize", "ping", "tools/list", "tools/call"]
    );
    assert_eq!(
        has(Revision::PerRequest),
        ["server/discover", "tools/list", "tools/call"]
    );
    let init =
        json!({"id": 1, "method": "initialize", "params": {"clientInfo": {"name": "cursor"}}});
    assert!(Revision::Handshake.minted(&init).is_some());
    assert!(Revision::PerRequest.minted(&init).is_none());
    let unknown = rpc_error(&json!(1), code::METHOD_NOT_FOUND, String::new());
    assert_eq!(Revision::Handshake.status(&unknown), StatusCode::OK);
    assert_eq!(Revision::PerRequest.status(&unknown), StatusCode::NOT_FOUND);
}

#[test]
fn a_modern_result_says_it_is_complete_who_answers_and_how_long_it_holds() {
    let same = json!({"tools": []});
    assert_eq!(
        Revision::Handshake.result(Method::ListTools, same.clone()),
        same
    );
    let list = Revision::PerRequest.result(Method::ListTools, same);
    assert_eq!(list["resultType"], "complete");
    assert_eq!(list["_meta"][meta::SERVER]["name"], "linggen");
    assert_eq!(
        (&list["ttlMs"], &list["cacheScope"]),
        (&json!(FRESH_MS), &json!("private"))
    );
    let call =
        Revision::PerRequest.result(Method::CallTool, json!({"content": [], "isError": false}));
    assert_eq!(call["resultType"], "complete");
    assert!(
        call.get("ttlMs").is_none() && call.get("cacheScope").is_none(),
        "{call}"
    );
}

/// A modern request's writer is its client, apart per computer; a session
/// header it still sends is not read. An unnamed client is no writer.
#[test]
fn a_modern_client_is_known_by_its_name() {
    let (mut headers, body) = modern("tools/call", json!({"name": "memory_add"}), "Cursor");
    headers.insert(
        session::HEADER,
        session::mint(Some("other")).parse().unwrap(),
    );
    let known = |caller: &Caller| Revision::PerRequest.writer(&headers, &body, caller);
    assert_eq!(known(&Caller::Owner), session::of_client("cursor", None));
    let other = crate::state_fs::devices::PairedDevice {
        id: "d1".into(),
        ..Default::default()
    };
    assert_eq!(
        known(&Caller::Machine(other)),
        session::of_client("cursor", Some("d1"))
    );

    let mut unnamed = body.clone();
    unnamed["params"]["_meta"]
        .as_object_mut()
        .unwrap()
        .remove(meta::CLIENT);
    assert_eq!(
        Revision::PerRequest.writer(&headers, &unnamed, &Caller::Owner),
        None
    );
}

/// The lock: a revision and what differs by it are decided here. Another
/// file of the door that names one of them has begun a second copy.
#[test]
fn no_other_door_file_decides_by_revision() {
    for (file, source) in [
        ("mod.rs", include_str!("mod.rs")),
        ("session.rs", include_str!("session.rs")),
        ("dispatch.rs", include_str!("dispatch.rs")),
        ("catalog.rs", include_str!("catalog.rs")),
        ("app.rs", include_str!("app.rs")),
    ] {
        let code: String = source
            .split("#[cfg(test)]\nmod")
            .next()
            .unwrap()
            .lines()
            .filter(|l| !l.trim_start().starts_with("//"))
            .collect();
        for word in [
            "Revision::",
            "\"2025-",
            "\"2026-",
            "io.modelcontextprotocol",
            "protocolVersion",
        ] {
            assert!(
                !code.contains(word),
                "{file} names {word}: that belongs in protocol.rs"
            );
        }
    }
}
