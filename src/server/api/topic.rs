//! Device topics over HTTP — the door Mac-side components use to push to the
//! user's phones. The daemon is the hub: whatever is published here lands on
//! every connected surface's control channel as a `device_topic` event, the
//! same messages phones publish over the data channel.
//!
//! Skills, scripts, and app shells have no WebRTC peer of their own, so this
//! is how apple-shifu announces new media verdicts, CFO announces an import, and
//! so on. Gated like every other route: loopback (local skills) passes, LAN
//! callers need their device token.
//!
//! # Retained topics
//!
//! A plain publish is fire-and-forget: it reaches whoever is connected at that
//! instant and is then gone. That works for "something changed, go look", and
//! not at all for "here is what I am" — a surface that connects a second later
//! never learns it, and the surfaces with no peer never learn it at all.
//!
//! So a publisher may mark a message `retain`. The daemon keeps **the last one
//! per topic and op** — a single value, overwritten each time, never a log —
//! and serves it from `GET /api/topic/latest`. That is the difference between
//! a retained topic and a queue: a queue holds every item because each one is
//! work to be done exactly once, while a retained topic holds only the newest
//! because a fresher reading makes the older one worthless.
//!
//! Publishing and retention keep the original payload. Both wire paths ask
//! `payload_for` for the receiving person's view.
//!
//! A topic is an account's (`doc/product-spec.md` design principle 9): a
//! reading is kept in the publisher's account's place
//! (`account::data::store`) and given only to surfaces of that account. A
//! topic with a receiver view is this Mac's own reading, kept where topics
//! always were and given to each person through that view.

use axum::{
    extract::{Query, State},
    response::IntoResponse,
    Json,
};
use serde::Deserialize;
use serde_json::Value;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use crate::account::data::{DataAccount, Store};
use crate::server::person::Person;
use crate::server::{mac_tools, ServerEvent, ServerState};

type ReceiverView = fn(Value, &Person) -> Value;

/// Topics with their own receiver view can be read outside the builder's day.
fn receiver_view(topic: &str, op: &str) -> Option<ReceiverView> {
    // Retained names can address the same file on a case-insensitive disk.
    if topic.eq_ignore_ascii_case(mac_tools::TOPIC) && op.eq_ignore_ascii_case(mac_tools::OP) {
        return Some(mac_tools::for_person);
    }
    None
}

/// The only place a topic payload becomes a wire payload, on both the
/// retained reply and the live event: a topic with a receiver view is each
/// person's own view of it; any other is `about`'s (the account it was
/// published as), given intact to a receiver of that account and to no one
/// else (`None`).
pub(crate) fn payload_for(
    topic: &str,
    op: &str,
    payload: Value,
    about: Option<&DataAccount>,
    receiver: &Person,
) -> Option<Value> {
    match receiver_view(topic, op) {
        Some(view) => Some(view(payload, receiver)),
        None => (about.is_some() && receiver.data_account().as_ref() == about).then_some(payload),
    }
}

/// Whether a publish of `topic`/`op` by `publisher` is taken — kept when
/// asked and relayed — on either door (`POST /api/topic/publish`, a
/// `topic_publish` frame): from a publisher who carries an account, as that
/// account's (`Person::store`); a topic with a receiver view is this Mac's
/// own reading, taken only from the home account. Anything else is answered
/// as taken and dropped.
pub(crate) fn may_publish(publisher: &Person, topic: &str, op: &str) -> bool {
    match publisher.store(Store::Topics) {
        Ok(place) => receiver_view(topic, op).is_none() || place.is_home(),
        Err(_) => false,
    }
}

/// Whose this Mac's own readings are: the account it is signed in to now
/// (the owner's), for a publisher on this Mac that is no person's.
pub(crate) fn this_macs() -> Option<DataAccount> {
    crate::server::person::owner().data_account()
}

/// Publish one control message to the devices of `about` (the account it is
/// published as; none: no one's).
pub(crate) fn publish_topic(
    state: &Arc<ServerState>,
    topic: &str,
    op: &str,
    payload: serde_json::Value,
    about: Option<DataAccount>,
) {
    let _ = state.events_tx.send(ServerEvent::DeviceTopic {
        topic: topic.to_string(),
        op: op.to_string(),
        payload,
        from_device: None,
        about,
    });
}

/// Watch a directory and announce changes on a topic, so devices stop polling
/// for them. Debounced, because one logical change (an album copied in, a scan
/// rewriting its state file) fires a burst of filesystem events. `filter` picks
/// which paths matter; `None` means every change counts. `about`: the account
/// whose folder it is, whose devices are told. Returns whether the watcher is
/// live, so a caller can try again later (e.g. once the dir exists).
pub(crate) fn watch_dir(
    state: Arc<ServerState>,
    dir: PathBuf,
    (topic, op): (String, String),
    debounce: Duration,
    filter: Option<fn(&std::path::Path) -> bool>,
    about: Option<DataAccount>,
) -> bool {
    use notify::Watcher;
    if !dir.is_dir() {
        // Say so. Returning in silence here meant a fresh install armed no
        // watcher at all, and the devices that depend on the announcement had
        // no way to tell push-is-dead from nothing-has-changed.
        tracing::warn!(
            "[topic] not watching {} for {topic}/{op} — directory does not exist",
            dir.display()
        );
        return false;
    }
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let mut watcher =
        match notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
            let Ok(ev) = res else { return };
            if !(ev.kind.is_create() || ev.kind.is_remove() || ev.kind.is_modify()) {
                return;
            }
            let relevant = match filter {
                Some(f) => ev.paths.iter().any(|p| f(p)),
                None => true,
            };
            if relevant {
                let _ = tx.send(());
            }
        }) {
            Ok(w) => w,
            Err(e) => {
                tracing::warn!("[topic] watcher for {topic}/{op} unavailable: {e}");
                return false;
            }
        };
    if let Err(e) = watcher.watch(&dir, notify::RecursiveMode::Recursive) {
        tracing::warn!("[topic] watching {} failed: {e}", dir.display());
        return false;
    }
    tracing::info!("[topic] watching {} → {topic}/{op}", dir.display());
    tokio::spawn(async move {
        // The watcher lives as long as this loop.
        let _watcher = watcher;
        while rx.recv().await.is_some() {
            // Drain the burst before announcing once.
            while tokio::time::timeout(debounce, rx.recv())
                .await
                .is_ok_and(|v| v.is_some())
            {}
            publish_topic(&state, &topic, &op, serde_json::Value::Null, about.clone());
            tracing::info!("[topic] {topic}/{op} — devices notified");
        }
    });
    true
}

/// Where a retained `topic`/`op` of `about` is kept: that account's place of
/// the topics store; this Mac's own topics for a topic with a receiver view.
/// `None` when either name could escape the topics directory — these arrive
/// from devices, so they are not trusted — or `about` has no place.
fn retained_path(topic: &str, op: &str, about: Option<&DataAccount>) -> Option<PathBuf> {
    fn safe(name: &str) -> bool {
        !name.is_empty()
            && name.len() <= 64
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    }
    if !safe(topic) || !safe(op) {
        return None;
    }
    let place = match receiver_view(topic, op) {
        Some(_) => crate::account::data::existing_place(Store::Topics),
        None => crate::account::data::store(Store::Topics, about?)?,
    };
    Some(place.dir().join(topic).join(format!("{op}.json")))
}

/// The most one retained reading may hold, serialized.
const RETAIN_MAX_BYTES: usize = 1024 * 1024;

/// Keep the newest payload for a topic of `about`, so a surface of that
/// account that was not listening — or has no peer to listen with — can
/// still read it.
pub(crate) fn retain(topic: &str, op: &str, payload: &serde_json::Value, about: Option<&DataAccount>) {
    let Some(path) = retained_path(topic, op, about) else {
        tracing::warn!("[topic] not retaining {topic}/{op}: an unsafe name, or no account's");
        return;
    };
    let body = serde_json::to_vec(payload).unwrap_or_else(|_| b"null".to_vec());
    if body.len() > RETAIN_MAX_BYTES {
        tracing::warn!("[topic] not retaining {topic}/{op}: {} bytes is past the cap", body.len());
        return;
    }
    let Some(dir) = path.parent() else { return };
    if let Err(e) = std::fs::create_dir_all(dir) {
        tracing::warn!("[topic] retain {topic}/{op} failed: {e}");
        return;
    }
    // Write-then-rename: a reader polling this file never catches a half-write.
    let tmp = path.with_extension("json.tmp");
    if let Err(e) = std::fs::write(&tmp, &body).and_then(|()| std::fs::rename(&tmp, &path)) {
        tracing::warn!("[topic] retain {topic}/{op} failed: {e}");
    }
}

#[derive(Deserialize)]
pub(crate) struct PublishBody {
    topic: String,
    op: String,
    #[serde(default)]
    payload: serde_json::Value,
    /// Optional publisher id — a device echoes nothing back to itself.
    #[serde(default)]
    from_device: Option<String>,
    /// Keep this payload as the topic's current value, for surfaces that are
    /// not connected when it is published.
    #[serde(default)]
    retain: bool,
    /// The caller's person (the channel and the LAN gate set it).
    #[serde(default)]
    user_id: Option<String>,
}

/// POST /api/topic/publish — relay one control message to the devices of the
/// caller's account, and keep it there when asked (`Person::store`); a
/// device's that carries no account is taken and dropped: it neither
/// replaces a kept reading nor reaches anyone's surfaces.
pub(crate) async fn publish(
    State(state): State<Arc<ServerState>>,
    Json(body): Json<PublishBody>,
) -> impl IntoResponse {
    if body.topic.is_empty() || body.op.is_empty() {
        return (
            axum::http::StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "topic and op are required" })),
        );
    }
    let publisher = Person::from_wire(body.user_id.as_deref());
    if !may_publish(&publisher, &body.topic, &body.op) {
        return (
            axum::http::StatusCode::OK,
            Json(serde_json::json!({ "ok": true })),
        );
    }
    let about = publisher.data_account();
    tracing::info!("[topic] {}/{} published over HTTP", body.topic, body.op);
    if body.retain {
        retain(&body.topic, &body.op, &body.payload, about.as_ref());
    }
    let _ = state.events_tx.send(ServerEvent::DeviceTopic {
        topic: body.topic,
        op: body.op,
        payload: body.payload,
        from_device: body.from_device,
        about,
    });
    (
        axum::http::StatusCode::OK,
        Json(serde_json::json!({ "ok": true })),
    )
}

#[derive(Deserialize)]
pub(crate) struct LatestQuery {
    topic: String,
    op: String,
    /// The caller's person (the channel and the LAN gate set it).
    #[serde(default)]
    user_id: Option<String>,
}

/// GET /api/topic/latest?topic=&op= — the topic's retained value.
///
/// 404 when nothing has been retained, which is a real answer and not an
/// error: it means nobody has published this yet. Callers must show that as
/// "no reading" rather than inventing one. Given as [`payload_for`] gives it:
/// a topic with a receiver view to each person under that view, any other
/// from the asker's own account's readings (404 to one with no account).
pub(crate) async fn latest(Query(q): Query<LatestQuery>) -> impl IntoResponse {
    let missing = (
        axum::http::StatusCode::NOT_FOUND,
        Json(serde_json::json!({ "error": "nothing retained on this topic" })),
    );
    // The RTC and LAN request seams stamp this query with the receiver's person.
    let asker = Person::from_wire(q.user_id.as_deref());
    let about = asker.data_account();
    let Some(path) = retained_path(&q.topic, &q.op, about.as_ref()) else {
        return missing;
    };
    let Ok(text) = std::fs::read_to_string(&path) else {
        return missing;
    };
    let Ok(payload) = serde_json::from_str::<serde_json::Value>(&text) else {
        return missing;
    };
    let Some(payload) = payload_for(&q.topic, &q.op, payload, about.as_ref(), &asker) else {
        return missing;
    };
    let retained_at = std::fs::metadata(&path)
        .and_then(|m| m.modified())
        .map(|t| {
            chrono::DateTime::<chrono::Utc>::from(t)
                .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
        })
        .unwrap_or_default();
    (
        axum::http::StatusCode::OK,
        Json(serde_json::json!({
            "topic": q.topic,
            "op": q.op,
            "retained_at": retained_at,
            "payload": payload,
        })),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The test home: this Mac signed out, home itself.
    fn mac() -> Option<&'static DataAccount> {
        Some(&DataAccount::Local)
    }

    #[test]
    fn rejects_names_that_would_escape_the_topics_dir() {
        assert!(retained_path("shifu", "readout", mac()).is_some());
        assert!(retained_path("../etc", "passwd", mac()).is_none());
        assert!(retained_path("shifu", "../../x", mac()).is_none());
        assert!(retained_path("shifu/nested", "readout", mac()).is_none());
        assert!(retained_path("", "readout", mac()).is_none());
        assert!(retained_path("shifu", "", mac()).is_none());
        assert!(retained_path(&"x".repeat(65), "readout", mac()).is_none());
        assert!(retained_path("shifu", "readout", None).is_none(), "no account's");
    }

    /// A reading past the cap is not kept; one within it is.
    #[test]
    fn a_reading_past_the_cap_is_not_retained() {
        let big = serde_json::json!({ "blob": "x".repeat(RETAIN_MAX_BYTES) });
        let _ = std::fs::remove_file(retained_path("cap-test", "big", mac()).unwrap());
        retain("cap-test", "big", &big, mac());
        assert!(!retained_path("cap-test", "big", mac()).unwrap().exists());
        retain("cap-test", "small", &serde_json::json!({ "ok": true }), mac());
        assert!(retained_path("cap-test", "small", mac()).unwrap().exists());
    }

    /// A topic without a receiver view is given to the account it was
    /// published as and to no one else — another account, a signed-out
    /// phone, no one — on the retained reply and the live event alike; one
    /// published as no account's is given to no one.
    #[test]
    fn a_topic_is_given_to_its_own_account_alone() {
        let reading = serde_json::json!({"free_gb": 12});
        let owner = Person::test_owner();
        let friend = Person::for_test(Some("u-friend"));
        let friends = DataAccount::Account("u-friend".into());
        let phone = Person::for_test(Some(&crate::server::person::stamp_of("dev-1")));
        assert_eq!(payload_for("shifu", "readout", reading.clone(), mac(), &owner), Some(reading.clone()));
        assert_eq!(payload_for("shifu", "readout", reading.clone(), Some(&friends), &friend), Some(reading.clone()));
        for other in [&friend, &phone, &Person::test_no_one()] {
            assert_eq!(payload_for("shifu", "readout", reading.clone(), mac(), other), None, "{other:?}");
        }
        for other in [&owner, &phone] {
            assert_eq!(payload_for("shifu", "readout", reading.clone(), Some(&friends), other), None, "{other:?}");
        }
        assert_eq!(payload_for("shifu", "readout", reading, None, &owner), None);
    }

    /// A publish is taken from a publisher with an account, as theirs; this
    /// Mac's own reading with a receiver view only from the home account
    /// (the test home: this Mac signed out, home itself), however its name
    /// is written; nothing from a person with no account.
    #[test]
    fn a_publish_is_taken_from_an_account_and_a_view_topic_from_home_alone() {
        let owner = Person::test_owner();
        let friend = Person::for_test(Some("u-friend"));
        let phone = Person::for_test(Some(&crate::server::person::stamp_of("dev-1")));
        assert!(may_publish(&owner, "probe", "reading"));
        assert!(may_publish(&friend, "probe", "reading"));
        assert!(!may_publish(&phone, "probe", "reading"));
        assert!(!may_publish(&Person::test_no_one(), "probe", "reading"));
        assert!(may_publish(&owner, mac_tools::TOPIC, mac_tools::OP));
        let shouted = (mac_tools::TOPIC.to_uppercase(), mac_tools::OP.to_uppercase());
        for (topic, op) in [(mac_tools::TOPIC, mac_tools::OP), (shouted.0.as_str(), shouted.1.as_str())] {
            assert!(!may_publish(&friend, topic, op), "{topic}/{op}");
        }
    }

    /// The home account's readings are kept where topics always were;
    /// another account's in its own place; this Mac's own reading with a
    /// receiver view where topics always were, whoever publishes it.
    #[test]
    fn a_retained_path_is_in_its_accounts_place() {
        let existing = crate::account::data::existing_place(Store::Topics);
        let p = retained_path("shifu", "readout", mac()).unwrap();
        assert_eq!(p, existing.dir().join("shifu/readout.json"));
        let friends = DataAccount::Account("u-friend".into());
        let theirs = retained_path("shifu", "readout", Some(&friends)).unwrap();
        assert!(theirs.ends_with("accounts/u-friend/topics/shifu/readout.json"), "{}", theirs.display());
        let view = retained_path(mac_tools::TOPIC, mac_tools::OP, Some(&friends)).unwrap();
        assert!(view.starts_with(existing.dir()), "{}", view.display());
    }
}
