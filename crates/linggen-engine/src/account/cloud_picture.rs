//! Linggen Cloud's pictures — the one way the engine draws (`GenerateImage`,
//! `crate::pictures`): `POST /api/image {prompt, size}` on linggen.dev with the
//! account key, answered with PNG bytes. The site holds the provider's key and
//! names the model (`qwen-image-3.0`); a picture is a subscriber's, priced from
//! the account's one allowance (linggensite `doc/entitlement-spec.md` item 5).
//!
//! Nothing here logs a token, a key or a prompt: a refusal is one of
//! [`Refused`]'s fixed lines, read from the site's own fixed error codes.

use super::{http, resolve_token, site_url, CloudVerdict};
use serde_json::{json, Value};
use std::time::Duration;

/// The model the site draws with (written last on its side, `cloudPicture.ts`).
pub const PICTURE_MODEL: &str = "qwen-image-3.0";

/// The longest prompt the site takes, in characters (the same number as
/// `MAX_PROMPT_CHARS` in linggensite `cloudPicture.ts`, which decides).
pub const MAX_PROMPT_CHARS: usize = 2000;

/// The site waits up to 90 s on the service and 30 s on the picture's download.
const DRAW_TIMEOUT: Duration = Duration::from_secs(150);

/// The sizes the site draws, width*height in its own spelling.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Size {
    Square,
    Portrait,
    Landscape,
}

impl Size {
    fn wire(self) -> &'static str {
        match self {
            Size::Square => "1024*1024",
            Size::Portrait => "928*1664",
            Size::Landscape => "1664*928",
        }
    }
}

/// Why a picture was not drawn. Each has one line the model passes on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// No account key on this machine, or the site refused it.
    SignedOut,
    /// No plan: a trial account, or none (402).
    NotSubscribed,
    /// Today's pictures are drawn (429, `limit` day).
    DailyCap,
    /// The plan's allowance is used up (429, `limit` month).
    AllowanceUsed,
    /// The prompt is longer than the site takes.
    TooLong,
    /// The service's content check declined the prompt (422).
    ContentRefused,
    /// The site or the service behind it is failing.
    Down,
    /// The site could not be reached in time.
    Unreachable,
    /// The site answered something this engine cannot use.
    BadAnswer,
}

impl Refused {
    /// How the site's answer reads: its status, its fixed code, its `limit`.
    fn from_site(status: u16, code: &str, limit: &str) -> Refused {
        match (status, code, limit) {
            (401, _, _) => Refused::SignedOut,
            (402, _, _) => Refused::NotSubscribed,
            (429, _, "month") => Refused::AllowanceUsed,
            (429, _, _) => Refused::DailyCap,
            (400, "too_long", _) => Refused::TooLong,
            (422, _, _) => Refused::ContentRefused,
            (400..=499, _, _) => Refused::BadAnswer,
            _ => Refused::Down,
        }
    }

    /// The line the model is told, at most 20 words.
    pub fn line(self) -> &'static str {
        match self {
            Refused::SignedOut => "Drawing pictures needs a Linggen sign-in with a subscription.",
            Refused::NotSubscribed => "Drawing pictures needs a Linggen subscription; the free trial does not include them.",
            Refused::DailyCap => "Today's pictures are used up. Try again tomorrow.",
            Refused::AllowanceUsed => "Linggen Cloud's allowance is used up for now.",
            Refused::TooLong => "The prompt is too long to draw: keep it under 2,000 characters.",
            Refused::ContentRefused => "Linggen Cloud declined to draw this prompt.",
            Refused::Down => "Linggen Cloud's drawing is down. Try again soon.",
            Refused::Unreachable => "Linggen Cloud could not be reached.",
            Refused::BadAnswer => "Linggen Cloud could not draw this picture.",
        }
    }
}

/// Whether a picture can be asked for now — read from disk and memory, no
/// network, as read-aloud's `speech_usable` is: signed in and allowed to spend,
/// as far as this machine knows. `Err` is the line for what is missing. A trial
/// reads usable here; the site refuses its picture ([`Refused::NotSubscribed`]).
pub fn usable() -> Result<(), &'static str> {
    if resolve_token().is_none() {
        return Err("not signed in to Linggen");
    }
    match super::cloud_verdict_known() {
        CloudVerdict::Usable => Ok(()),
        CloudVerdict::TrialUsed => {
            Err("the free trial is used up and pictures need a subscription")
        }
        CloudVerdict::AllowanceUsed => Err("Linggen Cloud's allowance is used up for now"),
        CloudVerdict::NoPlan => Err("no Linggen subscription"),
    }
}

/// One picture of `prompt` at `size`: PNG bytes.
pub async fn draw(prompt: &str, size: Size) -> Result<Vec<u8>, Refused> {
    let key = resolve_token().map(|(t, _)| t).ok_or(Refused::SignedOut)?;
    let drawn = draw_at(&site_url(), &key, prompt, size).await;
    if drawn == Err(Refused::SignedOut) {
        super::note_token_rejected(&key);
    }
    drawn
}

/// [`draw`] at the site `base` with the account key `key`.
async fn draw_at(base: &str, key: &str, prompt: &str, size: Size) -> Result<Vec<u8>, Refused> {
    if prompt.chars().count() > MAX_PROMPT_CHARS {
        return Err(Refused::TooLong);
    }
    let resp = http()
        .post(format!("{base}/api/image"))
        .bearer_auth(key)
        .timeout(DRAW_TIMEOUT)
        .json(&json!({ "prompt": prompt, "size": size.wire() }))
        .send()
        .await
        .map_err(|_| Refused::Unreachable)?;
    let status = resp.status().as_u16();
    if !(200..300).contains(&status) {
        let body: Value = resp.json().await.unwrap_or_default();
        let word = |name: &str| {
            body.get(name)
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string()
        };
        return Err(Refused::from_site(status, &word("error"), &word("limit")));
    }
    let png = resp.bytes().await.map_err(|_| Refused::Unreachable)?;
    if !png.starts_with(&[0x89, b'P', b'N', b'G']) {
        return Err(Refused::BadAnswer);
    }
    Ok(png.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{http::HeaderMap, http::StatusCode, response::IntoResponse, routing::post, Router};
    use std::sync::{Arc, Mutex};

    const PNG: &[u8] = &[0x89, b'P', b'N', b'G', 13, 10, 26, 10, 1, 2, 3];

    /// The site's refusals, as cloudPurse.ts and cloudPicture.ts send them.
    #[test]
    fn the_sites_refusals_read_as_one_line_each() {
        for (status, code, limit, want) in [
            (401, "Unauthorized", "", Refused::SignedOut),
            (402, "not_subscribed", "trial", Refused::NotSubscribed),
            (429, "daily_cap", "day", Refused::DailyCap),
            (429, "daily_cap", "month", Refused::AllowanceUsed),
            (400, "too_long", "", Refused::TooLong),
            (400, "bad_prompt", "", Refused::BadAnswer),
            (400, "bad_size", "", Refused::BadAnswer),
            (422, "content_refused", "", Refused::ContentRefused),
            (502, "provider_down", "", Refused::Down),
            (503, "not_configured", "", Refused::Down),
        ] {
            assert_eq!(
                Refused::from_site(status, code, limit),
                want,
                "{status} {code} {limit}"
            );
        }
    }

    #[test]
    fn every_line_is_at_most_twenty_words() {
        for why in [
            Refused::SignedOut,
            Refused::NotSubscribed,
            Refused::DailyCap,
            Refused::AllowanceUsed,
            Refused::TooLong,
            Refused::ContentRefused,
            Refused::Down,
            Refused::Unreachable,
            Refused::BadAnswer,
        ] {
            let line = why.line();
            assert!(line.split_whitespace().count() <= 20, "{line}");
            assert!(!line.contains('\n'), "{line}");
        }
    }

    #[test]
    fn the_three_sizes_are_the_sites() {
        assert_eq!(
            [Size::Square, Size::Portrait, Size::Landscape].map(Size::wire),
            ["1024*1024", "928*1664", "1664*928"]
        );
    }

    type Seen = Arc<Mutex<Vec<(String, Value)>>>;

    /// A stand-in for linggen.dev's `/api/image` on loopback: answers `status`
    /// with `body`, keeping each request's bearer and body.
    async fn site(status: u16, body: Vec<u8>) -> (String, Seen) {
        let seen: Seen = Arc::default();
        let kept = seen.clone();
        let answer = move |headers: HeaderMap, asked: String| {
            let (kept, body) = (kept.clone(), body.clone());
            async move {
                let bearer = headers
                    .get("authorization")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("");
                kept.lock().unwrap().push((
                    bearer.to_string(),
                    serde_json::from_str(&asked).unwrap_or_default(),
                ));
                let kind = if status == 200 {
                    "image/png"
                } else {
                    "application/json"
                };
                (
                    StatusCode::from_u16(status).unwrap(),
                    [("content-type", kind)],
                    body,
                )
                    .into_response()
            }
        };
        let app = Router::new().route("/api/image", post(answer));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await });
        (url, seen)
    }

    #[tokio::test]
    async fn a_picture_is_asked_with_the_account_key_the_prompt_and_a_size() {
        let (url, seen) = site(200, PNG.to_vec()).await;
        let png = draw_at(&url, "usr-key", "a fox", Size::Landscape)
            .await
            .unwrap();
        assert_eq!(png, PNG);
        let seen = seen.lock().unwrap().clone();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].0, "Bearer usr-key");
        assert_eq!(
            seen[0].1,
            json!({"prompt": "a fox", "size": "1664*928"}),
            "the model is the site's to name"
        );
    }

    #[tokio::test]
    async fn a_refusal_comes_back_as_its_fixed_case() {
        let (url, _) = site(
            402,
            br#"{"error":"not_subscribed","limit":"trial"}"#.to_vec(),
        )
        .await;
        assert_eq!(
            draw_at(&url, "k", "a fox", Size::Square).await,
            Err(Refused::NotSubscribed)
        );
        let (url, _) = site(422, br#"{"error":"content_refused"}"#.to_vec()).await;
        assert_eq!(
            draw_at(&url, "k", "a fox", Size::Square).await,
            Err(Refused::ContentRefused)
        );
        let (url, _) = site(200, b"<html>not a picture</html>".to_vec()).await;
        assert_eq!(
            draw_at(&url, "k", "a fox", Size::Square).await,
            Err(Refused::BadAnswer)
        );
        assert_eq!(
            draw_at("http://127.0.0.1:9", "k", "a fox", Size::Square).await,
            Err(Refused::Unreachable)
        );
    }

    #[tokio::test]
    async fn a_prompt_past_the_sites_limit_is_not_sent() {
        let (url, seen) = site(200, PNG.to_vec()).await;
        let long = "墨".repeat(MAX_PROMPT_CHARS + 1);
        assert_eq!(
            draw_at(&url, "k", &long, Size::Square).await,
            Err(Refused::TooLong)
        );
        assert!(seen.lock().unwrap().is_empty());
        assert!(
            draw_at(&url, "k", &"墨".repeat(MAX_PROMPT_CHARS), Size::Square)
                .await
                .is_ok()
        );
    }

    /// Lock: this module logs nothing, so no key or prompt can reach a log.
    #[test]
    fn nothing_here_logs() {
        let code = include_str!("cloud_picture.rs");
        let production = &code[..code.find("#[cfg(test)]").unwrap()];
        for word in [
            "tracing::",
            "info!",
            "warn!",
            "error!",
            "debug!",
            "println!",
        ] {
            assert!(
                !production.contains(word),
                "cloud_picture.rs may not use `{word}`"
            );
        }
    }
}
