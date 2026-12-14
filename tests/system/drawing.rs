//! Drawing a picture (doc/agent-spec.md GenerateImage): Linggen Cloud is the
//! one source. For a signed-in account the site lets spend, the tool is
//! offered; the picture comes from linggen.dev's `/api/image` (a loopback
//! stand-in here, `LINGGEN_SITE_URL`: no request leaves this machine), is kept
//! with the session under a number the answer shows, and dies with the
//! session. A refusal is the tool's result in one line — nothing drawn.

use crate::support::model::Agent;
use crate::support::{text, tool, Setup, World};
use axum::{
    extract::State,
    http::{header, HeaderMap, StatusCode},
    response::IntoResponse,
    routing::{get, post},
    Router,
};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};

pub(crate) const ACCOUNT_KEY: &str = "usr-test-picture-key-not-real";

fn png() -> Vec<u8> {
    let img = image::RgbImage::from_pixel(64, 64, image::Rgb([120, 60, 30]));
    let mut out = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgb8(img)
        .write_to(&mut out, image::ImageFormat::Png)
        .expect("encode png");
    out.into_inner()
}

/// Whose account the stand-in site serves.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Plan {
    /// A subscription (today's entitlement, no `cloud`).
    Subscriber,
    /// A trial the site lets spend: Cloud is usable, but a picture is refused.
    Trial,
}

/// What the stand-in's `/api/image` answers.
#[derive(Clone, Copy)]
pub(crate) enum Answer {
    Picture,
    /// Status, fixed code and the `limit` it names.
    Refuse(u16, &'static str, &'static str),
}

type Seen = Arc<Mutex<Vec<(String, Value)>>>;

/// linggen.dev on loopback: the entitlement read, and `/api/image`, which keeps
/// each request's bearer and body.
pub(crate) struct Cloud {
    pub url: String,
    seen: Seen,
}

async fn entitlement(State((plan, _, _)): State<(Plan, Answer, Seen)>) -> axum::response::Response {
    let ent = match plan {
        Plan::Subscriber => json!({"developer": false, "apps": {"suite": {"status": "active", "current_period_end": null}}, "trial": {}, "usage": {}}),
        Plan::Trial => json!({"developer": false, "apps": {}, "trial": {}, "usage": {},
            "cloud": {"purse": "trial", "may_spend": true, "percent": 20, "resets_at": null, "trial_lessons_left": 1}}),
    };
    axum::Json(ent).into_response()
}

async fn image(
    State((_, answer, seen)): State<(Plan, Answer, Seen)>,
    headers: HeaderMap,
    body: String,
) -> axum::response::Response {
    let bearer = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    seen.lock()
        .unwrap()
        .push((bearer, serde_json::from_str(&body).unwrap_or(Value::Null)));
    match answer {
        Answer::Picture => ([(header::CONTENT_TYPE, "image/png")], png()).into_response(),
        Answer::Refuse(status, code, limit) => (
            StatusCode::from_u16(status).unwrap(),
            axum::Json(json!({"error": code, "limit": limit})),
        )
            .into_response(),
    }
}

impl Cloud {
    pub(crate) async fn start(plan: Plan, answer: Answer) -> Self {
        let seen: Seen = Arc::default();
        let app = Router::new()
            .route("/api/entitlement", get(entitlement))
            .route("/api/image", post(image))
            .with_state((plan, answer, seen.clone()));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind cloud");
        let url = format!("http://{}", listener.local_addr().expect("cloud addr"));
        tokio::spawn(async move { axum::serve(listener, app).await });
        Self { url, seen }
    }

    fn requests(&self) -> Vec<(String, Value)> {
        self.seen.lock().unwrap().clone()
    }

    /// `setup` talking to this site.
    pub(crate) fn setup(&self, setup: Setup) -> Setup {
        let mut setup = setup;
        setup.env.push(("LINGGEN_SITE_URL", self.url.clone()));
        setup
    }
}

/// Sign `w` in as `user` with the account key, and have the engine learn the
/// account's entitlement (as the relay does at sign-in; `/api/uses` here, at once).
pub(crate) async fn sign_in(w: &World, user: &str) {
    let account = format!("api_token = \"{ACCOUNT_KEY}\"\nuser_id = \"{user}\"\n");
    std::fs::write(w.home.linggen_home().join("account.toml"), account).expect("sign in");
    w.api.get("/api/uses").await;
}

const PROMPT: &str = "A coffee machine, flat illustration";

async fn world(
    plan: Plan,
    answer: Answer,
    replies: Vec<crate::support::model::Reply>,
) -> (World, Cloud, String) {
    let cloud = Cloud::start(plan, answer).await;
    let w = World::start(cloud.setup(Setup::default()).script(Agent::Ling, replies)).await;
    sign_in(&w, "u-home").await;
    let root = w.work();
    let sid = w
        .api
        .create_session(json!({"title": "draw", "project_root": root}))
        .await;
    w.turn(&sid, &root, "画一个咖啡机", Agent::Ling).await;
    (w, cloud, sid)
}

#[tokio::test]
async fn a_plain_chat_draws_and_shows_the_picture_by_number() {
    let (w, cloud, sid) = world(
        Plan::Subscriber,
        Answer::Picture,
        vec![
            tool("GenerateImage", json!({"prompt": PROMPT})),
            text("Here it is [turn1image1]."),
        ],
    )
    .await;

    let first = &w.model.calls_of(Agent::Ling)[0];
    assert!(
        first.tool_names().contains(&"GenerateImage".to_string()),
        "not offered"
    );

    // One request to Linggen Cloud, with the account key, naming the prompt and a size only.
    let requests = cloud.requests();
    assert_eq!(requests.len(), 1, "{requests:?}");
    let (auth, body) = &requests[0];
    assert_eq!(auth, &format!("Bearer {ACCOUNT_KEY}"));
    assert_eq!(body, &json!({"prompt": PROMPT, "size": "1024*1024"}));

    // The model read a number and how to show it — no bytes, no address.
    let read = w.model.calls_of(Agent::Ling)[1].text();
    assert!(read.contains("drawn by Linggen Cloud"), "{read}");
    assert!(read.contains(&format!("[turn1image1] {PROMPT}")), "{read}");
    for wire in ["data:image", "/api/sessions/images", "iVBOR"] {
        assert!(!read.contains(wire), "the model read {wire}");
    }

    // The chat resolves the number to the session's kept copy.
    let history = w.api.history(&sid, &w.work()).await;
    let src = history["refs"]["turn1image1"]["src"]
        .as_str()
        .expect("src")
        .to_string();
    let bytes = reqwest::get(format!("{}{src}", w.engine.base_url()))
        .await
        .expect("get picture")
        .bytes()
        .await
        .expect("bytes");
    assert_eq!(
        bytes.as_ref(),
        png().as_slice(),
        "the drawn picture, as drawn"
    );

    // Gone with the session.
    let dir = w.home.linggen_home().join("sessions").join(&sid);
    assert!(dir.join("images").exists());
    w.api
        .delete("/api/sessions/all", json!({"session_id": sid}))
        .await;
    assert!(!dir.exists(), "the drawn picture outlived its session");
    w.assert_all_scripted();
}

/// A trial account may spend on Linggen Cloud, so the tool is offered; the site
/// refuses its picture, and the model reads that in one line.
#[tokio::test]
async fn a_trial_is_told_pictures_need_a_subscription_and_nothing_is_drawn() {
    let (w, cloud, sid) = world(
        Plan::Trial,
        Answer::Refuse(402, "not_subscribed", "trial"),
        vec![
            tool("GenerateImage", json!({"prompt": PROMPT})),
            text("Pictures need a subscription."),
        ],
    )
    .await;

    assert_eq!(cloud.requests().len(), 1);
    let read = w.model.calls_of(Agent::Ling)[1].text();
    assert!(
        read.contains("Drawing pictures needs a Linggen subscription; the free trial does not include them."),
        "{read}"
    );
    let history = w.api.history(&sid, &w.work()).await;
    let refs = history["refs"].as_object().map(|r| r.len()).unwrap_or(0);
    assert_eq!(refs, 0, "a refused picture got a number: {history}");
    let images = w
        .home
        .linggen_home()
        .join("sessions")
        .join(&sid)
        .join("images");
    assert!(!images.exists(), "something was drawn anyway");
    w.assert_all_scripted();
}

/// In an app that keeps its data per account, the app's copy of a picture is
/// the account's whose turn drew it: in its own data folder, at the address
/// its page reads, and nothing in the home account's.
#[tokio::test]
async fn a_picture_drawn_in_an_app_is_kept_with_the_accounts_own_data() {
    let cloud = Cloud::start(Plan::Subscriber, Answer::Picture).await;
    let setup = cloud.setup(Setup::default().setting_off()).script(
        Agent::Ling,
        vec![
            tool("GenerateImage", json!({"prompt": PROMPT, "name": "fox", "shape": "portrait"})),
            text("Here it is."),
        ],
    );
    let w = World::start(setup).await;
    let home = w.home.linggen_home();
    sign_in(&w, "u-home").await;
    let front = "data: per-account\nallowed-tools: [GenerateImage]\napp:\n  launcher: web\n  entry: page.html\n";
    let look = crate::app_index::action("Look", "read", false, "echo look");
    crate::app_index::install_app_with(&w, "easel", "Paints.", front, &look).await;
    std::fs::write(home.join("skills/easel/page.html"), "<p>easel</p>").unwrap();
    assert_eq!(
        w.api.call("GET", "/apps/easel/page.html").await.0,
        200,
        "the home account is latched"
    );

    sign_in(&w, "u-friend").await;
    let sid = w
        .api
        .create_session(json!({"title": "easel", "skill": "easel"}))
        .await;
    w.turn(&sid, "", "Paint a fox.", Agent::Ling).await;
    assert_eq!(cloud.requests()[0].1["size"], "928*1664", "portrait is the tall size");
    let own = home.join("accounts/u-friend/apps/easel/data/pictures/fox.png");
    assert_eq!(std::fs::read(&own).expect("the friend's picture"), png());
    assert!(
        !home.join("skills/easel/data").exists(),
        "nothing in the app's folder"
    );
    let read = w.model.calls_of(Agent::Ling)[1].text();
    assert!(read.contains("/apps/easel/data/pictures/fox.png"), "{read}");
    assert_eq!(
        w.api
            .call("GET", "/apps/easel/data/pictures/fox.png")
            .await
            .0,
        200,
        "its page reads it"
    );
    sign_in(&w, "u-home").await;
    assert_eq!(
        w.api
            .call("GET", "/apps/easel/data/pictures/fox.png")
            .await
            .0,
        404,
        "the home account has none"
    );
    w.assert_all_scripted();
}

/// A Mac already signed in when the engine starts learns the account's
/// entitlement by itself (the relay, at each sign-in and boot): GenerateImage
/// is offered with no page having asked `/api/uses` or `/api/account`.
#[tokio::test]
async fn a_mac_signed_in_at_start_is_offered_drawing_without_a_page() {
    let cloud = Cloud::start(Plan::Subscriber, Answer::Picture).await;
    let w = World::start_with_home(cloud.setup(Setup::default()), |home| {
        std::fs::create_dir_all(home.linggen_home()).expect("home");
        let account = format!("api_token = \"{ACCOUNT_KEY}\"\nuser_id = \"u-home\"\n");
        std::fs::write(home.linggen_home().join("account.toml"), account).expect("sign in");
    })
    .await;
    let root = w.work();
    let sid = w
        .api
        .create_session(json!({"title": "draw", "project_root": root}))
        .await;
    let started = std::time::Instant::now();
    loop {
        let e = w.api.export(&sid, "ling", &root).await;
        let offered = e["tools"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|t| t["name"] == "GenerateImage" || t["function"]["name"] == "GenerateImage");
        if offered {
            break;
        }
        assert!(
            started.elapsed() < std::time::Duration::from_secs(20),
            "not offered without a page: {}",
            e["system_prompt"].as_str().unwrap_or("")
        );
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
    w.assert_all_scripted();
}
