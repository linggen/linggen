//! Linggen Cloud's voice uses (live lessons, read-aloud and verbatim hearing): the engine asks a
//! stand-in for linggen.dev (`LINGGEN_SITE_URL`, loopback; no request leaves
//! this machine) with the account key, never a provider. Who pays is decided
//! in one place: the person's own key first, then Linggen Cloud for an account the site lets spend.

use crate::support::{Setup, World};
use axum::{
    body::Bytes,
    extract::{Query, State},
    http::{HeaderMap, StatusCode},
    response::IntoResponse,
    routing::{get, post},
    Router,
};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};

const ACCOUNT_KEY: &str = "usr-test-account-key-not-real";
const SHORT_KEY: &str = "st-FAKE-cloud-short-key-not-real";

#[derive(Clone, Copy, PartialEq)]
enum Plan {
    /// Today's site: a subscription, and no `cloud` on the entitlement.
    Subscriber,
    /// Today's site: nothing to spend, and no `cloud`.
    Free,
    /// The new site: a trial account the site lets spend (`cloud.purse: trial`).
    Trial,
    /// The new site: the trial is used up (`may_spend: false`).
    TrialSpent,
    /// The new site: a plan whose allowance is used up, to come back at a stated time.
    PlanSpent,
}

/// The reset time the new site states for a spent plan.
// Far ahead on purpose: a spent allowance whose reset time has passed is no longer
// known spent, so a date the calendar reaches would turn these tests over that day.
const RESETS_AT: &str = "2099-01-01T00:00:00Z";

#[derive(Clone, Copy)]
enum Verdict {
    Allow,
    /// The site's refusal: status and fixed code.
    Refuse(u16, &'static str),
    /// The new site's refusal: status, fixed code, and the `limit` it names.
    RefuseAt(u16, &'static str, &'static str),
}

/// A refusal's answer: the code, and the limit when the site names one.
fn refusal(verdict: Verdict) -> Option<axum::response::Response> {
    let (status, body) = match verdict {
        Verdict::Allow => return None,
        Verdict::Refuse(status, code) => (status, json!({"error": code})),
        Verdict::RefuseAt(status, code, limit) => (status, json!({"error": code, "limit": limit})),
    };
    Some((StatusCode::from_u16(status).unwrap(), axum::Json(body)).into_response())
}

struct Site {
    url: String,
    /// (path, bearer, body) of every request that is not the entitlement read.
    seen: Arc<Mutex<Vec<(String, String, Value)>>>,
}

#[derive(Clone)]
struct SiteState {
    plan: Plan,
    verdict: Verdict,
    seen: Arc<Mutex<Vec<(String, String, Value)>>>,
}

fn wav() -> Vec<u8> {
    // 24 kHz mono 16-bit, 0.1 s of a quiet tone: a clip the engine's joiner can read.
    let samples: Vec<i16> = (0..2400)
        .map(|i| ((i as f32 / 20.0).sin() * 3000.0) as i16)
        .collect();
    let data: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
    let mut out = b"RIFF".to_vec();
    out.extend((36 + data.len() as u32).to_le_bytes());
    out.extend(b"WAVEfmt ");
    out.extend(16u32.to_le_bytes());
    out.extend(1u16.to_le_bytes());
    out.extend(1u16.to_le_bytes());
    out.extend(24_000u32.to_le_bytes());
    out.extend(48_000u32.to_le_bytes());
    out.extend(2u16.to_le_bytes());
    out.extend(16u16.to_le_bytes());
    out.extend(b"data");
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(data);
    out
}

fn bearer(headers: &HeaderMap) -> String {
    headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string()
}

async fn entitlement(State(s): State<SiteState>) -> axum::response::Response {
    let apps = if s.plan == Plan::Subscriber {
        json!({"suite": {"status": "active", "current_period_end": null}})
    } else {
        json!({})
    };
    let mut ent = json!({"developer": false, "apps": apps, "trial": {}, "usage": {}});
    // Only the new site sends `cloud`; today's does not.
    let cloud = match s.plan {
        Plan::Subscriber | Plan::Free => None,
        Plan::Trial => Some(
            json!({"purse": "trial", "may_spend": true, "percent": 20, "resets_at": null, "trial_lessons_left": 1}),
        ),
        Plan::TrialSpent => Some(
            json!({"purse": "trial", "may_spend": false, "percent": 100, "resets_at": null, "trial_lessons_left": 0}),
        ),
        Plan::PlanSpent => Some(
            json!({"purse": "plan", "may_spend": false, "percent": 100, "resets_at": RESETS_AT, "trial_lessons_left": null}),
        ),
    };
    if let Some(cloud) = cloud {
        ent["cloud"] = cloud;
    }
    axum::Json(ent).into_response()
}

async fn live_token(
    State(s): State<SiteState>,
    headers: HeaderMap,
    body: String,
) -> axum::response::Response {
    s.seen.lock().unwrap().push((
        "/api/live/token".into(),
        bearer(&headers),
        serde_json::from_str(&body).unwrap_or(Value::Null),
    ));
    if let Some(refused) = refusal(s.verdict) {
        return refused;
    }
    // The site serves each role of a talk its own model.
    let asked: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    let role = asked["role"].as_str().unwrap_or("talk").to_string();
    let (model, path) = match role.as_str() {
        "hear" => ("qwen3-asr-flash-realtime", "realtime"),
        "speak" => ("qwen-audio-3.1-tts-flash", "inference"),
        _ => ("qwen-audio-3.1-realtime-flash", "realtime"),
    };
    match s.verdict {
        Verdict::Refuse(..) | Verdict::RefuseAt(..) => unreachable!("refused above"),
        Verdict::Allow => axum::Json(json!({
            "provider": "alibaba",
            "role": role,
            "model": model,
            "ws_url": format!("wss://ap-southeast-1.maas.qwencloudapi.com/api-ws/v1/{path}?api_key={SHORT_KEY}"),
            "token": SHORT_KEY,
            "expires": "2027-01-15T08:00:00Z",
            "max_minutes": 20,
            // Today's site counts lessons; the new one never does.
            "lessons_left": if s.plan == Plan::Trial { Value::Null } else { json!(11) },
        }))
        .into_response(),
    }
}

/// What a talk's sockets used, as the engine forwards it: kept, taken.
async fn live_usage(
    State(s): State<SiteState>,
    headers: HeaderMap,
    body: String,
) -> axum::response::Response {
    s.seen.lock().unwrap().push((
        "/api/live/usage".into(),
        bearer(&headers),
        serde_json::from_str(&body).unwrap_or(Value::Null),
    ));
    axum::Json(json!({"ok": true})).into_response()
}

async fn tts(
    State(s): State<SiteState>,
    headers: HeaderMap,
    body: String,
) -> axum::response::Response {
    s.seen.lock().unwrap().push((
        "/api/tts".into(),
        bearer(&headers),
        serde_json::from_str(&body).unwrap_or(Value::Null),
    ));
    refusal(s.verdict).unwrap_or_else(|| ([("content-type", "audio/wav")], wav()).into_response())
}

/// Verbatim hearing: records the clip's shape (never its sound) and answers a fixed line.
async fn hear(
    State(s): State<SiteState>,
    headers: HeaderMap,
    Query(query): Query<std::collections::HashMap<String, String>>,
    body: Bytes,
) -> axum::response::Response {
    s.seen.lock().unwrap().push((
        "/api/hear".into(),
        bearer(&headers),
        json!({
            "bytes": body.len(),
            "riff": body.starts_with(b"RIFF"),
            "content_type": headers.get("content-type").and_then(|v| v.to_str().ok()).unwrap_or(""),
            "language": query.get("language"),
        }),
    ));
    refusal(s.verdict).unwrap_or_else(|| {
        axum::Json(json!({"text": "I want speak more English."})).into_response()
    })
}

impl Site {
    async fn start(plan: Plan, verdict: Verdict) -> Self {
        let seen: Arc<Mutex<Vec<(String, String, Value)>>> = Arc::default();
        let state = SiteState {
            plan,
            verdict,
            seen: seen.clone(),
        };
        let app = Router::new()
            .route("/api/entitlement", get(entitlement))
            .route("/api/live/token", post(live_token))
            .route("/api/live/usage", post(live_usage))
            .route("/api/tts", post(tts))
            .route("/api/hear", post(hear))
            .with_state(state);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind site");
        let url = format!("http://{}", listener.local_addr().expect("site addr"));
        tokio::spawn(async move { axum::serve(listener, app).await });
        Self { url, seen }
    }

    fn requests(&self) -> Vec<(String, String, Value)> {
        self.seen.lock().unwrap().clone()
    }
}

/// An engine that talks to `site`, signed in with the account key, holding no Qwen key of its own.
async fn world(site: &Site, signed_in: bool) -> World {
    let w = World::start(Setup {
        env: vec![("LINGGEN_SITE_URL", site.url.clone())],
        no_account: !signed_in,
        ..Setup::default()
    })
    .await;
    if signed_in {
        std::fs::write(
            w.home.linggen_home().join("account.toml"),
            format!("api_token = \"{ACCOUNT_KEY}\"\n"),
        )
        .expect("sign in");
    }
    w
}

#[tokio::test]
async fn a_subscriber_without_a_key_of_their_own_is_given_a_lesson_key_by_linggen_cloud() {
    let site = Site::start(Plan::Subscriber, Verdict::Allow).await;
    let w = world(&site, true).await;

    let listed = w.api.get("/api/live").await;
    assert_eq!(
        listed,
        json!({"providers": [{"id": "alibaba", "ready": true, "via": "linggen_cloud"}], "talk_open": false}),
        "{listed}"
    );

    let (status, got) = w
        .api
        .post_with_status(
            "/api/live/token",
            json!({"provider": "alibaba", "setup": {"systemInstruction": "x"}}),
        )
        .await;
    assert_eq!(status, 200, "{got}");
    assert_eq!(got["provider"], "alibaba");
    assert_eq!(got["token"], SHORT_KEY);
    assert_eq!(
        (got["max_minutes"].as_u64(), got["lessons_left"].as_u64()),
        (Some(20), Some(11)),
        "{got}"
    );
    assert!(
        got["ws_url"]
            .as_str()
            .is_some_and(|u| u.starts_with("wss://") && u.contains(SHORT_KEY)),
        "{got}"
    );

    // The site was asked with the account key and the service's name, and nothing of the page's setup.
    let asked: Vec<_> = site
        .requests()
        .into_iter()
        .filter(|(p, ..)| p == "/api/live/token")
        .collect();
    assert_eq!(asked.len(), 1, "{asked:?}");
    assert_eq!(asked[0].1, format!("Bearer {ACCOUNT_KEY}"));
    assert_eq!(asked[0].2, json!({"provider": "alibaba", "role": "talk"}));

    // Neither key is in the log, and the log is being read.
    let log = w.engine.log();
    assert!(
        log.contains("live token made for alibaba (linggen_cloud)"),
        "{log}"
    );
    for secret in [ACCOUNT_KEY, SHORT_KEY, "api_key="] {
        assert!(!log.contains(secret), "the log holds `{secret}`");
    }
}

#[tokio::test]
async fn a_person_who_is_signed_out_or_not_subscribed_gets_no_lesson_from_linggen_cloud() {
    for (plan, signed_in) in [(Plan::Subscriber, false), (Plan::Free, true)] {
        let site = Site::start(plan, Verdict::Allow).await;
        let w = world(&site, signed_in).await;
        let listed = w.api.get("/api/live").await;
        assert_eq!(
            listed,
            json!({"providers": [{"id": "alibaba", "ready": false, "why": "no_key"}], "talk_open": false}),
            "{listed}"
        );
        let (status, got) = w
            .api
            .post_with_status("/api/live/token", json!({"provider": "alibaba"}))
            .await;
        assert_eq!(
            (status, got["error"].as_str()),
            (409, Some("no_key")),
            "{got}"
        );
        assert!(
            site.requests().is_empty(),
            "the site was asked for a key this person may not have"
        );
    }
}

#[tokio::test]
async fn the_sites_refusals_reach_the_page_as_fixed_words() {
    for (code, why, want, status) in [
        (402, "not_subscribed", "not_subscribed", 402),
        (429, "lessons_used", "lessons_used", 429),
        (429, "daily_cap", "daily_cap", 429),
        (503, "not_configured", "provider_down", 502),
    ] {
        let site = Site::start(Plan::Subscriber, Verdict::Refuse(code, why)).await;
        let w = world(&site, true).await;
        let (got_status, got) = w
            .api
            .post_with_status("/api/live/token", json!({"provider": "alibaba"}))
            .await;
        assert_eq!(
            (got_status, got["error"].as_str()),
            (status, Some(want)),
            "{why}: {got}"
        );
    }
}

#[tokio::test]
async fn a_subscribers_default_voice_is_linggen_clouds_serena() {
    let site = Site::start(Plan::Subscriber, Verdict::Allow).await;
    let w = world(&site, true).await;

    let uses = w.api.get("/api/uses").await;
    let cloud = uses["speak"]["options"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["id"] == "linggen-cloud")
        .expect("the picker lists it");
    assert_eq!(
        cloud["name"], "qwen3-tts-flash",
        "named by its model; the voice is ours to choose"
    );
    assert_eq!(
        cloud["source"],
        json!({"way": "account", "provider": "Linggen Cloud"})
    );
    assert_eq!(cloud["state"], "ready");
    assert_eq!(uses["speak"]["effective"], "linggen-cloud");
    assert_eq!(w.api.get("/api/tts").await["natural"], true);

    // One line is one request, the site is told the text alone, and the clip comes back as the site made it.
    let (status, clip) = w
        .api
        .post_for_bytes(
            "/api/tts",
            json!({"text": "Hello there, I am here.", "voice": "vivian"}),
        )
        .await;
    assert_eq!(status, 200);
    assert_eq!(clip, wav());
    let asked: Vec<_> = site
        .requests()
        .into_iter()
        .filter(|(p, ..)| p == "/api/tts")
        .collect();
    assert_eq!(asked.len(), 1, "{asked:?}");
    assert_eq!(asked[0].1, format!("Bearer {ACCOUNT_KEY}"));
    assert_eq!(
        asked[0].2,
        json!({"text": "Hello there, I am here."}),
        "the voice is the site's, not the caller's"
    );

    // The person's own pick still wins.
    let (code, answer) = w
        .api
        .put_json("/api/uses", json!({"use": "speak", "choice": "system"}))
        .await;
    assert_eq!(code, 200, "{answer}");
    assert_eq!(answer["speak"]["effective"], "system");
}

#[tokio::test]
async fn read_aloud_is_not_offered_to_a_person_who_is_not_a_subscriber() {
    for (plan, signed_in, state) in [
        (Plan::Subscriber, false, "signed_out"),
        (Plan::Free, true, "unavailable"),
    ] {
        let site = Site::start(plan, Verdict::Allow).await;
        let w = world(&site, signed_in).await;
        let uses = w.api.get("/api/uses").await;
        let cloud = uses["speak"]["options"]
            .as_array()
            .unwrap()
            .iter()
            .find(|o| o["id"] == "linggen-cloud")
            .unwrap();
        assert_eq!(cloud["state"], state);
        assert_ne!(uses["speak"]["effective"], "linggen-cloud");
        let (code, _) = w
            .api
            .put_json(
                "/api/uses",
                json!({"use": "speak", "choice": "linggen-cloud"}),
            )
            .await;
        assert_eq!(code, 400, "a voice that is not ready cannot be chosen");
        assert!(
            site.requests().iter().all(|(p, ..)| p != "/api/tts"),
            "the site was asked to read to a non-subscriber"
        );
    }
}

/// The site says today's read-aloud is used up: the line is asked once, the next voice (this Mac's)
/// takes over at once, and no clause after it goes to the site again.
#[tokio::test]
async fn a_refusal_hands_back_to_this_mac_and_the_site_is_not_asked_again() {
    let site = Site::start(Plan::Subscriber, Verdict::Refuse(429, "daily_cap")).await;
    let w = world(&site, true).await;
    assert_eq!(
        w.api.get("/api/uses").await["speak"]["effective"],
        "linggen-cloud"
    );

    // Whether this machine can then speak (a `say`, a local model) is its own fact; the site is the point.
    let _ = w
        .api
        .post_for_bytes("/api/tts", json!({"text": "Hello there, I am here."}))
        .await;
    let asked = |site: &Site| {
        site.requests()
            .iter()
            .filter(|(p, ..)| p == "/api/tts")
            .count()
    };
    assert_eq!(asked(&site), 1, "the line was asked of the site once");

    let _ = w
        .api
        .post_for_bytes("/api/tts", json!({"text": "And another line."}))
        .await;
    assert_eq!(
        asked(&site),
        1,
        "a refused voice is not asked again for a while"
    );
    let uses = w.api.get("/api/uses").await;
    assert_ne!(uses["speak"]["effective"], "linggen-cloud", "{uses}");
    let cloud = uses["speak"]["options"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["id"] == "linggen-cloud")
        .unwrap();
    assert_eq!(cloud["state"], "unavailable");
}

/// Two seconds of a loud tone as a 16 kHz mono 16-bit WAV: sound enough to be a clip worth writing down.
fn spoken_clip() -> Vec<u8> {
    let data: Vec<u8> = (0..32_000)
        .flat_map(|i| {
            (((i as f32 * 220.0 * std::f32::consts::TAU / 16_000.0).sin() * 8_000.0) as i16)
                .to_le_bytes()
        })
        .collect();
    let mut out = b"RIFF".to_vec();
    out.extend((36 + data.len() as u32).to_le_bytes());
    out.extend(b"WAVEfmt ");
    out.extend(16u32.to_le_bytes());
    out.extend(1u16.to_le_bytes());
    out.extend(1u16.to_le_bytes());
    out.extend(16_000u32.to_le_bytes());
    out.extend(32_000u32.to_le_bytes());
    out.extend(2u16.to_le_bytes());
    out.extend(16u16.to_le_bytes());
    out.extend(b"data");
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(data);
    out
}

fn verbatim_request() -> Value {
    json!({
        "wav_b64": base64::Engine::encode(&base64::engine::general_purpose::STANDARD, spoken_clip()),
        "language": "en",
        "verbatim": true,
    })
}

/// A subscriber's `verbatim` request to `/api/stt` goes to the site with the account key, as one WAV
/// and the language named, and the words come back marked as the person's own.
#[tokio::test]
async fn a_subscribers_verbatim_clip_is_written_down_by_linggen_cloud() {
    let site = Site::start(Plan::Subscriber, Verdict::Allow).await;
    let w = world(&site, true).await;
    // The entitlement is read the way the account page reads it, before a clip is sent.
    w.api.get("/api/uses").await;

    let (status, got) = w.api.post_with_status("/api/stt", verbatim_request()).await;
    assert_eq!(status, 200, "{got}");
    assert_eq!(
        (got["text"].as_str(), got["source"].as_str()),
        (Some("I want speak more English."), Some("cloud_verbatim")),
        "{got}"
    );
    let asked: Vec<_> = site
        .requests()
        .into_iter()
        .filter(|(p, ..)| p == "/api/hear")
        .collect();
    assert_eq!(asked.len(), 1, "{asked:?}");
    assert_eq!(asked[0].1, format!("Bearer {ACCOUNT_KEY}"));
    assert_eq!(asked[0].2["content_type"], "audio/wav");
    assert_eq!(
        (asked[0].2["riff"].clone(), asked[0].2["language"].clone()),
        (json!(true), json!("en"))
    );
    assert_eq!(asked[0].2["bytes"], spoken_clip().len());

    // Neither the key nor the words are in the log.
    let log = w.engine.log();
    for secret in [ACCOUNT_KEY, "I want speak more English"] {
        assert!(!log.contains(secret), "the log holds `{secret}`");
    }
}

/// Without a subscription, or signed out, no sound is sent: the page gets a fixed word and keeps the line as it was.
#[tokio::test]
async fn a_verbatim_clip_is_not_sent_for_a_person_who_is_not_a_subscriber() {
    for (plan, signed_in, why) in [
        (Plan::Subscriber, false, "signed_out"),
        (Plan::Free, true, "not_subscribed"),
    ] {
        let site = Site::start(plan, Verdict::Allow).await;
        let w = world(&site, signed_in).await;
        w.api.get("/api/uses").await;
        let (status, got) = w.api.post_with_status("/api/stt", verbatim_request()).await;
        assert_eq!(
            (status, got["error"].as_str(), got["why"].as_str()),
            (503, Some("unavailable"), Some(why)),
            "{got}"
        );
        assert!(got.get("text").is_none(), "{got}");
        assert!(
            site.requests().iter().all(|(p, ..)| p != "/api/hear"),
            "a clip was sent for someone who may not have it written down"
        );
    }
}

/// The site's refusals reach the page as fixed words, and the clip is not kept to be sent again.
#[tokio::test]
async fn the_sites_hearing_refusals_reach_the_page_as_fixed_words() {
    for (code, why, want) in [
        (429, "monthly_cap_exceeded", "cap_reached"),
        (402, "not_subscribed", "not_subscribed"),
        (503, "not_configured", "down"),
    ] {
        let site = Site::start(Plan::Subscriber, Verdict::Refuse(code, why)).await;
        let w = world(&site, true).await;
        w.api.get("/api/uses").await;
        let (status, got) = w.api.post_with_status("/api/stt", verbatim_request()).await;
        assert_eq!(
            (status, got["why"].as_str()),
            (503, Some(want)),
            "{why}: {got}"
        );
    }
}

/// The new site's trial account: the site lets it spend, so it is given a lesson key, the voice and
/// hearing a subscriber is, with no count of lessons anywhere.
#[tokio::test]
async fn a_trial_account_is_given_a_lesson_the_voice_and_hearing() {
    let site = Site::start(Plan::Trial, Verdict::Allow).await;
    let w = world(&site, true).await;

    let listed = w.api.get("/api/live").await;
    assert_eq!(
        listed,
        json!({"providers": [{"id": "alibaba", "ready": true, "via": "linggen_cloud"}], "talk_open": false}),
        "{listed}"
    );
    let (status, got) = w
        .api
        .post_with_status("/api/live/token", json!({"provider": "alibaba"}))
        .await;
    assert_eq!(status, 200, "{got}");
    assert_eq!(got["max_minutes"], 20);
    assert!(
        got.get("lessons_left").is_none(),
        "no count of lessons is given to the page: {got}"
    );

    let uses = w.api.get("/api/uses").await;
    let cloud = uses["speak"]["options"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["id"] == "linggen-cloud")
        .unwrap();
    assert_eq!(cloud["state"], "ready", "{uses}");
    assert_eq!(uses["speak"]["effective"], "linggen-cloud");
    let (status, clip) = w
        .api
        .post_for_bytes("/api/tts", json!({"text": "Hello there, I am here."}))
        .await;
    assert_eq!((status, clip), (200, wav()));

    let (status, got) = w.api.post_with_status("/api/stt", verbatim_request()).await;
    assert_eq!(
        (status, got["source"].as_str()),
        (200, Some("cloud_verbatim")),
        "{got}"
    );
}

/// The new site says the allowance is spent: the page is told which one, the site is not asked, and a spent
/// plan carries when it comes back.
#[tokio::test]
async fn a_spent_allowance_is_told_as_the_fact_it_is_and_the_site_is_not_asked() {
    // (plan, the page's word, hearing's word, the limit named, when it comes back, the lesson's status)
    for (plan, word, heard, limit, resets_at, lesson_status) in [
        (
            Plan::TrialSpent,
            "not_subscribed",
            "not_subscribed",
            Some("trial"),
            None,
            402,
        ),
        (
            Plan::PlanSpent,
            "lessons_used",
            "cap_reached",
            None,
            Some(RESETS_AT),
            429,
        ),
    ] {
        let site = Site::start(plan, Verdict::Allow).await;
        let w = world(&site, true).await;
        let text = |got: &Value, name: &str| got[name].as_str().map(str::to_string);
        let (limit, resets_at) = (limit.map(str::to_string), resets_at.map(str::to_string));

        let listed = w.api.get("/api/live").await;
        let entry = &listed["providers"][0];
        assert_eq!(entry["ready"].as_bool(), Some(false), "{listed}");
        assert_eq!(
            (
                text(entry, "why"),
                text(entry, "limit"),
                text(entry, "resets_at")
            ),
            (Some(word.to_string()), limit.clone(), resets_at.clone()),
            "{listed}"
        );

        let (status, got) = w
            .api
            .post_with_status("/api/live/token", json!({"provider": "alibaba"}))
            .await;
        assert_eq!(status, lesson_status, "{got}");
        assert_eq!(
            (
                text(&got, "error"),
                text(&got, "limit"),
                text(&got, "resets_at")
            ),
            (Some(word.to_string()), limit.clone(), resets_at.clone()),
            "{got}"
        );

        let (status, got) = w.api.post_with_status("/api/stt", verbatim_request()).await;
        assert_eq!(status, 503, "{got}");
        assert_eq!(
            (
                text(&got, "why"),
                text(&got, "limit"),
                text(&got, "resets_at")
            ),
            (Some(heard.to_string()), limit.clone(), resets_at.clone()),
            "{got}"
        );

        let uses = w.api.get("/api/uses").await;
        let cloud = uses["speak"]["options"]
            .as_array()
            .unwrap()
            .iter()
            .find(|o| o["id"] == "linggen-cloud")
            .unwrap();
        assert_eq!(cloud["state"], "unavailable", "{uses}");
        assert!(
            site.requests().is_empty(),
            "the site was asked for what it had already said is spent: {:?}",
            site.requests()
        );
    }
}

/// The new site's refusals name their `limit`: the trial used up, the trial's lesson used, today's limit,
/// this month's allowance. A site that names none (today's) reads as it always did (the tests above).
#[tokio::test]
async fn a_refusal_that_names_its_limit_reaches_the_page_as_that_fact() {
    // A lesson: the page's word, and the trial's limit beside it.
    for (status, code, limit, want_limit) in [
        (402, "not_subscribed", "trial", Some("trial")),
        (
            402,
            "not_subscribed",
            "trial_lessons",
            Some("trial_lessons"),
        ),
        (429, "daily_cap", "day", None),
        (429, "lessons_used", "month", None),
    ] {
        let site = Site::start(Plan::Trial, Verdict::RefuseAt(status, code, limit)).await;
        let w = world(&site, true).await;
        let (got_status, got) = w
            .api
            .post_with_status("/api/live/token", json!({"provider": "alibaba"}))
            .await;
        assert_eq!(
            (got_status, got["error"].as_str(), got["limit"].as_str()),
            (status, Some(code), want_limit),
            "{limit}: {got}"
        );
    }
    // Hearing: the trial used up keeps its word and adds the limit; the day's and the month's are one fixed word.
    for (status, code, limit, want, want_limit) in [
        (
            402,
            "not_subscribed",
            "trial",
            "not_subscribed",
            Some("trial"),
        ),
        (429, "monthly_cap_exceeded", "day", "cap_reached", None),
        (429, "monthly_cap_exceeded", "month", "cap_reached", None),
    ] {
        let site = Site::start(Plan::Trial, Verdict::RefuseAt(status, code, limit)).await;
        let w = world(&site, true).await;
        w.api.get("/api/uses").await;
        let (got_status, got) = w.api.post_with_status("/api/stt", verbatim_request()).await;
        assert_eq!(
            (got_status, got["why"].as_str(), got["limit"].as_str()),
            (503, Some(want), want_limit),
            "{limit}: {got}"
        );
    }
    // Read-aloud: a month's limit hands back to this Mac and is not asked again, as a day's does.
    let site = Site::start(Plan::Trial, Verdict::RefuseAt(429, "daily_cap", "month")).await;
    let w = world(&site, true).await;
    assert_eq!(
        w.api.get("/api/uses").await["speak"]["effective"],
        "linggen-cloud"
    );
    for line in ["Hello there, I am here.", "And another line."] {
        let _ = w
            .api
            .post_for_bytes("/api/tts", json!({"text": line}))
            .await;
    }
    let asked = site
        .requests()
        .iter()
        .filter(|(p, ..)| p == "/api/tts")
        .count();
    assert_eq!(
        asked, 1,
        "a spent month is asked once, then left alone for a while"
    );
}

/// A cascade talk's ear and voice are granted by role from Linggen Cloud,
/// the voice named for the page; what the page says its sockets used is
/// forwarded to the site with the engine's own model for the role, only for
/// roles Linggen Cloud paid; a bad sum is refused and nothing goes on.
#[tokio::test]
async fn a_cascade_talks_ear_and_voice_are_granted_by_role_and_their_use_reported() {
    let site = Site::start(Plan::Subscriber, Verdict::Allow).await;
    let w = world(&site, true).await;
    let grant = |role: &'static str| {
        let w = &w;
        async move {
            let (status, got) = w
                .api
                .post_with_status(
                    "/api/live/token",
                    json!({"provider": "alibaba", "role": role}),
                )
                .await;
            assert_eq!(status, 200, "{got}");
            got
        }
    };
    let hear = grant("hear").await;
    assert_eq!(
        (&hear["role"], &hear["model"]),
        (&json!("hear"), &json!("qwen3-asr-flash-realtime")),
        "{hear}"
    );
    assert!(hear.get("voice").is_none(), "{hear}");
    let speak = grant("speak").await;
    assert_eq!(
        (&speak["role"], &speak["model"], &speak["voice"]),
        (
            &json!("speak"),
            &json!("qwen-audio-3.1-tts-flash"),
            &json!("longanqian_v3.1")
        ),
        "{speak}"
    );
    let (status, got) = w
        .api
        .post_with_status(
            "/api/live/token",
            json!({"provider": "alibaba", "role": "sing"}),
        )
        .await;
    assert_eq!(status, 400, "{got}");

    let sid = w
        .api
        .create_session(json!({"title": "Chat", "project_root": w.work()}))
        .await;
    let (status, opened) = w
        .api
        .post_with_status(
            "/api/live/open",
            json!({"session_id": sid, "mode": "cascade"}),
        )
        .await;
    assert_eq!(status, 200, "{opened}");
    let talk = opened["talk"].as_str().unwrap().to_string();
    let used = json!([
        {"role": "hear", "sequence": 0, "usage": {"seconds": 12}},
        {"role": "speak", "sequence": 3, "usage": {"characters": 300}},
        {"role": "talk", "sequence": 0, "usage": {"text_in": 9, "audio_in": 0, "text_out": 0, "audio_out": 0}},
    ]);
    let next = json!({"session_id": sid, "talk": talk, "after": 0, "usage": used});
    let (status, _) = w.api.post_with_status("/api/live/next", next).await;
    assert_eq!(status, 200);
    let reported = || -> Vec<Value> {
        site.requests()
            .into_iter()
            .filter(|(p, ..)| p == "/api/live/usage")
            .map(|(_, key, body)| {
                assert_eq!(key, format!("Bearer {ACCOUNT_KEY}"));
                body
            })
            .collect()
    };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while reported().len() < 2 && std::time::Instant::now() < deadline {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    let mut got = reported();
    got.sort_by_key(|b| b["role"].as_str().unwrap_or_default().to_string());
    assert_eq!(
        got,
        [
            json!({"talk": talk, "role": "hear", "model": "qwen3-asr-flash-realtime", "sequence": 0, "usage": {"seconds": 12}}),
            json!({"talk": talk, "role": "speak", "model": "qwen-audio-3.1-tts-flash", "sequence": 3, "usage": {"characters": 300}}),
        ],
        "only what Linggen Cloud paid for, with the engine's model"
    );

    let bad = json!({"session_id": sid, "talk": talk, "usage": [{"role": "hear", "sequence": 1, "usage": 3}]});
    let (status, refused) = w.api.post_with_status("/api/live/end", bad).await;
    assert_eq!(
        (status, &refused["error"]),
        (400, &json!("bad_request")),
        "{refused}"
    );
    let next = json!({"session_id": sid, "talk": talk, "after": 0});
    let (_, after) = w.api.post_with_status("/api/live/next", next).await;
    assert_eq!(
        after["ended"], "ended",
        "ended whatever its sums said: {after}"
    );
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert_eq!(reported().len(), 2, "a bad sum goes nowhere");
}
