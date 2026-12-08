//! Linggen Cloud's voice — the uses the account's allowance pays for besides chat:
//! a talk's keys, one per role (`POST /api/live/token`), what a talk's
//! sockets used (`POST /api/live/usage`, [`report_usage`]), reading aloud
//! (`POST /api/tts`) and verbatim hearing (`POST /api/hear`), all on
//! linggen.dev with the account key.
//!
//! "Linggen Cloud" means WHO PAYS (Linggen's keys), not the path the traffic
//! takes: a live lesson's sound goes straight from the device to the provider
//! with a short-lived key this module asks the site for; read-aloud text goes
//! through the site, and so is a clip written down word for word. This is the
//! one module that talks to linggen.dev for any of them; `live.rs`, the TTS
//! source and `/api/stt`'s verbatim form ask here and name no URL.
//!
//! Nothing here logs a token, a key or a text: a refusal is one of [`Denied`]'s
//! fixed words, read from the site's own fixed error codes.

use super::{http, resolve_token, site_url, CloudVerdict};
use crate::util::LockExt;
use serde_json::{json, Value};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// The read-aloud model and voice Linggen Cloud offers (its card's line,
/// `providers_view::cloud_uses`), and the site writes them last on its side (`cloudTts.ts`). Yinyue's voice.
pub const SPEECH_MODEL: &str = "qwen3-tts-flash";
pub const SPEECH_VOICE: &str = "Serena";

/// Why Linggen Cloud's voice was not given. A fixed word each.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Denied {
    /// No account key on this machine, or the site refused it.
    SignedOut,
    /// Signed in, but no plan and no trial that can spend.
    NotSubscribed,
    /// The free trial is used up (the site's `limit: trial`).
    TrialUsed,
    /// The trial's one live lesson is used (`limit: trial_lessons`).
    TrialLessonUsed,
    /// Today's read-aloud, hearing or live keys are used up (`limit: day`).
    DailyCap,
    /// The allowance is used up (`limit: month`, or a plan the site says may
    /// not spend). The site's wire word for it is still `lessons_used`.
    AllowanceUsed,
    /// The site or the provider behind it is failing.
    Down,
    /// The site could not be reached in time.
    Unreachable,
    /// The site answered something this engine cannot use.
    BadAnswer,
}

impl Denied {
    /// How the site's answer reads: its status, its fixed code and, from a
    /// site that sends one, its `limit`. The `limit` decides where it names the
    /// case; without it (today's site) the status and code decide, as they always did.
    fn from_site(status: u16, code: &str, limit: &str) -> Denied {
        match (status, code, limit) {
            (401, _, _) => Denied::SignedOut,
            (402, _, "trial") => Denied::TrialUsed,
            (402, _, "trial_lessons") => Denied::TrialLessonUsed,
            (402, _, _) => Denied::NotSubscribed,
            (429, _, "month") => Denied::AllowanceUsed,
            (429, _, "day") => Denied::DailyCap,
            (429, "lessons_used", _) => Denied::AllowanceUsed,
            (429, _, _) => Denied::DailyCap,
            (400..=499, _, _) => Denied::BadAnswer,
            _ => Denied::Down,
        }
    }

    /// The fixed word a page reads for a refusal (`why` on a refused hearing).
    /// A trial's refusals keep the word an old page knows (`not_subscribed`);
    /// [`Denied::limit`] says which one it was.
    pub fn word(self) -> &'static str {
        match self {
            Denied::SignedOut => "signed_out",
            Denied::NotSubscribed | Denied::TrialUsed | Denied::TrialLessonUsed => "not_subscribed",
            Denied::DailyCap | Denied::AllowanceUsed => "cap_reached",
            Denied::Down => "down",
            Denied::Unreachable => "unreachable",
            Denied::BadAnswer => "bad_answer",
        }
    }

    /// Which trial refusal it was, beside [`Denied::word`]: `trial` (the trial's
    /// allowance is used up) or `trial_lessons` (its one lesson is). None for the rest.
    pub fn limit(self) -> Option<&'static str> {
        match self {
            Denied::TrialUsed => Some("trial"),
            Denied::TrialLessonUsed => Some("trial_lessons"),
            Denied::SignedOut
            | Denied::NotSubscribed
            | Denied::DailyCap
            | Denied::AllowanceUsed
            | Denied::Down
            | Denied::Unreachable
            | Denied::BadAnswer => None,
        }
    }

    /// Why a clip was not written down, in words for the person (at most 20).
    pub fn hearing_reason(self) -> &'static str {
        match self {
            Denied::SignedOut => {
                "Sign in to Linggen Cloud to have your words written down exactly."
            }
            Denied::NotSubscribed => {
                "Writing your words down exactly needs a Linggen subscription."
            }
            Denied::TrialUsed => "Your free trial is used up for now.",
            Denied::TrialLessonUsed => "Your free trial's live lesson is used.",
            Denied::DailyCap | Denied::AllowanceUsed => {
                "Linggen Cloud's allowance is used up for now."
            }
            Denied::Down => "Linggen Cloud's hearing is down. Try again soon.",
            Denied::Unreachable => "Linggen Cloud could not be reached.",
            Denied::BadAnswer => "Linggen Cloud could not take this clip.",
        }
    }

    /// How long reading aloud stops asking the site after this, so a line of
    /// many clauses is not many refused calls: the local voice speaks meanwhile.
    fn cool_off(self) -> Duration {
        match self {
            Denied::DailyCap | Denied::AllowanceUsed => Duration::from_secs(3600),
            Denied::SignedOut
            | Denied::NotSubscribed
            | Denied::TrialUsed
            | Denied::TrialLessonUsed => Duration::from_secs(600),
            Denied::Down | Denied::Unreachable | Denied::BadAnswer => Duration::from_secs(120),
        }
    }
}

/// What the site gave for one live lesson: the socket address WITH the short
/// key in it, the key, when it ends, and the lesson's length cap.
pub struct Grant {
    pub ws_url: String,
    pub token: String,
    pub expires: String,
    pub max_minutes: Option<u32>,
    pub lessons_left: Option<u32>,
}

static SPEECH_COOL_OFF: Mutex<Option<Instant>> = Mutex::new(None);

/// Sign-out drops the cool-off: the next account starts clean.
pub(crate) fn forget() {
    *SPEECH_COOL_OFF.lock_ok() = None;
}

fn cooling_off() -> bool {
    SPEECH_COOL_OFF
        .lock_ok()
        .is_some_and(|until| Instant::now() < until)
}

/// Whether Linggen Cloud's read-aloud can be asked for now — a fact read from
/// disk and memory, no network: signed in, allowed to spend as far as this
/// machine knows (`account::cloud_verdict_known`), and not cooling off after a
/// refusal. `Source::readiness` and the status route use it, so they start nothing.
pub fn speech_usable() -> bool {
    super::cloud_verdict_known() == CloudVerdict::Usable && !cooling_off()
}

/// Whether a live key can be asked for now: signed in and allowed to spend, as
/// far as this machine knows. Its limits are the site's to say when asked.
pub fn live_usable() -> bool {
    super::cloud_verdict_known() == CloudVerdict::Usable
}

fn token() -> Result<String, Denied> {
    resolve_token().map(|(t, _)| t).ok_or(Denied::SignedOut)
}

/// A refusal read: the site's fixed error code, and its `limit` where it names
/// one (a site that does not leaves it empty), as [`Denied::from_site`] reads them.
async fn denied_of(resp: reqwest::Response) -> Denied {
    let status = resp.status().as_u16();
    let body: Value = resp.json().await.unwrap_or_default();
    let word = |name: &str| {
        body.get(name)
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    };
    Denied::from_site(status, &word("error"), &word("limit"))
}

/// A talk's key for `provider` in `role` (`talk`, `hear`, `speak`; the
/// engine's own provider id and role word, which the site names the same
/// way). The answer is the engine's own grant shape.
pub async fn live_grant(provider: &str, role: &str) -> Result<Grant, Denied> {
    let key = token()?;
    let resp = http()
        .post(format!("{}/api/live/token", site_url()))
        .bearer_auth(&key)
        .json(&json!({ "provider": provider, "role": role }))
        .send()
        .await
        .map_err(|_| Denied::Unreachable)?;
    let status = resp.status().as_u16();
    if status == 401 {
        super::note_token_rejected(&key);
    }
    if !(200..300).contains(&status) {
        return Err(denied_of(resp).await);
    }
    let answer: Value = resp.json().await.map_err(|_| Denied::BadAnswer)?;
    read_grant(&answer, provider, role).ok_or(Denied::BadAnswer)
}

/// The grant in the site's answer, when it is for `provider` (and `role`,
/// when the site names one) and its socket is a secure one.
fn read_grant(answer: &Value, provider: &str, role: &str) -> Option<Grant> {
    let text = |name: &str| {
        answer
            .get(name)
            .and_then(Value::as_str)
            .filter(|t| !t.is_empty())
            .map(str::to_string)
    };
    let count = |name: &str| {
        answer
            .get(name)
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok())
    };
    if text("provider")? != provider || text("role").is_some_and(|named| named != role) {
        return None;
    }
    let ws_url = text("ws_url").filter(|u| u.starts_with("wss://"))?;
    Some(Grant {
        ws_url,
        token: text("token")?,
        expires: text("expires")?,
        max_minutes: count("max_minutes"),
        lessons_left: count("lessons_left"),
    })
}

/// The largest usage report forwarded: a few sums, never a transcript.
pub const MAX_USAGE_BYTES: usize = 4 * 1024;

/// What one socket of a talk used, as its page summed it — forwarded to
/// linggen.dev (`POST /api/live/usage {talk, role, model, usage}`), which
/// prices it and draws it from the account's allowance. The one engine
/// caller is `server::live_talk::usage`, and only for a role Linggen Cloud
/// paid for (`live::cloud_paid`). `usage` is the provider's own fields
/// (tokens, seconds heard, characters read), at most [`MAX_USAGE_BYTES`].
pub async fn report_usage(
    talk: &str,
    role: &str,
    model: &str,
    sequence: u64,
    usage: &Value,
) -> Result<(), Denied> {
    let key = token()?;
    let resp = http()
        .post(format!("{}/api/live/usage", site_url()))
        .bearer_auth(&key)
        .timeout(Duration::from_secs(10))
        .json(&json!({ "talk": talk, "role": role, "model": model, "sequence": sequence, "usage": usage }))
        .send()
        .await
        .map_err(|_| Denied::Unreachable)?;
    let status = resp.status().as_u16();
    if status == 401 {
        super::note_token_rejected(&key);
    }
    match (200..300).contains(&status) {
        true => Ok(()),
        false => Err(denied_of(resp).await),
    }
}

/// `text` read aloud in Yinyue's Cloud voice: one WAV clip. One line of at most
/// 600 characters (the site's limit); the caller cuts a long line into clauses.
/// After a refusal this returns it at once for a while (`cool_off`) instead of
/// asking again.
pub async fn speak(text: &str) -> Result<Vec<u8>, Denied> {
    let result = speak_once(text).await;
    if let Err(why) = result {
        *SPEECH_COOL_OFF.lock_ok() = Some(Instant::now() + why.cool_off());
    }
    result
}

async fn speak_once(text: &str) -> Result<Vec<u8>, Denied> {
    let key = token()?;
    let resp = http()
        .post(format!("{}/api/tts", site_url()))
        .bearer_auth(&key)
        .timeout(Duration::from_secs(20))
        .json(&json!({ "text": text }))
        .send()
        .await
        .map_err(|_| Denied::Unreachable)?;
    let status = resp.status().as_u16();
    if status == 401 {
        super::note_token_rejected(&key);
    }
    if !(200..300).contains(&status) {
        return Err(denied_of(resp).await);
    }
    let wav = resp.bytes().await.map_err(|_| Denied::Unreachable)?;
    // The clips are joined by their decoded samples later; a body that is not a WAV is no clip.
    if wav.len() < 12 || &wav[..4] != b"RIFF" {
        return Err(Denied::BadAnswer);
    }
    Ok(wav.to_vec())
}

/// One clip of a person's speech (a WAV, 16 kHz mono, at most a minute) written
/// down word for word by Linggen Cloud's recogniser: the text, mistakes kept.
/// `language` is a language code, or empty to tell the recogniser nothing. The
/// sound goes only to the site, only for this call, and is not kept here.
/// Asked only when this machine knows the account may spend on Linggen Cloud,
/// so a person who may not has no sound sent.
pub async fn hear(wav: &[u8], language: &str) -> Result<String, Denied> {
    let key = token()?;
    match super::cloud_verdict_known() {
        CloudVerdict::Usable => {}
        CloudVerdict::TrialUsed => return Err(Denied::TrialUsed),
        CloudVerdict::AllowanceUsed => return Err(Denied::AllowanceUsed),
        CloudVerdict::NoPlan => return Err(Denied::NotSubscribed),
    }
    let mut request = http()
        .post(format!("{}/api/hear", site_url()))
        .bearer_auth(&key)
        .timeout(Duration::from_secs(60))
        .header("content-type", "audio/wav")
        .body(wav.to_vec());
    if !language.is_empty() {
        request = request.query(&[("language", language)]);
    }
    let resp = request.send().await.map_err(|_| Denied::Unreachable)?;
    let status = resp.status().as_u16();
    if status == 401 {
        super::note_token_rejected(&key);
    }
    if !(200..300).contains(&status) {
        return Err(denied_of(resp).await);
    }
    let answer: Value = resp.json().await.map_err(|_| Denied::BadAnswer)?;
    answer
        .get("text")
        .and_then(Value::as_str)
        .map(|text| text.trim().to_string())
        .ok_or(Denied::BadAnswer)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Today's site names no `limit`: its refusals read as they always did.
    #[test]
    fn the_sites_answer_reads_as_one_fixed_word() {
        assert_eq!(Denied::from_site(401, "", ""), Denied::SignedOut);
        assert_eq!(
            Denied::from_site(402, "not_subscribed", ""),
            Denied::NotSubscribed
        );
        assert_eq!(
            Denied::from_site(429, "lessons_used", ""),
            Denied::AllowanceUsed
        );
        assert_eq!(Denied::from_site(429, "daily_cap", ""), Denied::DailyCap);
        assert_eq!(Denied::from_site(429, "anything", ""), Denied::DailyCap);
        assert_eq!(
            Denied::from_site(429, "monthly_cap_exceeded", ""),
            Denied::DailyCap,
            "no limit: as before"
        );
        assert_eq!(Denied::from_site(400, "too_long", ""), Denied::BadAnswer);
        assert_eq!(Denied::from_site(502, "key_refused", ""), Denied::Down);
        assert_eq!(Denied::from_site(503, "not_configured", ""), Denied::Down);
    }

    /// A site that names the `limit` is read by it, for each of the four cases and
    /// each route's codes; a limit this engine does not know is ignored.
    #[test]
    fn a_named_limit_says_which_allowance_was_spent() {
        // live lesson
        assert_eq!(
            Denied::from_site(402, "not_subscribed", "trial"),
            Denied::TrialUsed
        );
        assert_eq!(
            Denied::from_site(402, "not_subscribed", "trial_lessons"),
            Denied::TrialLessonUsed
        );
        assert_eq!(
            Denied::from_site(429, "lessons_used", "month"),
            Denied::AllowanceUsed
        );
        assert_eq!(Denied::from_site(429, "daily_cap", "day"), Denied::DailyCap);
        // read-aloud: the day's cap or the month's, under one code
        assert_eq!(
            Denied::from_site(429, "daily_cap", "month"),
            Denied::AllowanceUsed
        );
        // hearing
        assert_eq!(
            Denied::from_site(402, "not_subscribed", "trial"),
            Denied::TrialUsed
        );
        assert_eq!(
            Denied::from_site(429, "monthly_cap_exceeded", "day"),
            Denied::DailyCap
        );
        assert_eq!(
            Denied::from_site(429, "monthly_cap_exceeded", "month"),
            Denied::AllowanceUsed
        );
        // an unknown limit changes nothing
        assert_eq!(
            Denied::from_site(402, "not_subscribed", "later"),
            Denied::NotSubscribed
        );
        assert_eq!(
            Denied::from_site(429, "lessons_used", "later"),
            Denied::AllowanceUsed
        );
        // a limit does not turn a failure into a refusal
        assert_eq!(Denied::from_site(502, "key_refused", "trial"), Denied::Down);
    }

    /// The trial's refusals keep the word an old page knows and add which one; none else names a limit.
    #[test]
    fn the_trial_refusals_keep_their_word_and_add_a_limit() {
        for (why, word, limit) in [
            (Denied::NotSubscribed, "not_subscribed", None),
            (Denied::TrialUsed, "not_subscribed", Some("trial")),
            (
                Denied::TrialLessonUsed,
                "not_subscribed",
                Some("trial_lessons"),
            ),
            (Denied::DailyCap, "cap_reached", None),
            (Denied::AllowanceUsed, "cap_reached", None),
        ] {
            assert_eq!((why.word(), why.limit()), (word, limit), "{why:?}");
        }
    }

    #[test]
    fn a_grant_is_for_the_provider_asked_and_a_secure_socket() {
        let good = json!({
            "provider": "alibaba", "model": "m", "token": "st-1", "expires": "2027-01-15T08:00:00Z",
            "ws_url": "wss://h/p?api_key=st-1", "max_minutes": 20, "lessons_left": 11,
        });
        let g = read_grant(&good, "alibaba", "talk").unwrap();
        assert_eq!((g.max_minutes, g.lessons_left), (Some(20), Some(11)));
        assert!(
            read_grant(&good, "google", "talk").is_none(),
            "another provider's grant is not this one's"
        );
        let mut plain = good.clone();
        plain["ws_url"] = json!("ws://h/p");
        assert!(
            read_grant(&plain, "alibaba", "talk").is_none(),
            "a socket must be secure"
        );
        let mut bare = good.clone();
        bare["token"] = json!("");
        assert!(read_grant(&bare, "alibaba", "talk").is_none());
        // A site that names the role names the one asked for.
        let mut hear = good.clone();
        hear["role"] = json!("hear");
        assert!(read_grant(&hear, "alibaba", "hear").is_some());
        assert!(
            read_grant(&hear, "alibaba", "talk").is_none(),
            "another role's grant is not this one's"
        );
        let mut open_ended = good;
        open_ended["lessons_left"] = Value::Null;
        assert_eq!(
            read_grant(&open_ended, "alibaba", "talk")
                .unwrap()
                .lessons_left,
            None,
            "the developer's lessons are not counted"
        );
    }

    /// A refusal stops the engine asking for a while, and sign-out lifts it.
    #[test]
    fn a_refusal_cools_off_reading_aloud_until_sign_out() {
        let _guard = super::super::cloud::TEST_LOCK.lock_ok();
        forget();
        assert!(!cooling_off());
        *SPEECH_COOL_OFF.lock_ok() = Some(Instant::now() + Denied::DailyCap.cool_off());
        assert!(cooling_off());
        forget();
        assert!(!cooling_off());
    }

    /// Lock: this module logs nothing, so no token, key or text can reach a log.
    #[test]
    fn nothing_here_logs() {
        let code = include_str!("cloud_voice.rs");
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
                "cloud_voice.rs may not use `{word}`"
            );
        }
    }
}
