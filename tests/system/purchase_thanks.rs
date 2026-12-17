//! Ling's thanks for a confirmed purchase on the Mac (`account::purchase`,
//! `server::welcome`; doc/session.md § A confirmed purchase on the Mac): a
//! stand-in for linggen.dev (`LINGGEN_SITE_URL`, loopback; nothing leaves this
//! machine) returns its proof of a paid checkout only to a read that asks for
//! it; a purchase new on this Mac is thanked once, by one hidden Ling turn
//! given the month's facts while a page is in front; one present at the
//! account's first read here, or one without fresh plan facts, is not.

use crate::support::model::Agent;
use crate::support::{text, Setup, World};
use axum::{extract::State, http::HeaderMap, routing::get, Router};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

const ACCOUNT: &str = "u-buyer";
const KEY: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

/// What the stand-in site says, switched by the test.
const NO_PROOF: u8 = 0;
/// The proof, while the plan's facts are still the trial's.
const PROOF_TRIAL: u8 = 1;
/// The proof beside the fresh plan facts.
const PROOF_PLAN: u8 = 2;

#[derive(Clone)]
struct SiteState {
    mode: Arc<AtomicU8>,
    /// Reads that asked for the proof.
    asked: Arc<AtomicUsize>,
}

/// The entitlement as linggen.dev serves it after a paid Stripe checkout: the
/// general reset (the day's) and the monthly reset differ on purpose.
async fn entitlement(State(s): State<SiteState>, headers: HeaderMap) -> axum::Json<Value> {
    let mode = s.mode.load(Ordering::SeqCst);
    let cloud = match mode {
        PROOF_TRIAL => json!({
            "purse": "trial", "may_spend": true, "percent": 20, "resets_at": null, "trial_lessons_left": 1
        }),
        _ => json!({
            "purse": "plan", "may_spend": true, "percent": 40, "resets_at": "2027-01-15T00:00:00Z",
            "trial_lessons_left": null, "month_percent": 12.4, "month_resets_at": "2027-02-01T00:00:00Z", "limit": null
        }),
    };
    let mut ent = json!({
        "developer": false,
        "apps": { "suite": { "status": "active", "current_period_end": 1_802_000_000 } },
        "trial": {}, "usage": {}, "cloud": cloud,
        "plan": { "entitled": true, "status": "active", "current_period_end": 1_802_000_000, "source": "stripe", "manage": null },
    });
    let asks = headers
        .get("x-linggen-purchase")
        .and_then(|v| v.to_str().ok())
        == Some("stripe");
    if asks {
        s.asked.fetch_add(1, Ordering::SeqCst);
    }
    if asks && mode != NO_PROOF {
        ent["purchase"] = json!({
            "key": KEY, "confirmed_at": chrono::Utc::now().timestamp() - 60,
            "product": "linggen_cloud", "covers": ["chat", "live_voice", "read_aloud"]
        });
    }
    axum::Json(ent)
}

struct Site {
    url: String,
    mode: Arc<AtomicU8>,
    asked: Arc<AtomicUsize>,
}

impl Site {
    async fn start(mode: u8) -> Self {
        let state = SiteState {
            mode: Arc::new(AtomicU8::new(mode)),
            asked: Arc::default(),
        };
        let (mode, asked) = (state.mode.clone(), state.asked.clone());
        let app = Router::new()
            .route("/api/entitlement", get(entitlement))
            .with_state(state);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind site");
        let url = format!("http://{}", listener.local_addr().expect("site addr"));
        tokio::spawn(async move { axum::serve(listener, app).await });
        Self { url, mode, asked }
    }

    fn set(&self, mode: u8) {
        self.mode.store(mode, Ordering::SeqCst);
    }

    fn asked(&self) -> usize {
        self.asked.load(Ordering::SeqCst)
    }
}

fn record_path(w: &World) -> std::path::PathBuf {
    w.home.linggen_home().join("purchases/thanks.json")
}

fn record(w: &World) -> Value {
    let text = std::fs::read_to_string(record_path(w)).expect("a purchases record");
    serde_json::from_str(&text).expect("record json")
}

/// An engine signed in to `ACCOUNT` that talks to the stand-in site; `known`:
/// this Mac has read the account's entitlement before (its record is kept,
/// with no purchase in it).
async fn world(url: &str, known: bool) -> World {
    let setup = Setup {
        env: vec![("LINGGEN_SITE_URL", url.to_string())],
        ..Setup::default()
    }
    .script(
        Agent::Ling,
        vec![text(
            "Thank you for subscribing — 88% of this month is yours.",
        )],
    );
    World::start_with_home(setup, |home| {
        let dir = home.linggen_home();
        std::fs::create_dir_all(dir.join("purchases")).expect("home");
        std::fs::write(
            dir.join("account.toml"),
            format!("api_token = \"usr-test-account-key-not-real\"\nuser_id = \"{ACCOUNT}\"\n"),
        )
        .expect("sign in");
        if known {
            let kept = json!({ "v": 1, "owner": ACCOUNT, "kept": {} });
            std::fs::write(dir.join("purchases/thanks.json"), kept.to_string()).expect("record");
        }
    })
    .await
}

/// What only the thanks' kickoff says.
const THANKS: &str = "confirmed their new Linggen Cloud subscription";

/// The model calls a thanks' kickoff opened — scripted or not, so a second
/// thanks past Ling's one scripted reply is still counted — and their text.
fn thanks(w: &World) -> Vec<String> {
    w.model
        .calls()
        .into_iter()
        .map(|c| {
            c.thread()
                .into_iter()
                .map(|(_, t)| t)
                .collect::<Vec<_>>()
                .join("\n")
        })
        .filter(|t| t.contains(THANKS))
        .collect()
}

/// The thanks so far, waiting up to `secs` for at least `n`.
async fn thanks_after(w: &World, n: usize, secs: u64) -> Vec<String> {
    let deadline = Instant::now() + Duration::from_secs(secs);
    while thanks(w).len() < n && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    thanks(w)
}

/// A Linggen page in front (its presence beat).
async fn page_in_front(w: &World) {
    let beat = json!({ "surface": "web", "focused": true, "typing": false, "idle_ms": 0 });
    w.api.post("/api/presence", beat).await;
}

/// The page back in front, and its read of the account on focus: a fresh
/// entitlement read in a new engine.
async fn read_account(w: &World) -> Value {
    page_in_front(w).await;
    w.api.get("/api/account").await
}

#[tokio::test]
async fn a_new_purchase_is_thanked_once_with_the_months_facts() {
    let site = Site::start(PROOF_PLAN).await;
    let mut w = world(&site.url, true).await;
    let account = read_account(&w).await;
    assert!(account["entitlement"]["cloud"].is_object(), "{account}");
    assert!(
        account["entitlement"].get("purchase").is_none(),
        "the page never sees the proof: {account}"
    );
    assert!(site.asked() >= 1, "the engine asked the site for its proof");

    let said = thanks_after(&w, 1, 30).await;
    assert_eq!(said.len(), 1, "one hidden Ling turn");
    assert_eq!(w.model.calls_of(Agent::Ling).len(), 1, "Ling's own turn");
    let kickoff = &said[0];
    assert!(kickoff.contains("[HIDDEN]"), "{kickoff}");
    assert!(kickoff.contains("12% used, 88% left"), "{kickoff}");
    assert!(
        kickoff.contains("starts again on 2027-0"),
        "the monthly reset, not the day's: {kickoff}"
    );
    assert!(
        !kickoff.contains("2027-01-15"),
        "the general reset is not the month's: {kickoff}"
    );
    assert!(
        kickoff.contains("chat, live voice, read-aloud"),
        "{kickoff}"
    );
    for private in [KEY, ACCOUNT, "usr-test-account-key"] {
        assert!(
            !kickoff.contains(private),
            "{private} reached the model: {kickoff}"
        );
    }
    assert_eq!(record(&w)["kept"][KEY]["how"], "thanked");
    // The offline snapshot keeps no proof either.
    let snapshot = std::fs::read_to_string(w.home.linggen_home().join("account-entitlement.json"))
        .unwrap_or_default();
    assert!(!snapshot.contains(KEY), "{snapshot}");

    // A restart reads the proof again: no second thanks.
    let before = site.asked();
    w.engine.restart(&w.home).await;
    read_account(&w).await;
    assert!(site.asked() > before, "the new engine read the site again");
    assert_eq!(
        thanks_after(&w, 2, 5).await.len(),
        1,
        "a purchase is thanked once"
    );
}

/// The engine's own sequence, a restart between reads (each a fresh one):
/// a first read with no proof makes the account's record; a proof with the
/// trial's facts still says nothing and claims nothing; the same proof
/// confirmed with the plan's facts later is thanked once.
#[tokio::test]
async fn a_purchase_after_the_first_read_is_thanked_once_its_facts_arrive() {
    let site = Site::start(NO_PROOF).await;
    let mut w = world(&site.url, false).await;
    read_account(&w).await;
    let r = record(&w);
    assert_eq!(
        (r["owner"].as_str(), r["kept"].as_object().map(|k| k.len())),
        (Some(ACCOUNT), Some(0)),
        "{r}"
    );

    site.set(PROOF_TRIAL);
    let before = site.asked();
    w.engine.restart(&w.home).await;
    read_account(&w).await;
    assert!(site.asked() > before);
    assert_eq!(
        thanks_after(&w, 1, 5).await.len(),
        0,
        "no thanks on a trial's facts"
    );
    assert!(
        record(&w)["kept"].get(KEY).is_none(),
        "not claimed: {}",
        record(&w)
    );

    site.set(PROOF_PLAN);
    w.engine.restart(&w.home).await;
    read_account(&w).await;
    assert_eq!(
        thanks_after(&w, 1, 30).await.len(),
        1,
        "a delayed confirmation, thanked after a restart"
    );
    assert_eq!(record(&w)["kept"][KEY]["how"], "thanked");
}

/// A proof present at the account's first read on this Mac is a purchase made
/// before (an upgrade, a sign-in after buying elsewhere): never thanked.
#[tokio::test]
async fn a_purchase_already_made_at_the_first_read_here_is_not_thanked() {
    let site = Site::start(PROOF_PLAN).await;
    let w = world(&site.url, false).await;
    read_account(&w).await;
    assert!(site.asked() >= 1);
    assert_eq!(thanks_after(&w, 1, 5).await.len(), 0);
    let r = record(&w);
    assert_eq!(r["owner"], ACCOUNT, "{r}");
    assert_eq!(r["kept"][KEY]["how"], "before", "{r}");
}

/// Read while no Linggen page is in front (the engine's own start, say): she
/// waits, and thanks them once a page is.
#[tokio::test]
async fn she_waits_for_a_page_in_front() {
    let site = Site::start(PROOF_PLAN).await;
    let w = world(&site.url, true).await;
    w.api.get("/api/account").await;
    assert!(site.asked() >= 1);
    assert_eq!(
        thanks_after(&w, 1, 5).await.len(),
        0,
        "nobody is there to read it"
    );
    page_in_front(&w).await;
    assert_eq!(
        thanks_after(&w, 1, 40).await.len(),
        1,
        "thanked once a page is in front"
    );
}
