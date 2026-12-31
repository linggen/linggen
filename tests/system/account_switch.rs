//! Changing accounts asks first (`account::arrival`): the web UI's sign-in
//! and `ling account login` go through one decision. A first account and the
//! same account are taken at once; another one waits for a yes, and until
//! then the sign-in here and its data are untouched. linggen.dev is a
//! stand-in on loopback; no browser opens (`LINGGEN_NO_BROWSER`).

use crate::support::home::Home;
use crate::support::process::hermetic_env;
use crate::support::{Setup, World};
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

/// The keys the site was told to revoke, in order.
type Revoked = Arc<Mutex<Vec<String>>>;

fn key(h: &HeaderMap) -> String {
    let sent = h.get("authorization").and_then(|v| v.to_str().ok());
    sent.unwrap_or_default().trim_start_matches("Bearer ").to_string()
}

/// A site that knows the account by its key: `usr_a1` and `usr_a2` are two
/// keys of account `u-a`. It says nothing of `usr_x`.
async fn site() -> (String, Revoked) {
    let revoked = Revoked::default();
    let me = |h: HeaderMap| async move {
        let who = key(&h).trim_start_matches("usr_").chars().next().unwrap_or('x');
        if who == 'x' {
            return (StatusCode::BAD_GATEWAY, Json(Value::Null));
        }
        // A name is the person's own words, markup and all.
        let me = json!({ "id": format!("u-{who}"), "display_name": "Alex <b>", "email": format!("{who}@example.com") });
        (StatusCode::OK, Json(me))
    };
    let app = Router::new()
        .route("/api/auth/me", get(me))
        .route("/api/entitlement", get(|| async { Json(json!({ "apps": {} })) }))
        .route("/api/instances", post(|| async { Json(json!({})) }))
        .route(
            "/api/auth/token",
            delete(|State(r): State<Revoked>, h: HeaderMap| async move {
                r.lock().unwrap().push(key(&h));
                Json(json!({ "ok": true }))
            }),
        )
        .with_state(revoked.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind site");
    let url = format!("http://{}", listener.local_addr().expect("site addr"));
    tokio::spawn(async move { axum::serve(listener, app).await });
    (url, revoked)
}

async fn world() -> (World, Revoked) {
    let (url, revoked) = site().await;
    let setup = Setup { env: vec![("LINGGEN_SITE_URL", url)], ..Setup::default() };
    let signed_out = |home: &Home| {
        let _ = std::fs::remove_file(home.linggen_home().join("account.toml"));
        let _ = std::fs::remove_dir_all(home.linggen_home().join("accounts"));
    };
    (World::start_with_home(setup, signed_out).await, revoked)
}

/// The key in account.toml; none signed out.
fn key_kept(home: &Home) -> Option<String> {
    let text = std::fs::read_to_string(home.linggen_home().join("account.toml")).ok()?;
    let line = text.lines().find(|l| l.starts_with("api_token"))?;
    line.split('"').nth(1).map(str::to_string)
}

/// The sign-in button, then the site's return with `token`: the page shown.
async fn come_back_with(w: &World, token: &str) -> String {
    let started = w.api.post("/api/account/login", json!({})).await;
    let url = url::Url::parse(started["url"].as_str().expect("a sign-in page")).unwrap();
    let state = url.query_pairs().find(|(k, _)| k == "state").expect("its state").1.to_string();
    let back = format!("{}/api/account/callback?state={state}&token={token}", w.engine.base_url());
    reqwest::get(back).await.unwrap().text().await.unwrap()
}

/// Press one of the page's two buttons.
async fn answer(w: &World, page: &str, yes: bool) -> String {
    let id = page.split("name=\"id\" value=\"").nth(1).and_then(|s| s.split('"').next()).expect("a question");
    reqwest::Client::new()
        .post(format!("{}/api/account/switch", w.engine.base_url()))
        .header("content-type", "application/x-www-form-urlencoded")
        .body(format!("id={id}&answer={}", if yes { "yes" } else { "no" }))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap()
}

const ASKED: &str = "/api/account/switch";

#[tokio::test]
async fn another_account_waits_for_a_yes_and_the_same_one_never_asks() {
    let (w, revoked) = world().await;
    let kept = || key_kept(&w.home);

    // A first sign-in, and the same account again with another key.
    assert!(!come_back_with(&w, "usr_a1").await.contains(ASKED), "a first account");
    assert!(!come_back_with(&w, "usr_a2").await.contains(ASKED), "the same account");
    assert_eq!(kept().as_deref(), Some("usr_a2"));

    // Another: asked, by both names, and nothing has changed yet.
    let page = come_back_with(&w, "usr_b1").await;
    assert!(page.contains("Alex &lt;b&gt; (a@example.com)"), "{page}");
    assert!(page.contains("Alex &lt;b&gt; (b@example.com)"), "{page}");
    assert!(!page.contains("Alex <b>"), "a name is never markup: {page}");
    assert_eq!(kept().as_deref(), Some("usr_a2"), "the old sign-in is in use until the yes");
    assert_eq!(w.api.get("/api/account").await["signed_in"], true);

    // No: the old one stays, and the new key is given back.
    answer(&w, &page, false).await;
    assert_eq!(kept().as_deref(), Some("usr_a2"));
    assert_eq!(*revoked.lock().unwrap(), ["usr_b1"]);

    // The page answers once.
    answer(&w, &page, true).await;
    assert_eq!(kept().as_deref(), Some("usr_a2"), "a page already answered says nothing more");

    // Yes: the new one is in, and the old key is given back.
    let page = come_back_with(&w, "usr_b2").await;
    answer(&w, &page, true).await;
    assert_eq!(kept().as_deref(), Some("usr_b2"));
    assert_eq!(*revoked.lock().unwrap(), ["usr_b1", "usr_a2"]);
    // Whose data is whose did not move: the first account is still home.
    let home = std::fs::read_to_string(w.home.linggen_home().join("accounts/home.json")).unwrap();
    assert!(home.contains("u-a"), "{home}");
}

#[tokio::test]
async fn signing_out_does_not_forget_whose_this_computer_was() {
    let (w, _) = world().await;
    come_back_with(&w, "usr_a1").await;
    w.api.post("/api/account/logout", json!({})).await;
    let last = std::fs::read_to_string(w.home.linggen_home().join("accounts/last.json")).unwrap();
    assert!(last.contains("a@example.com") && !last.contains("usr_"), "never the key: {last}");

    let page = come_back_with(&w, "usr_b1").await;
    assert!(page.contains("(a@example.com)"), "{page}");
    assert_eq!(key_kept(&w.home), None, "still signed out until the yes");
    answer(&w, &page, false).await;
    assert_eq!(key_kept(&w.home), None);

    assert!(!come_back_with(&w, "usr_a2").await.contains(ASKED), "the same account, back again");
    assert_eq!(key_kept(&w.home).as_deref(), Some("usr_a2"));
}

/// Signed out by a version that remembered nothing: the home account still
/// stands for whose this computer was, with no name to say.
#[tokio::test]
async fn a_sign_out_from_before_this_is_asked_about_by_the_home_account() {
    let (w, _) = world().await;
    come_back_with(&w, "usr_a1").await;
    w.api.post("/api/account/logout", json!({})).await;
    std::fs::remove_file(w.home.linggen_home().join("accounts/last.json")).unwrap();
    let page = come_back_with(&w, "usr_b1").await;
    assert!(page.contains("was using another account. Switch to"), "{page}");
    answer(&w, &page, false).await;
    assert!(!come_back_with(&w, "usr_a2").await.contains(ASKED), "the home account itself");
}

/// A key whose account cannot be read never takes the place of one that can.
#[tokio::test]
async fn an_account_nobody_can_name_replaces_nothing() {
    let (w, revoked) = world().await;
    come_back_with(&w, "usr_a1").await;
    let page = come_back_with(&w, "usr_x").await;
    assert!(page.contains("Nothing changed here"), "{page}");
    assert_eq!(key_kept(&w.home).as_deref(), Some("usr_a1"));
    assert_eq!(*revoked.lock().unwrap(), ["usr_x"]);
}

/// `ling account login` in `w`'s home, its browser's return played with
/// `token`, `typed` on the terminal: what it printed.
async fn login_in_terminal(w: &World, site: &str, token: &str, typed: &str) -> String {
    let mut env = hermetic_env(&w.home);
    env.push(("LINGGEN_SITE_URL".into(), site.to_string()));
    let mut child = Command::new(env!("CARGO_BIN_EXE_ling"))
        .args(["account", "login"])
        .env_clear()
        .envs(env)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("ling account login");
    let mut out = BufReader::new(child.stdout.take().unwrap());
    let mut said = String::new();
    let link = loop {
        let mut line = String::new();
        assert!(out.read_line(&mut line).unwrap() > 0, "no link: {said}");
        said.push_str(&line);
        if let Some(at) = line.find("http") {
            break url::Url::parse(line[at..].trim()).unwrap();
        }
    };
    let part = |name: &str| link.query_pairs().find(|(k, _)| k == name).unwrap().1.to_string();
    let back = format!("{}?token={token}&state={}", part("callback"), part("state"));
    reqwest::get(back).await.unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let typed = typed.to_string();
    tokio::task::spawn_blocking(move || {
        let _ = stdin.write_all(typed.as_bytes()); // it may not have asked, and be gone
        drop(stdin);
        std::io::Read::read_to_string(&mut out, &mut said).unwrap();
        child.wait().unwrap();
        said
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn the_terminal_asks_the_same_question() {
    let (w, revoked) = world().await;
    let (site, revoked_here) = site().await;
    let _ = revoked;
    let said = login_in_terminal(&w, &site, "usr_a1", "").await;
    assert!(!said.contains("Switch to"), "a first account: {said}");
    w.api.post("/api/account/logout", json!({})).await;

    let said = login_in_terminal(&w, &site, "usr_b1", "\n").await;
    assert!(said.contains("(a@example.com). Switch to Alex <b> (b@example.com)?"), "{said}");
    assert!(said.contains("Nothing changed"), "{said}");
    assert_eq!(key_kept(&w.home), None, "an empty line is no yes");
    let said = login_in_terminal(&w, &site, "usr_b2", "").await;
    assert!(said.contains("Nothing changed"), "no one there to answer: {said}");
    assert_eq!(*revoked_here.lock().unwrap(), ["usr_b1", "usr_b2"]);

    let said = login_in_terminal(&w, &site, "usr_b3", "y\n").await;
    assert!(said.contains("Signed in"), "{said}");
    assert_eq!(key_kept(&w.home).as_deref(), Some("usr_b3"));
}
