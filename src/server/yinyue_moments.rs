//! App moments — what happens in an app, told to Yinyue, and a word from her
//! only when the room has gone quiet.
//!
//! An app (a game, a player, anything on a page) posts what just happened as a
//! plain fact: `POST /api/yinyue/event { app, text, big?, asked?, mood?,
//! session?, converse?, about? }`. Nothing is
//! said then. The moments wait here until the user has been at the screen and
//! still for a while — or, for a `big` one (a loss, a hard win), until the
//! screen has settled — and only then is she woken, once, with everything that
//! piled up since she last spoke. She may say one line (a `<say>` envelope), or nothing.
//!
//! The engine names no app: it carries the app's own words to her. Why a
//! queue and a gate rather than a wake per event: an LLM asked to respond
//! always responds, so a companion who is told every event talks over the
//! game. Silence is decided here, in code (the lesson Intra's lunch scene
//! taught — six NPCs, six monologues a turn).
//!
//! A moment that names the app's chat `session` wakes her AT that chat's
//! table, a member of it: she reads its whole thread, and her line is a row
//! of it, read by its lead (Ling) on his next turn
//! (`doc/session.md` — a moment is a turn like any other). A
//! `converse` moment then gives the lead ONE hidden kickoff to answer her in a
//! line, or SILENT; never back to her, and at most once per
//! [`CONVERSE_GAP_SECS`] per session.
//!
//! Her moment turn itself reaches no one: it cannot `agent_chat` (the tool is
//! withheld — a message from her would land in the app's chat and wake its
//! agent on words meant for her). The `converse` kickoff is the only exchange.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::state::ServerState;
use crate::account::data::{this_mac, DataAccount};

mod kept;
mod said;

/// How often the gate is checked. Cheap: a lock, a few numbers, no model.
const TICK_SECS: u64 = 5;
/// The user at the screen with no input this long reads as "quiet for a while".
const QUIET_SECS: u64 = 90;
/// No new moment this long — an app still animating keeps posting.
const SETTLE_SECS: u64 = 20;
/// At least this long since she last said anything, from any path.
const COOLDOWN_SECS: u64 = 600;
/// A `big` moment skips the quiet wait but not the screen settling…
const BIG_SETTLE_SECS: u64 = 6;
/// …nor a shorter cooldown.
const BIG_COOLDOWN_SECS: u64 = 180;
/// A moment older than this is no longer worth a word — unless its app said
/// how long it keeps (`keep`), never past `MAX_KEEP_SECS`.
const STALE_SECS: u64 = 15 * 60;
/// The longest an app may keep a moment waiting for the person.
const MAX_KEEP_SECS: u64 = 12 * 3600;
/// The most moments kept; the oldest go first.
const MAX_MOMENTS: usize = 24;
/// A presence beat older than this means no surface is showing the app.
const BEAT_FRESH_SECS: u64 = 60;
/// At least this long between two conversational exchanges in one session.
const CONVERSE_GAP_SECS: u64 = 120;

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Moment {
    pub app: String,
    pub text: String,
    pub big: bool,
    /// The user asked HER for this — a reading, a word. It is answered at
    /// once: no quiet to wait for, no cooldown, and silence is not an answer.
    pub asked: bool,
    /// A big moment the app is showing right now (a seal, a burst): woken at
    /// once, like `asked`, so her line meets the picture — but worded as a
    /// moment, not a question, and she may still stay silent.
    pub now: bool,
    pub mood: Option<String>,
    pub at: u64,
    /// The app's chat session: her line lands there as a message from her.
    pub session: Option<String>,
    /// After her line lands, the session's agent answers her once.
    pub converse: bool,
    /// The app's language for her line, when it named one (normalized tag).
    pub lang: Option<String>,
    /// Seconds after `at` that it stays worth a word (`shelf_life`).
    pub keep: u64,
    /// Something the person has not seen (a crop ripened while they were
    /// away): she is asked to tell it, not only to be there (`kickoff`).
    pub news: bool,
    /// What her line may offer for it: the places its app declared under the
    /// key the moment named (`perception::offer::declared_by`), resolved when
    /// it was pushed. Kept moments from before offers read as none.
    #[serde(default)]
    pub offers: Vec<crate::perception::offer::Offer>,
    /// The app's own keys for what the moment is about (one per crop, say).
    /// Once her line for it is said they are kept as said (`said`), and the
    /// app that names one again is told so ([`push`]). Never on an ask, which
    /// is answered each time.
    #[serde(default)]
    pub about: Vec<String>,
}

impl Moment {
    /// Whether the two are news of one same thing: a key in common.
    fn shares_key(&self, other: &Moment) -> bool {
        self.app == other.app && self.about.iter().any(|k| other.about.contains(k))
    }
}

/// At most this many offers ride one wake's line.
const OFFERS_MAX: usize = 3;

/// How long a moment waits for the person: 15 minutes, or what its app says
/// a fact still true later (a crop that stays ripe) keeps, at most 12 hours.
pub(crate) fn shelf_life(keep: Option<u64>) -> u64 {
    keep.map_or(STALE_SECS, |k| k.min(MAX_KEEP_SECS))
}

/// Whether a moment is still worth a word at `now`. Pure.
fn fresh(m: &Moment, now: u64) -> bool {
    now.saturating_sub(m.at) < m.keep
}

/// The language her wake answers in: the newest moment that names one — an
/// app switched mid-play speaks as it is now. `None`: the Linggen language.
pub(crate) fn language_of(moments: &[Moment]) -> Option<String> {
    moments.iter().rev().find_map(|m| m.lang.clone())
}

/// The moments waiting, of the account this Mac stands as. Locked only in
/// [`queue_change`].
static MOMENTS: Mutex<VecDeque<Moment>> = Mutex::new(VecDeque::new());

/// Every change to the queue: made the current account's first, then
/// `change`, then the kept moments on disk brought in line (`kept`) — so a
/// moment worth keeping is on disk while it waits, from any path that adds
/// or takes one.
fn queue_change<R>(change: impl FnOnce(&mut VecDeque<Moment>) -> R) -> R {
    let mut q = MOMENTS.lock().unwrap_or_else(|e| e.into_inner());
    kept::follow(&mut q, crate::util::now_ts_secs());
    let out = change(&mut q);
    kept::sync(&q);
    out
}
/// When she last said anything aloud — stamped by `emit_speak`, so a line an
/// app had her say directly counts too.
static LAST_SPOKE_AT: AtomicU64 = AtomicU64::new(0);
/// When the gate last woke her, whether or not she spoke.
static LAST_WAKE_AT: AtomicU64 = AtomicU64::new(0);

pub(crate) fn note_spoke() {
    LAST_SPOKE_AT.store(crate::util::now_ts_secs(), Ordering::Relaxed);
}

/// The moments a wake has taken. While it runs, no other wake starts — what
/// arrives meanwhile waits and goes in one wake after it. Set and cleared by
/// [`Flight`] alone.
static IN_FLIGHT: Mutex<Vec<Moment>> = Mutex::new(Vec::new());

/// One wake, from the moments leaving the queue to its end (its drop).
struct Flight {
    /// The account the moments were taken from.
    home: kept::Home,
}

impl Flight {
    /// Inside the `queue_change` that takes `taken`: no post can come between
    /// the queue and here and find its keys in neither.
    fn start(taken: &[Moment]) -> Self {
        *IN_FLIGHT.lock().unwrap_or_else(|e| e.into_inner()) = taken.to_vec();
        Self { home: kept::home() }
    }
}

impl Drop for Flight {
    fn drop(&mut self) {
        IN_FLIGHT.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }
}

/// The same ask again — a double tap — while the first is queued or being
/// answered: one answer covers both.
fn is_repeat_ask(moment: &Moment, queued: &VecDeque<Moment>, in_flight: &[Moment]) -> bool {
    let same = |m: &Moment| m.asked && m.app == moment.app && m.text == moment.text;
    moment.asked && (queued.iter().any(same) || in_flight.iter().any(same))
}

/// What became of a pushed moment: the answer to an app that named keys.
#[derive(Debug, PartialEq, serde::Serialize)]
pub(crate) struct Pushed {
    /// It waits now for her to tell it.
    pub queued: bool,
    /// Its keys she already told. With any, the moment is not queued: its
    /// words speak of old news too. The app offers the rest by itself.
    pub said: Vec<String>,
}

pub(crate) fn push(moment: Moment) -> Pushed {
    queue_change(|q| {
        let said = kept::said_of(&moment);
        let in_flight = IN_FLIGHT.lock().unwrap_or_else(|e| e.into_inner());
        push_to(q, &in_flight, said, moment)
    })
}

/// [`push`] into the queue `q`, with the moment's keys already `said`. News
/// of the same thing waits once: the newer takes the older's place, and what
/// she is telling right now is left alone.
fn push_to(
    q: &mut VecDeque<Moment>,
    in_flight: &[Moment],
    said: Vec<String>,
    moment: Moment,
) -> Pushed {
    let telling = in_flight.iter().any(|m| m.shares_key(&moment));
    if is_repeat_ask(&moment, q, in_flight) {
        tracing::info!(
            "[yinyue-moments] the same ask from {} again; one answer covers it",
            moment.app
        );
    } else if said.is_empty() && !telling {
        q.retain(|m| !m.shares_key(&moment));
        q.push_back(moment);
        while q.len() > MAX_MOMENTS {
            q.pop_front();
        }
        return Pushed { queued: true, said };
    }
    Pushed {
        queued: false,
        said,
    }
}

/// Her line for `told` was said: their keys are kept as said to the account
/// they came under, and nothing about them waits any more.
fn mark_said(home: &kept::Home, told: &[Moment]) {
    if told.iter().all(|m| m.about.is_empty()) {
        return;
    }
    queue_change(|q| {
        if kept::note_said(home, told, crate::util::now_ts_secs()) {
            q.retain(|m| !told.iter().any(|t| t.shares_key(m)));
        }
    });
}

/// What the gate reads of the room — the presence beat, reduced.
#[derive(Clone, Debug)]
pub(crate) struct Room {
    /// A live, focused surface: the user can see the app.
    pub at_screen: bool,
    pub typing: bool,
    /// Seconds since their last key or pointer input.
    pub idle: u64,
    /// The app the focused surface shows, when its beat names one.
    pub app: Option<String>,
}

impl Room {
    /// The user can see where these moments happened: at the screen, and
    /// the app in front is one of theirs (or the beat names none).
    fn sees(&self, moments: &[Moment]) -> bool {
        self.at_screen
            && self
                .app
                .as_deref()
                .is_none_or(|app| moments.iter().any(|m| m.app == app))
    }
}

/// Whether to wake her now. Pure, so the thresholds are tested, not trusted.
pub(crate) fn ready(now: u64, room: &Room, moments: &[Moment], last_voice: u64) -> bool {
    let Some(newest) = moments.iter().map(|m| m.at).max() else {
        return false;
    };
    // Asked for, it is answered now (they just tapped; they are here).
    if moments.iter().any(|m| m.asked) {
        return true;
    }
    // Shown right now: her word belongs with the picture, not after it.
    if moments.iter().any(|m| m.now) && room.sees(moments) {
        return true;
    }
    // Never to an empty room or another app's screen, never over their typing.
    if !room.sees(moments) || room.typing {
        return false;
    }
    let since_voice = now.saturating_sub(last_voice);
    let settled = now.saturating_sub(newest);
    if moments.iter().any(|m| m.big)
        && settled >= BIG_SETTLE_SECS
        && since_voice >= BIG_COOLDOWN_SECS
    {
        return true;
    }
    room.idle >= QUIET_SECS && settled >= SETTLE_SECS && since_voice >= COOLDOWN_SECS
}

/// The moments as the lines she reads, oldest first.
fn fact_lines(moments: &[Moment]) -> String {
    moments
        .iter()
        .map(|m| format!("- {}", m.text))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The apps the moments came from, in order, each once.
fn app_names(moments: &[Moment]) -> String {
    let mut apps: Vec<&str> = Vec::new();
    for m in moments {
        if !apps.contains(&m.app.as_str()) {
            apps.push(&m.app);
        }
    }
    apps.join(", ")
}

/// Every moment kickoff ends here: her line is the whole of her answer. The
/// turn cannot message another agent anyway (`resident::wake_for_moment`
/// withholds `agent_chat`); this keeps her from reaching for it (2026-09-24:
/// an idle moment's kickoff was relayed to Ling as a task).
const YOURS_ALONE: &str = "This is yours alone: your line is all you give, and it reaches \
     the user and the app's chat by itself. Never pass this on or message another agent about it.";

/// The kickoff she is woken with. The app's facts, oldest first, and what she
/// is there for — never an instruction to speak.
pub(crate) fn kickoff(moments: &[Moment]) -> String {
    let (news, happened): (Vec<Moment>, Vec<Moment>) =
        moments.iter().cloned().partition(|m| m.news);
    let app = app_names(moments);
    let mut out = String::new();
    if !happened.is_empty() {
        out += &format!(
            "While the user was in {app}, this happened (oldest first):\n{}\n\n",
            fact_lines(&happened)
        );
    }
    if !news.is_empty() {
        out += &format!(
            "News from {app} they have not seen yet (oldest first):\n{}\n\n",
            fact_lines(&news)
        );
    }
    let ask = if news.is_empty() {
        WITH_THEM
    } else {
        TELL_NEWS
    };
    let offers = offers_of(moments);
    let offered = match offers.is_empty() {
        true => String::new(),
        false => format!(" {}.", crate::perception::offer::listed(&offers)),
    };
    format!("{out}{ask} {YOURS_ALONE}{offered}")
}

/// What a wake's line may offer: the moments' offers, each once, oldest
/// first, at most [`OFFERS_MAX`]. Listed in the kickoff by these numbers
/// (`kickoff`), bound to her labels by the same (`resident::wake_for_moment`).
/// An asked moment offers nothing: its answer is kept by the turn itself,
/// where no button is kept (`asked_kickoff`).
pub(crate) fn offers_of(moments: &[Moment]) -> Vec<crate::perception::offer::Offer> {
    let mut out: Vec<crate::perception::offer::Offer> = Vec::new();
    for o in moments.iter().filter(|m| !m.asked).flat_map(|m| &m.offers) {
        if !out.contains(o) {
            out.push(o.clone());
        }
    }
    out.truncate(OFFERS_MAX);
    out
}

/// Her ask for what happened while they were in the app, watching.
const WITH_THEM: &str = "They are at the screen and have been quiet for a while. You are \
     beside them in this — not a narrator. If a word from you fits, say ONE short line in \
     your own voice, in the language these notes are written in: comfort after a loss or a \
     wound, gladness at something hard-won, a little courage before what's ahead, or just \
     being there. Never repeat what is already on their screen, never tell them what to do \
     next, never mention these notes or that you were told. If nothing is worth a word, say \
     nothing.";

/// Her ask when a moment is news (`Moment::news`): something they have not
/// seen, which the app gave her to tell — the reason she speaks at all.
const TELL_NEWS: &str = "They are at the screen and have been quiet for a while. The news \
     is why you are speaking: tell it in ONE short line, in your own voice and in the \
     language it is written in, as you would mention it in passing — what it is, plainly; a \
     word of your own is welcome. Don't read the note out word for word, and never mention \
     these notes or that you were told. If it is already on their screen, say nothing.";

/// The kickoff when the user asked her for something: answer it, in her
/// voice. Worded for the answer contract (`resident::wake_asked`): the
/// answer is her final paragraph, the part spoken aloud.
pub(crate) fn asked_kickoff(moments: &[Moment]) -> String {
    format!(
        "The user asked you, in {}, and here is what you have to go on:\n{}\n\n\
         Answer them now, in your own voice, in the language of these notes — one short \
         paragraph of two or three sentences, plain prose, spoken aloud. Read it for them the \
         way you would: what it means, and one honest word for their day. Do not recite the \
         notes, do not mention that you were told. They are waiting for this answer. {}",
        app_names(moments),
        fact_lines(moments),
        YOURS_ALONE
    )
}

/// What one wake takes, and what stays queued. When the user asked for
/// something, the oldest ask is answered now — one ask, one answer: asks
/// that came while another was being answered each get their own wake next,
/// in order, never one line for several (2026-10-27: a page asking five
/// times heard one or two). The unasked wait for the quiet as if nothing had
/// been asked. Otherwise the wake takes all.
fn take_for_wake(moments: Vec<Moment>) -> (Vec<Moment>, Vec<Moment>) {
    let Some(first) = moments.iter().position(|m| m.asked) else {
        return (moments, Vec::new());
    };
    let mut stay = moments;
    let ask = stay.remove(first);
    (vec![ask], stay)
}

/// The mood to wear: the newest moment that named one.
fn mood_of(moments: &[Moment]) -> String {
    moments
        .iter()
        .rev()
        .find_map(|m| m.mood.clone())
        .unwrap_or_else(|| "neutral".to_string())
}

fn room_now(state: &Arc<ServerState>, now: u64) -> Room {
    let p = state.manager.presence_snapshot();
    let fresh = p.updated_at != 0 && now.saturating_sub(p.updated_at) <= BEAT_FRESH_SECS;
    Room {
        at_screen: fresh && p.focused,
        typing: p.typing,
        idle: now.saturating_sub(p.last_input_at),
        app: p.app,
    }
}

/// Whether the user is typing now — the gate's own reading, which the
/// look-again wake waits on too.
pub(crate) fn user_typing(state: &Arc<ServerState>, now: u64) -> bool {
    room_now(state, now).typing
}

/// Whether a moment's wake is under way.
pub(crate) fn wake_in_flight() -> bool {
    !IN_FLIGHT
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .is_empty()
}

/// The guardrail that holds these moments, if one does. An asked moment is
/// a reply, never held; a `big` one is unprompted like any other.
fn held_for(
    moments: &[Moment],
    held: Option<super::resident::guard::Held>,
) -> Option<super::resident::guard::Held> {
    if moments.iter().any(|m| m.asked) {
        return None;
    }
    held
}

/// The moments from an app the person is using now, and the rest. Only the
/// first pass quiet hours (`resident::guard::Source::InUse`).
fn split_by_use(
    moments: Vec<Moment>,
    front: Option<&crate::engine::agent::Front>,
    now: u64,
) -> (Vec<Moment>, Vec<Moment>) {
    moments
        .into_iter()
        .partition(|m| crate::perception::stretch::is_using(front, &m.app, now))
}

/// What the guardrails let through of `moments`, all of one `source`: all of
/// them, or none — held moments are dropped and recorded.
fn pass_guards(
    moments: Vec<Moment>,
    source: Option<super::resident::guard::Source>,
    pet: &crate::config::PetConfig,
    now: u64,
) -> Vec<Moment> {
    if moments.is_empty() {
        return moments;
    }
    let held = source.and_then(|source| super::resident::guard::held_now(pet, source));
    match held_for(&moments, held) {
        Some(held) => {
            drop_held(&moments, &held, now);
            Vec::new()
        }
        None => moments,
    }
}

/// `moments` without the unasked ones about what the person left alone: those
/// are dropped, not kept for later.
fn not_left_alone(moments: Vec<Moment>, who: &DataAccount) -> Vec<Moment> {
    let all = moments.len();
    let told = |m: &Moment| m.asked || crate::leave_alone::may_raise(Some(who), &m.text);
    let kept: Vec<Moment> = moments.into_iter().filter(told).collect();
    if kept.len() < all {
        tracing::info!(
            "[yinyue-moments] {} about what they left alone, dropped",
            all - kept.len()
        );
    }
    kept
}

/// Moments a guardrail held: dropped (they would be stale by the time it
/// passes), and written to the activity log at most once an hour for each
/// reason — moments keep coming while it holds, and every record would ring
/// the doorbell.
fn drop_held(moments: &[Moment], held: &super::resident::guard::Held, now: u64) {
    super::resident::guard::record_held(&held_moments(moments, held, now), held);
}

/// What the record of held moments says, and its key: one per reason per
/// clock hour.
fn held_moments<'a>(
    moments: &[Moment],
    held: &super::resident::guard::Held,
    now: u64,
) -> super::resident::guard::Withheld<'a> {
    super::resident::guard::Withheld {
        what: format!("app moments from {}", app_names(moments)),
        source: super::resident::guard::Source::Moment.name(),
        key: format!("moments-{}-{}", held.reason(), now / 3600),
    }
}

/// Asked moments nobody will answer — the pet is off. The page that asked
/// hears so (`device_topic` yinyue/unanswered) instead of waiting on silence.
pub(crate) fn tell_unanswered(state: &Arc<ServerState>, moments: &[Moment], reason: &str) {
    for m in moments.iter().filter(|m| m.asked) {
        let _ = state.events_tx.send(super::ServerEvent::DeviceTopic {
            topic: "yinyue".to_string(),
            op: "unanswered".to_string(),
            payload: serde_json::json!({ "app": m.app, "text": m.text, "reason": reason }),
            from_device: None,
            about: super::api::topic::this_macs(),
        });
    }
}

/// Where her line lands: each chat session the moments named, once, in
/// order, and whether that chat asked for one exchange. Nothing when she
/// said nothing (SILENT) — silence leaves no trace in a chat.
fn landings(moments: &[Moment], spoke: bool) -> Vec<(&str, bool)> {
    let mut out: Vec<(&str, bool)> = Vec::new();
    if !spoke {
        return out;
    }
    for m in moments {
        let Some(sid) = m.session.as_deref() else {
            continue;
        };
        match out.iter_mut().find(|(s, _)| *s == sid) {
            Some(landing) => landing.1 |= m.converse,
            None => out.push((sid, m.converse)),
        }
    }
    out
}

/// The app chat the moments name first — where her turn runs.
fn table_of(moments: &[Moment]) -> Option<String> {
    moments.iter().find_map(|m| m.session.clone())
}

/// Where her turn for `moments` runs, and the moments it takes. With the daily session on there is one table: the day's session, in the place of
/// the app the moments came from — one app a wake: another app's moments
/// wait for the next, so nothing of one app is told in another's place —
/// and every moment's line lands there alone. Otherwise the app chat the
/// moments name first.
async fn at_the_table(
    state: &Arc<ServerState>,
    moments: Vec<Moment>,
) -> (Vec<Moment>, Option<super::resident::Table>) {
    if !super::day_session::enabled(&state.manager).await {
        let table = table_of(&moments).map(|session| super::resident::Table { session, app: None });
        return (moments, table);
    }
    let app = app_of(&moments);
    let (mut moments, later) = one_app(moments, app.as_deref());
    if !later.is_empty() {
        queue_change(|q| {
            for m in later.into_iter().rev() {
                q.push_front(m);
            }
        });
    }
    let Some(day) = super::day_session::day_for(
        &state.manager,
        &crate::server::person::owner(),
        app.as_deref(),
    )
    .await
    else {
        return apart_from_the_day(state, moments);
    };
    for m in moments.iter_mut() {
        m.session = Some(day.clone());
    }
    (moments, Some(super::resident::Table { session: day, app }))
}

/// Moments of an app that keeps a session of its own, with the daily session on: her turn runs at the app chat they name, and her line lands
/// nowhere else — never in a day. With no such chat named there is no table
/// for her: her own thread is the day, so they go unanswered.
fn apart_from_the_day(
    state: &Arc<ServerState>,
    mut moments: Vec<Moment>,
) -> (Vec<Moment>, Option<super::resident::Table>) {
    for m in moments.iter_mut() {
        m.session = m
            .session
            .take()
            .filter(|sid| !super::day_session::is_day(sid));
    }
    let Some(session) = table_of(&moments) else {
        tell_unanswered(state, &moments, "apart");
        return (Vec::new(), None);
    };
    (moments, Some(super::resident::Table { session, app: None }))
}

/// The app her turn stands in, of moments that may come from several: the
/// one whose chat they name first, else the newest.
fn app_of(moments: &[Moment]) -> Option<String> {
    let named = moments.iter().find(|m| m.session.is_some());
    named.or(moments.last()).map(|m| m.app.clone())
}

/// The moments of `app`, and the rest.
fn one_app(moments: Vec<Moment>, app: Option<&str>) -> (Vec<Moment>, Vec<Moment>) {
    moments
        .into_iter()
        .partition(|m| Some(m.app.as_str()) == app)
}

/// When each session last had a conversational exchange.
static LAST_CONVERSE: Mutex<Vec<(String, u64)>> = Mutex::new(Vec::new());

/// Whether a session may have another exchange now. Pure.
fn converse_due(last: Option<u64>, now: u64) -> bool {
    last.is_none_or(|t| now.saturating_sub(t) >= CONVERSE_GAP_SECS)
}

/// Claim the session's exchange slot: true (and stamped) when it is due.
fn claim_converse(session_id: &str, now: u64) -> bool {
    let mut last = LAST_CONVERSE.lock().unwrap_or_else(|e| e.into_inner());
    let at = last.iter().position(|(s, _)| s == session_id);
    if !converse_due(at.map(|i| last[i].1), now) {
        return false;
    }
    match at {
        Some(i) => last[i].1 = now,
        None => last.push((session_id.to_string(), now)),
    }
    true
}

/// The agent who answers her in a session: its lead — never the companion.
async fn answering_agent(state: &Arc<ServerState>, session_id: &str) -> Option<String> {
    let members = crate::server::chat::members::of_session(&state.manager, session_id).await;
    let lead = crate::server::chat::members::lead(&members);
    (lead != crate::engine::agent::COMPANION_AGENT_ID).then_some(lead)
}

/// The hidden ask of the light turn the session's agent gets after her line
/// (`chat::reply_in_session`). Her words are the newest line of the tail it
/// reads; the ask itself is never kept.
pub(crate) fn converse_kickoff() -> String {
    "Yinyue just spoke in this chat — her line is the newest one from her, above. \
     If a reply from you fits, answer her in ONE line, in-world and in your role here, in \
     the chat's language. Don't ask her anything back and don't start a new scene; this is \
     one exchange. If nothing fits, reply exactly SILENT."
        .to_string()
}

/// Whether the chat's agent may answer her line back: nobody asked for that
/// one, even where they asked for hers.
fn may_answer_back(moments: &[Moment], line: &str, who: &DataAccount) -> bool {
    let facts = moments.iter().map(|m| m.text.as_str());
    let all: Vec<&str> = facts.chain([line]).collect();
    crate::leave_alone::may_raise(Some(who), &all.join("\n"))
}

/// Her spoken line in each app chat the moments named: a row there already
/// where her turn ran (`table`); a message from her in any other. Then — for
/// a `converse` moment, when the session is due — one light turn for its lead.
async fn land_in_chats(
    state: &Arc<ServerState>,
    moments: &[Moment],
    said: Option<&(
        crate::server::resident::Line,
        Vec<crate::perception::offer::Shown>,
    )>,
    table: Option<&str>,
) {
    let companion = crate::engine::agent::COMPANION_AGENT_ID;
    for (sid, wants_reply) in landings(moments, said.is_some()) {
        let Some((line, shown)) = said else { break };
        let Ok(Some(_)) = state.manager.global_sessions.get_session_meta(sid) else {
            continue; // the session is gone
        };
        // Not there (any more) in that app's world: her line lands nowhere
        // she isn't — the gate is read again as it lands, not only when the
        // moment was posted.
        if crate::server::chat::presence::absent_in_session(&state.manager, sid, companion).await {
            continue;
        }
        if Some(sid) != table {
            crate::server::resident::land_row(state, line, shown, sid).await;
        }
        if !wants_reply || !may_answer_back(moments, line.text(), &this_mac()) {
            continue;
        }
        if !claim_converse(sid, crate::util::now_ts_secs()) {
            continue;
        }
        let Some(agent) = answering_agent(state, sid).await else {
            continue;
        };
        tracing::info!("[yinyue-moments] one exchange: {agent} answers her in {sid}");
        // A light turn: his soul, the chat's tail and the ask — no tools.
        let (state, sid) = (state.clone(), sid.to_string());
        tokio::spawn(async move {
            crate::server::chat::reply_in_session(state, &sid, &agent, &converse_kickoff()).await;
        });
    }
}

pub async fn yinyue_moment_loop(state: Arc<ServerState>) {
    tracing::info!("[yinyue-moments] started");
    loop {
        tokio::time::sleep(Duration::from_secs(TICK_SECS)).await;
        let now = crate::util::now_ts_secs();
        if wake_in_flight() {
            continue; // one wake at a time; what arrives meanwhile goes next, together
        }
        let taken = queue_change(|q| {
            q.retain(|m| fresh(m, now));
            if q.is_empty() {
                return None;
            }
            let last_voice = LAST_SPOKE_AT
                .load(Ordering::Relaxed)
                .max(LAST_WAKE_AT.load(Ordering::Relaxed));
            let moments: Vec<Moment> = q.iter().cloned().collect();
            if !ready(now, &room_now(&state, now), &moments, last_voice) {
                return None;
            }
            let (taken, stay) = take_for_wake(moments);
            q.clear();
            q.extend(stay);
            let flight = Flight::start(&taken);
            Some((taken, flight))
        });
        let Some((taken, flight)) = taken else {
            continue;
        };
        let pet = state.manager.get_config_snapshot().await.pet;
        if !pet.enabled || !super::resident::here(&state).await {
            tell_unanswered(&state, &taken, "pet-off");
            continue; // pet off, or not met: the moments are dropped, nobody to say them
        }
        let taken = not_left_alone(taken, &this_mac());
        let front = state.manager.presence_front(now);
        let (using, others) = split_by_use(taken, front.as_ref(), now);
        let using = pass_guards(using, super::resident::moment_source(true), &pet, now);
        let others = pass_guards(others, super::resident::moment_source(false), &pet, now);
        let in_use = others.is_empty();
        let mut taken = using;
        taken.extend(others);
        if taken.is_empty() {
            continue;
        }
        taken.sort_by_key(|m| m.at);
        LAST_WAKE_AT.store(now, Ordering::Relaxed);
        let asked = taken[0].asked;
        tracing::info!(
            "[yinyue-moments] waking her with {} {}moment(s) from {}",
            taken.len(),
            if asked { "asked " } else { "" },
            app_names(&taken)
        );
        let emotion = mood_of(&taken);
        tokio::spawn(wake_her(
            state.clone(),
            (taken, flight),
            (asked, in_use),
            emotion,
        ));
    }
}

/// One wake for `taken`: her turn at the table, then her line in the chats
/// the moments name.
async fn wake_her(
    state: Arc<ServerState>,
    (taken, flight): (Vec<Moment>, Flight),
    (asked, in_use): (bool, bool),
    emotion: String,
) {
    let (taken, table) = at_the_table(&state, taken).await;
    if taken.is_empty() {
        return;
    }
    let words = if asked {
        asked_kickoff(&taken)
    } else {
        kickoff(&taken)
    };
    let said = super::resident::wake_for_moment(
        state.clone(),
        (words, table.clone()),
        (&emotion, super::resident::moment_origin(asked, in_use)),
        language_of(&taken),
        &offers_of(&taken),
    )
    .await;
    if said.is_some() {
        mark_said(&flight.home, &taken);
    }
    drop(flight);
    // An ask that got no line (not there at that table any more, the run failed, or silence) is
    // said to be unanswered, so the page that asked falls back at once instead of waiting it out.
    if asked && said.is_none() {
        tell_unanswered(&state, &taken, "no-line");
    }
    let at = table.as_ref().map(|t| t.session.as_str());
    land_in_chats(&state, &taken, said.as_ref(), at).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn m(at: u64, big: bool) -> Moment {
        Moment {
            app: "game".into(),
            text: "雷神放出雷霆".into(),
            big,
            asked: false,
            now: false,
            mood: None,
            at,
            session: None,
            converse: false,
            lang: None,
            keep: STALE_SECS,
            news: false,
            offers: Vec::new(),
            about: Vec::new(),
        }
    }

    /// An unasked moment about what they left alone is dropped, the others go
    /// on; one they asked for is always told, and the agent's line back to it
    /// is not one they asked for.
    #[test]
    fn an_unasked_moment_about_what_they_left_alone_is_dropped() {
        let who = crate::leave_alone::left_for_test("u-left-moments", &["雷霆"]);
        let open = Moment {
            text: "The dice came up six.".into(),
            ..m(1001, true)
        };
        let asked = Moment {
            asked: true,
            ..m(1002, false)
        };
        let all = vec![m(1000, true), open.clone(), asked.clone()];
        let kept: Vec<u64> = not_left_alone(all.clone(), &who)
            .iter()
            .map(|m| m.at)
            .collect();
        assert_eq!(kept, [1001, 1002]);
        let nobody = crate::leave_alone::left_for_test("u-left-moments-none", &[]);
        assert_eq!(not_left_alone(all, &nobody).len(), 3);
        assert!(!may_answer_back(&[asked], "It was loud.", &who));
        assert!(!may_answer_back(&[open.clone()], "像雷霆一样。", &who));
        assert!(may_answer_back(&[open], "Six again!", &who));
    }

    const HERE: Room = Room {
        at_screen: true,
        typing: false,
        idle: 100,
        app: None,
    };

    #[test]
    fn a_now_moment_wakes_her_at_once_while_it_is_seen() {
        let shown = Moment {
            now: true,
            ..m(1000, true)
        };
        // No settle, no cooldown: the seal is on the screen this second.
        assert!(ready(1000, &HERE, std::slice::from_ref(&shown), 999));
        // Not to an empty room.
        let away = Room {
            at_screen: false,
            ..HERE
        };
        assert!(!ready(1000, &away, std::slice::from_ref(&shown), 999));
        // A plain big moment still waits for the screen to settle.
        assert!(!ready(1000, &HERE, &[m(1000, true)], 0));
    }

    /// A `big` moment is unprompted like any other: quiet hours and the
    /// hourly ceiling hold it. An asked one is a reply and never held.
    #[test]
    fn a_big_moment_is_held_by_each_guardrail_and_an_asked_one_by_none() {
        use crate::server::resident::guard::Held;
        let quiet = Held::Quiet {
            until: "07:00".into(),
        };
        let full = Held::Ceiling { per_hour: 6 };
        let big = [m(1000, true)];
        assert_eq!(held_for(&big, Some(quiet.clone())), Some(quiet.clone()));
        assert_eq!(held_for(&big, Some(full.clone())), Some(full.clone()));
        assert_eq!(held_for(&big, None), None);
        let shown = [Moment {
            now: true,
            ..m(1000, true)
        }];
        assert_eq!(held_for(&shown, Some(full.clone())), Some(full.clone()));
        let asked = [Moment {
            asked: true,
            ..m(1000, false)
        }];
        assert_eq!(held_for(&asked, Some(quiet)), None);
        assert_eq!(held_for(&asked, Some(full)), None);
    }

    /// Moments keep coming while quiet hours hold them: one record an hour,
    /// not one a batch.
    #[test]
    fn held_moments_are_recorded_once_an_hour_for_each_reason() {
        use crate::server::resident::guard::{held_record, Held};
        let quiet = Held::Quiet {
            until: "07:00".into(),
        };
        let full = Held::Ceiling { per_hour: 6 };
        let hour = 1_790_002_800 / 3600 * 3600; // the start of a clock hour
        let records = (0..120)
            .filter(|i| {
                held_record(
                    &held_moments(&[m(hour + i * 25, true)], &quiet, hour + i * 25),
                    &quiet,
                )
                .is_some()
            })
            .count();
        assert_eq!(records, 1);
        let (object, _) =
            held_record(&held_moments(&[m(hour, false)], &full, hour), &full).unwrap();
        assert_eq!(object, "app moments from game (hourly ceiling)");
        let next_hour = hour + 3600;
        assert!(held_record(
            &held_moments(&[m(next_hour, true)], &quiet, next_hour),
            &quiet
        )
        .is_some());
    }

    /// At 23:30 a moment from the app in front is delivered; one from another
    /// app, or from the app in front after more than five idle minutes, is
    /// held by quiet hours.
    #[test]
    fn at_night_only_a_moment_from_the_app_in_use_passes_quiet_hours() {
        use crate::engine::agent::Front;
        use crate::server::resident::guard::{Held, Lines, Rules, Source};
        let now = 1_790_000_000;
        let rules = Rules::of(&crate::config::PetConfig {
            quiet_hours: "23:00-07:00".into(),
            ..Default::default()
        });
        let night = 23 * 60 + 30;
        let from = |app: &str| Moment {
            app: app.into(),
            ..m(now - 30, true)
        };
        let front = |idle: u64| {
            Some(Front {
                app: Some("game".into()),
                last_input_at: now - idle,
            })
        };
        let verdict = |moment: Moment, front: Option<Front>| {
            let (using, others) = split_by_use(vec![moment], front.as_ref(), now);
            let source = if using.is_empty() {
                Source::Moment
            } else {
                Source::InUse
            };
            assert_eq!(others.is_empty(), !using.is_empty());
            rules.check(source, now, night, &Lines::new())
        };
        assert_eq!(verdict(from("game"), front(20)), None, "the app in front");
        assert_eq!(
            verdict(from("game"), front(300)),
            None,
            "five minutes is still use"
        );
        let quiet = Some(Held::Quiet {
            until: "07:00".into(),
        });
        assert_eq!(verdict(from("dice"), front(20)), quiet, "another app");
        assert_eq!(
            verdict(from("game"), front(301)),
            quiet,
            "idle past five minutes"
        );
        assert_eq!(verdict(from("game"), None), quiet, "no page in front");
    }

    #[test]
    fn a_day_wake_takes_one_apps_moments_and_leaves_the_rest() {
        let other = Moment {
            app: "dice".into(),
            ..m(2, false)
        };
        let batch = vec![m(1, false), other.clone(), m(3, false)];
        let app = app_of(&batch);
        let (now, later) = one_app(batch, app.as_deref());
        assert!(now.iter().all(|x| x.app == "game"));
        assert_eq!(now.len(), 2);
        assert_eq!(later, vec![other]);
    }

    #[test]
    fn a_batch_from_two_apps_is_split_by_use() {
        use crate::engine::agent::Front;
        let now = 1_790_000_000;
        let front = Some(Front {
            app: Some("game".into()),
            last_input_at: now - 5,
        });
        let other = Moment {
            app: "dice".into(),
            ..m(now - 20, false)
        };
        let (using, others) = split_by_use(
            vec![m(now - 30, true), other.clone(), m(now - 10, false)],
            front.as_ref(),
            now,
        );
        assert_eq!(using.len(), 2);
        assert_eq!(others, vec![other]);
    }

    #[test]
    fn nothing_to_say_without_moments() {
        assert!(!ready(10_000, &HERE, &[], 0));
    }

    #[test]
    fn a_plain_moment_waits_for_quiet_settling_and_the_cooldown() {
        let now = 10_000;
        assert!(ready(now, &HERE, &[m(now - 30, false)], 0));
        // still typing, or away, or the tab hidden: never
        assert!(!ready(
            now,
            &Room {
                typing: true,
                ..HERE
            },
            &[m(now - 30, false)],
            0
        ));
        assert!(!ready(
            now,
            &Room {
                at_screen: false,
                ..HERE
            },
            &[m(now - 30, false)],
            0
        ));
        // not quiet long enough
        assert!(!ready(
            now,
            &Room { idle: 40, ..HERE },
            &[m(now - 30, false)],
            0
        ));
        // the app still posting
        assert!(!ready(now, &HERE, &[m(now - 5, false)], 0));
        // she spoke five minutes ago
        assert!(!ready(now, &HERE, &[m(now - 30, false)], now - 300));
        // quiet a long while at the screen is still quiet — no upper bound
        assert!(ready(
            now,
            &Room {
                idle: 1_000,
                ..HERE
            },
            &[m(now - 30, false)],
            0
        ));
    }

    #[test]
    fn a_big_moment_skips_the_quiet_wait_but_not_the_screen_or_cooldown() {
        let now = 10_000;
        let busy = Room { idle: 8, ..HERE };
        assert!(ready(now, &busy, &[m(now - 10, true)], 0));
        assert!(
            !ready(now, &busy, &[m(now - 2, true)], 0),
            "the screen settles first"
        );
        assert!(
            !ready(now, &busy, &[m(now - 10, true)], now - 60),
            "a shorter cooldown still holds"
        );
        assert!(!ready(
            now,
            &Room {
                typing: true,
                ..busy
            },
            &[m(now - 10, true)],
            0
        ));
    }

    #[test]
    fn the_kickoff_carries_the_facts_in_order_and_never_orders_her_to_speak() {
        let k = kickoff(&[
            Moment {
                app: "game".into(),
                text: "打赢了夔".into(),
                big: false,
                asked: false,
                now: false,
                mood: None,
                at: 1,
                session: None,
                converse: false,
                lang: None,
                keep: STALE_SECS,
                news: false,
                offers: Vec::new(),
                about: Vec::new(),
            },
            Moment {
                app: "game".into(),
                text: "气血只剩 6".into(),
                big: true,
                asked: false,
                now: false,
                mood: Some("sad".into()),
                at: 2,
                session: None,
                converse: false,
                lang: None,
                keep: STALE_SECS,
                news: false,
                offers: Vec::new(),
                about: Vec::new(),
            },
        ]);
        assert!(k.starts_with("While the user was in game,"));
        assert!(k.find("打赢了夔").unwrap() < k.find("气血只剩 6").unwrap());
        assert!(k.contains("say nothing"));
        assert_eq!(mood_of(&[m(1, false)]), "neutral");
    }

    /// News is told; what happened in view is only kept company — the ripe
    /// crop she was given on 2026-12-19 went unsaid under the "never tell
    /// them what to do" ask.
    /// A wake's line offers its moments' places, each once, at most three,
    /// listed in the kickoff by the numbers her labels name; an ask offers
    /// none (its answer is kept by the turn, where no button is kept).
    #[test]
    fn a_wakes_offers_are_its_moments_each_once_and_never_an_asks() {
        use crate::perception::offer::Offer;
        let open = |v: &str| Offer::Open {
            skill: "game".into(),
            view: Some(v.into()),
        };
        let with = |at, views: &[&str]| Moment {
            offers: views.iter().map(|v| open(v)).collect(),
            ..m(at, false)
        };
        let taken = [
            with(1, &["field", "bag"]),
            with(2, &["field", "map", "pond"]),
        ];
        assert_eq!(
            offers_of(&taken),
            vec![open("field"), open("bag"), open("map")]
        );
        let k = kickoff(&taken);
        assert!(k.contains("1. open the game page at field; 2. open the game page at bag; 3. open the game page at map"), "{k}");
        assert!(
            !kickoff(&[m(1, false)]).contains("what can be offered"),
            "a moment with no offers lists none"
        );
        let asked = Moment {
            asked: true,
            ..with(3, &["field"])
        };
        assert!(offers_of(&[asked]).is_empty());
    }

    #[test]
    fn news_is_asked_to_be_told_and_kept_apart_from_what_happened() {
        let ripe = Moment {
            text: "灵田可收获：白芍 1 块".into(),
            news: true,
            ..m(2, false)
        };
        let k = kickoff(&[m(1, false), ripe.clone()]);
        assert!(k.contains("News from game they have not seen yet"));
        assert!(k.find("雷神放出雷霆").unwrap() < k.find("News from").unwrap());
        assert!(k.contains("tell it in ONE short line"));
        assert!(!k.contains("never tell them what to do"));
        let only = kickoff(&[ripe]);
        assert!(!only.contains("this happened"));
        assert!(only.ends_with(YOURS_ALONE));
        assert!(!kickoff(&[m(1, false)]).contains("News from"));
    }

    /// Both kickoffs say her line is the whole answer — never something to
    /// hand on (2026-09-24: the idle kickoff went to Ling as a task).
    #[test]
    fn every_moment_kickoff_says_her_line_is_hers_alone() {
        let idle = m(1, false);
        let asked = Moment {
            asked: true,
            now: false,
            ..m(1, false)
        };
        for k in [kickoff(&[idle]), asked_kickoff(&[asked])] {
            assert!(k.contains(YOURS_ALONE), "{k}");
        }
        assert!(YOURS_ALONE.contains("message another agent"));
    }

    #[test]
    fn asked_is_answered_at_once_and_never_with_silence() {
        let now = 10_000;
        let asked = Moment {
            asked: true,
            now: false,
            ..m(now, false)
        };
        // she spoke a minute ago, the user is mid-typing, the moment is a second old: still now
        assert!(ready(
            now,
            &Room {
                typing: true,
                idle: 0,
                at_screen: false,
                app: None,
            },
            &[asked.clone()],
            now - 60
        ));
        let k = asked_kickoff(&[asked]);
        assert!(k.contains("雷神放出雷霆"));
        assert!(
            !k.contains("say nothing"),
            "the answer contract offers no silence"
        );
    }

    #[test]
    fn a_moment_waits_until_its_own_app_is_in_front() {
        let now = 10_000;
        let other = Room {
            app: Some("player".into()),
            ..HERE
        };
        assert!(
            !ready(now, &other, &[m(now - 30, false)], 0),
            "another app is in front"
        );
        let own = Room {
            app: Some("game".into()),
            ..HERE
        };
        assert!(ready(now, &own, &[m(now - 30, false)], 0));
    }

    fn about(text: &str, keys: &[&str]) -> Moment {
        Moment {
            text: text.into(),
            about: keys.iter().map(|k| k.to_string()).collect(),
            ..m(100, false)
        }
    }

    #[test]
    fn news_of_one_thing_waits_once_and_the_newer_takes_its_place() {
        let queued = Pushed {
            queued: true,
            said: Vec::new(),
        };
        let mut q = VecDeque::from([about("one ripe", &["0"]), about("no keys", &[])]);
        let newer = about("two ripe", &["0", "1"]);
        assert_eq!(push_to(&mut q, &[], Vec::new(), newer.clone()), queued);
        assert_eq!(Vec::from(q.clone()), [about("no keys", &[]), newer.clone()]);
        // Another app's same key is another thing; so is a moment with none.
        let other = Moment {
            app: "orchard".into(),
            ..about("ripe", &["0"])
        };
        push_to(&mut q, &[newer], Vec::new(), other);
        push_to(&mut q, &[], Vec::new(), about("no keys", &[]));
        assert_eq!(q.len(), 4);
    }

    #[test]
    fn news_already_said_or_being_told_is_not_queued() {
        let mut q = VecDeque::new();
        let news = about("two ripe", &["0", "1"]);
        let told = push_to(&mut q, &[], vec!["0".into()], news.clone());
        let said_0 = Pushed {
            queued: false,
            said: vec!["0".into()],
        };
        assert_eq!(told, said_0);
        let telling = push_to(&mut q, &[about("one ripe", &["1"])], Vec::new(), news);
        let left_alone = Pushed {
            queued: false,
            said: Vec::new(),
        };
        assert_eq!(telling, left_alone);
        assert!(q.is_empty());
    }

    #[test]
    fn a_double_tap_is_one_ask() {
        let ask = Moment {
            asked: true,
            now: false,
            ..m(1, false)
        };
        let queued: VecDeque<Moment> = [ask.clone()].into_iter().collect();
        assert!(is_repeat_ask(&ask, &queued, &[]), "queued");
        assert!(
            is_repeat_ask(&ask, &VecDeque::new(), &[ask.clone()]),
            "being answered"
        );
        assert!(!is_repeat_ask(&ask, &VecDeque::new(), &[]));
        let plain = m(1, false);
        assert!(
            !is_repeat_ask(&plain, &[plain.clone()].into_iter().collect(), &[]),
            "only asks coalesce"
        );
    }

    #[test]
    fn an_ask_takes_only_the_asked_and_names_their_app() {
        let quiet = m(1, false);
        let asked = Moment {
            app: "cfo".into(),
            text: "NVDA 21% of the portfolio".into(),
            asked: true,
            now: false,
            ..m(2, false)
        };
        let (taken, stay) = take_for_wake(vec![quiet.clone(), asked.clone()]);
        assert_eq!(taken, vec![asked]);
        assert_eq!(stay, vec![quiet.clone()], "the unasked wait for the quiet");
        let k = asked_kickoff(&taken);
        assert!(k.starts_with("The user asked you, in cfo,"));
        assert!(!k.contains("雷神"));

        let (taken, stay) = take_for_wake(vec![quiet.clone()]);
        assert_eq!(taken, vec![quiet]);
        assert!(stay.is_empty());
    }

    #[test]
    fn asks_that_queued_up_are_answered_one_a_wake_in_order() {
        let ask = |at: u64, text: &str| Moment {
            text: text.into(),
            asked: true,
            ..m(at, false)
        };
        let quiet = m(1, false);
        let (taken, stay) =
            take_for_wake(vec![quiet.clone(), ask(2, "a"), ask(3, "b"), ask(4, "c")]);
        assert_eq!(taken, vec![ask(2, "a")], "the oldest ask, alone");
        assert_eq!(stay, vec![quiet.clone(), ask(3, "b"), ask(4, "c")]);
        let (taken, stay) = take_for_wake(stay);
        assert_eq!(taken, vec![ask(3, "b")]);
        let (taken, stay) = take_for_wake(stay);
        assert_eq!(taken, vec![ask(4, "c")]);
        assert_eq!(stay, vec![quiet]);
    }

    #[test]
    fn her_wake_answers_in_the_newest_language_a_moment_names() {
        assert_eq!(language_of(&[m(1, false), m(2, false)]), None);
        let en = Moment {
            lang: Some("en".into()),
            ..m(1, false)
        };
        let zh = Moment {
            lang: Some("zh-Hans".into()),
            ..m(2, false)
        };
        assert_eq!(
            language_of(&[en.clone(), m(3, false)]).as_deref(),
            Some("en")
        );
        assert_eq!(language_of(&[en, zh]).as_deref(), Some("zh-Hans"));
    }

    #[test]
    fn a_kept_moment_outlives_the_quarter_hour_and_never_twelve_hours() {
        let plain = m(1000, false);
        assert!(fresh(&plain, 1000 + STALE_SECS - 1));
        assert!(!fresh(&plain, 1000 + STALE_SECS));
        // A ripe crop posted while nobody is there still waits at noon.
        let kept = Moment {
            keep: shelf_life(Some(4 * 3600)),
            ..m(1000, false)
        };
        assert!(fresh(&kept, 1000 + 3 * 3600));
        assert!(!fresh(&kept, 1000 + 4 * 3600));
        assert_eq!(shelf_life(None), STALE_SECS);
        assert_eq!(shelf_life(Some(7 * 24 * 3600)), MAX_KEEP_SECS);
    }

    fn in_chat(session: Option<&str>, converse: bool) -> Moment {
        Moment {
            session: session.map(str::to_string),
            converse,
            ..m(1, true)
        }
    }

    #[test]
    fn her_line_lands_in_each_named_chat_once_and_silence_lands_nowhere() {
        let moments = [
            in_chat(Some("s1"), false),
            in_chat(None, false),
            in_chat(Some("s1"), true),
            in_chat(Some("s2"), false),
        ];
        assert_eq!(landings(&moments, true), vec![("s1", true), ("s2", false)]);
        assert!(
            landings(&moments, false).is_empty(),
            "SILENT appends nothing"
        );
        assert!(
            landings(&[in_chat(None, true)], true).is_empty(),
            "no session, no chat"
        );
    }

    /// Her moment turn runs at the first chat the moments name.
    #[test]
    fn a_moment_turn_runs_at_the_first_chat_named() {
        let none = in_chat(None, false);
        assert_eq!(
            table_of(&[
                none.clone(),
                in_chat(Some("s1"), false),
                in_chat(Some("s2"), true)
            ]),
            Some("s1".to_string())
        );
        assert_eq!(table_of(&[none]), None, "no chat: her own thread");
    }

    #[test]
    fn one_exchange_per_session_per_gap() {
        assert!(converse_due(None, 1_000));
        assert!(!converse_due(Some(1_000), 1_000 + CONVERSE_GAP_SECS - 1));
        assert!(converse_due(Some(1_000), 1_000 + CONVERSE_GAP_SECS));
        assert!(claim_converse("s-conv-1", 5_000));
        assert!(
            !claim_converse("s-conv-1", 5_030),
            "30 s later: still resting"
        );
        assert!(claim_converse("s-conv-2", 5_030), "another chat is its own");
        assert!(claim_converse("s-conv-1", 5_000 + CONVERSE_GAP_SECS));
    }

    #[test]
    fn the_converse_kickoff_asks_one_line_or_silence() {
        let k = converse_kickoff();
        assert!(k.contains("SILENT") && k.contains("ONE line"));
    }
}
