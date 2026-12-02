//! One app's quest file, read: `GET /api/quests/{app}` answers the asker's
//! own `<app>.json` (their account's quests, `account::data::store`) as it
//! is (`{"app":…,"quests":[…]}`), or an empty list when the app has none. A
//! paired phone reads its account's `linggen` file over the WebRTC channel,
//! so its own play of Lingjing lists what the Mac saw done (开府). Only ids,
//! words and times are in it.

use axum::{
    extract::Path,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use serde_json::{json, Value};

pub(crate) async fn get_quests(headers: HeaderMap, Path(app): Path<String>) -> Response {
    if !valid_app(&app) {
        return (StatusCode::BAD_REQUEST, Json(json!({ "error": "bad app" }))).into_response();
    }
    let quests =
        match crate::server::person::store_of(&headers, crate::account::data::Store::Quests) {
            Ok(place) => place,
            Err(refused) => return refused,
        };
    let path = quests.dir().join(format!("{app}.json"));
    let doc = tokio::fs::read_to_string(&path)
        .await
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .filter(|d| d["quests"].is_array())
        .unwrap_or_else(|| json!({ "app": app, "quests": [] }));
    (StatusCode::OK, Json(doc)).into_response()
}

fn valid_app(app: &str) -> bool {
    !app.is_empty()
        && app.len() <= 48
        && app
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

#[cfg(test)]
mod tests {
    #[test]
    fn app_names_are_plain() {
        assert!(super::valid_app("linggen"));
        assert!(super::valid_app("apple-shifu"));
        for bad in ["", "../x", "a.json", "A", "a/b"] {
            assert!(!super::valid_app(bad), "{bad}");
        }
    }
}
