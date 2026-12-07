//! Ling's welcome at the Mac's first open (`doc/session.md` § A first open on
//! the Mac): whether the account this Mac stands as is new here, and how far
//! the welcome went. The one place that decides it; the page draws what
//! [`view`] says and decides nothing.
//!
//! - **The record** is the account's own (`account::data::store`,
//!   its `welcome` store): read and written in this file only. One-way:
//!   [`Stage::Welcome`] → [`Stage::Asking`] → [`Stage::Over`].
//! - **Settled at engine start** ([`settle_at_start`]), before the page
//!   opens: the Mac app's gate signs a newcomer in before the chat shows, so
//!   "signed in before this build" can be read only here. An account first
//!   seen later (a second account on this Mac) is settled at first sight,
//!   from its own history.
//! - **Her greeting** ([`greet`]) is one hidden, facts-only kickoff through
//!   the chat's own door (`chat::start_turn`), started once: the claim to
//!   Asking is kept before the turn runs, so no open, window or restart
//!   starts it again, and a failed turn is never retried.
//! - **The person's own lines** ([`heard`], from `start_turn` only): a line
//!   typed while a model could answer it ends the welcome; one of the three
//!   questions is marked asked, and all three end it.
//!
//! The mirror on the phone is `linggen-mobile` `services/yinyue/newcomer.dart`.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::account::data::{self, DataAccount, Store};
use crate::server::person::Person;
use crate::server::{ServerEvent, ServerState};

/// Where a person is in the welcome. Ordered: a stage never moves back.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    /// New here: the empty home chat holds the welcome card.
    Welcome,
    /// Her greeting was started (or a question asked): the questions not yet
    /// asked sit under the thread.
    Asking,
    /// Not a newcomer (any more): nothing is drawn.
    Over,
}

/// The three questions a newcomer may tap, each sent as the person's own
/// line. The page's copy of the ids (`ui/src/lib/welcome.mts`) is held to
/// this list by a test.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Question {
    Different,
    WhatCanIDo,
    Yinyue,
}

const QUESTIONS: [Question; 3] = [Question::Different, Question::WhatCanIDo, Question::Yinyue];

/// How the record was first written: at the engine's start, or when its
/// account was first seen after it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Settled {
    AtStart,
    FirstSight,
}

/// The account's record. Private: no other file reads or writes it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Record {
    v: u32,
    stage: Stage,
    #[serde(default)]
    asked: BTreeSet<Question>,
    settled: Settled,
}

/// The record's file in the account's `welcome` store.
const FILE: &str = "welcome.json";

/// A person's own line in this Mac's day, as the welcome reads it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Line {
    /// Their own words.
    Typed,
    /// One of the three questions, tapped.
    Asked(Question),
}

impl Record {
    fn new(stage: Stage, settled: Settled) -> Self {
        Self { v: 1, stage, asked: BTreeSet::new(), settled }
    }

    /// Move forward to `next`; never back. Whether it moved.
    fn to(&mut self, next: Stage) -> bool {
        if next <= self.stage {
            return false;
        }
        self.stage = next;
        true
    }

    /// A line of theirs. `could_answer`: a model had a sign-in or a key when
    /// it came — a line typed while none had is not one anyone answered, and
    /// her greeting still follows the sign-in. Whether the record changed.
    fn hear(&mut self, line: Line, could_answer: bool) -> bool {
        if self.stage == Stage::Over {
            return false;
        }
        match line {
            Line::Typed if could_answer => self.to(Stage::Over),
            Line::Typed => false,
            Line::Asked(q) => {
                let added = self.asked.insert(q);
                let next = match self.asked.len() == QUESTIONS.len() {
                    true => Stage::Over,
                    false => Stage::Asking,
                };
                self.to(next) || added
            }
        }
    }

    /// Her greeting may start: still a welcome, and a model can answer.
    /// Claims it (Asking) when it may.
    fn claim(&mut self, can_speak: bool) -> bool {
        self.stage == Stage::Welcome && can_speak && self.to(Stage::Asking)
    }
}

/// What is known when an account's record is first written.
#[derive(Clone, Copy, Debug, Default)]
struct Evidence {
    /// A kept session of the account holds a row someone wrote.
    history: bool,
    /// The Mac was signed in to this account when the engine started.
    signed_in_at_start: bool,
    /// The Mac is signed out, and a home account is kept.
    signed_out_with_home: bool,
    /// Yinyue is met on this Mac.
    met: bool,
}

/// The first stage, from what is known: any sign of an earlier use is Over.
fn first_stage(e: Evidence) -> Stage {
    match e.history || e.signed_in_at_start || e.signed_out_with_home || e.met {
        true => Stage::Over,
        false => Stage::Welcome,
    }
}

// ---- the record on disk ------------------------------------------------------

/// The record of `who` here; `None` while no account is home.
fn place_of(who: &DataAccount) -> Option<PathBuf> {
    data::store(Store::Welcome, who).map(|root| root.dir().join(FILE))
}

fn read(path: &Path) -> Option<Record> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

/// Write the whole file aside and move it into place.
fn write(path: &Path, record: &Record) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let aside = path.with_extension(format!("json.{}", std::process::id()));
    std::fs::write(&aside, serde_json::to_vec_pretty(record)?)?;
    std::fs::rename(&aside, path)
}

/// Write the record `first` makes at `path` only when none is there yet
/// (what it reads — a scan of the sessions — is not read again each start).
fn settle_new(path: &Path, first: impl FnOnce() -> Record) {
    if read(path).is_some() {
        return;
    }
    if let Err(e) = write(path, &first()) {
        tracing::warn!("[welcome] could not keep {}: {e}", path.display());
    }
}

/// Every read-modify-write of a record holds this, and only that: it is
/// never held across a turn ([`greet_at`] drops it before starting one, and
/// the turn's door calls [`heard`]).
static LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Nothing answers until [`settle_at_start`] has run: a record first seen
/// by a page in the engine's first moments would be settled without what
/// only the start knows.
static SETTLED: AtomicBool = AtomicBool::new(false);

/// Apply `change` to the record at `path` (made with `first` when there is
/// none), under the lock; written when it changed. What `change` answers.
async fn with_record<T>(
    path: &Path,
    first: impl FnOnce() -> Stage,
    change: impl FnOnce(&mut Record) -> (bool, T),
) -> T {
    let _guard = LOCK.lock().await;
    let (mut record, new) = match read(path) {
        Some(record) => (record, false),
        None => (Record::new(first(), Settled::FirstSight), true),
    };
    let (changed, out) = change(&mut record);
    if changed || new {
        if let Err(e) = write(path, &record) {
            tracing::warn!("[welcome] could not keep {}: {e}", path.display());
        }
    }
    out
}

// ---- what is known ---------------------------------------------------------------

/// Whether a kept session of `who` holds a row someone wrote: a person's
/// line or an agent's, not a prompt the engine wrote and not a tool's row.
/// A day made and still empty is no history.
fn history(who: &DataAccount) -> bool {
    let store = crate::state_fs::SessionStore::global();
    let Ok(sessions) = store.list_sessions() else {
        return false;
    };
    sessions.iter().any(|meta| {
        super::day_session::may_enter_as(&meta.id, who.clone())
            && store.get_chat_history(&meta.id).is_ok_and(|rows| {
                rows.iter().any(|r| {
                    let wrote = matches!(r.author(), crate::state_fs::RowAuthor::Person | crate::state_fs::RowAuthor::Agent(_));
                    wrote && !r.is_observation && !super::resident::is_engine_prompt(&r.from_id, &r.content)
                })
            })
    })
}

/// Whether Yinyue is met here: her latch, as the gate read it (an agent
/// the gate has not been told of yet reads unmet).
fn yinyue_met(state: &ServerState) -> bool {
    state
        .manager
        .met
        .status()
        .iter()
        .any(|a| a.id == crate::engine::agent::COMPANION_AGENT_ID && a.met.is_some())
}

/// The first stage of an account first seen after the start.
fn at_first_sight(state: &ServerState, who: &DataAccount) -> Stage {
    let home = data::home();
    first_stage(Evidence {
        history: history(who),
        signed_in_at_start: false,
        signed_out_with_home: *who == DataAccount::Local && matches!(home, Some(DataAccount::Account(_))),
        met: yinyue_met(state),
    })
}

async fn can_speak(state: &ServerState) -> bool {
    state.manager.models.read().await.any_credentialed()
}

fn changed(state: &ServerState) {
    let _ = state.events_tx.send(ServerEvent::StateUpdated);
}

// ---- the entries -------------------------------------------------------------------

/// At engine start, before the home account is latched: settle the home
/// account's record (Over: an account was signed in here before this
/// build) and the record of the account this Mac stands as. Each only when
/// it has none. Called from `background.rs` alone.
pub(crate) fn settle_at_start(state: &ServerState) {
    let mac = data::this_mac();
    let home = data::home();
    if let Some(home @ DataAccount::Account(_)) = &home {
        if let Some(path) = place_of(home) {
            settle_new(&path, || Record::new(Stage::Over, Settled::AtStart));
        }
    }
    if let Some(path) = place_of(&mac) {
        settle_new(&path, || {
            let evidence = Evidence {
                history: history(&mac),
                signed_in_at_start: matches!(mac, DataAccount::Account(_)),
                signed_out_with_home: mac == DataAccount::Local && matches!(home, Some(DataAccount::Account(_))),
                met: yinyue_met(state),
            };
            Record::new(first_stage(evidence), Settled::AtStart)
        });
    }
    SETTLED.store(true, Ordering::SeqCst);
}

/// What this Mac's own page is told.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct WelcomeView {
    pub stage: Stage,
    pub asked: Vec<Question>,
    /// A model has a sign-in or a key: no sign-in button is drawn, and her
    /// greeting may start.
    pub can_speak: bool,
}

/// The welcome as this Mac's owner's page draws it; `None` for anyone else,
/// before the start has settled, and while no account is home. Called from
/// `rtc/page_state.rs` alone.
pub(crate) async fn view(state: &ServerState, person: &Person) -> Option<WelcomeView> {
    if !person.is_owner() || !SETTLED.load(Ordering::SeqCst) {
        return None;
    }
    let who = data::this_mac();
    let path = place_of(&who)?;
    let met = yinyue_met(state);
    let record = with_record(&path, || at_first_sight(state, &who), |r| {
        let moved = met && r.to(Stage::Over);
        (moved, r.clone())
    })
    .await;
    Some(WelcomeView {
        stage: record.stage,
        asked: record.asked.into_iter().collect(),
        can_speak: can_speak(state).await,
    })
}

/// A person's line reaching a session: counted when it is this Mac's
/// owner's own (`typed`: not relayed, not resent, not a prompt the engine
/// wrote), in a chat of theirs (a fresh Mac's first chat is a plain one, not
/// the day). Called from `chat/handler.rs::start_turn` alone.
pub(crate) async fn heard(state: &ServerState, session: &str, req: &super::chat::types::ChatRequest, typed: bool) {
    if !typed || req.mission_id.is_some() || !SETTLED.load(Ordering::SeqCst) {
        return;
    }
    let person = Person::from_wire(req.user_id.as_deref());
    if !person.is_owner() || !super::day_session::may_enter(session, &person) {
        return;
    }
    let line = match req.welcome_question {
        Some(q) => Line::Asked(q),
        None => Line::Typed,
    };
    let could_answer = can_speak(state).await;
    let who = data::this_mac();
    let Some(path) = place_of(&who) else {
        return;
    };
    let moved = with_record(&path, || at_first_sight(state, &who), |r| {
        let moved = r.hear(line, could_answer);
        (moved, moved)
    })
    .await;
    if moved {
        changed(state);
    }
}

/// Why her greeting did not start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NotDue {
    /// Only this Mac's owner rings it.
    NotTheOwner,
    /// The engine has not settled who is new yet, or no account is home.
    NotSettled,
    /// Not a welcome (any more): started before, or over.
    NotWelcome,
    /// No model can answer yet: no sign-in, no key.
    NoModel,
}

/// Start her greeting when it is due: the owner's welcome, and a model that
/// can answer. Called from `api/welcome.rs` alone.
pub(crate) async fn greet(state: &Arc<ServerState>, person: &Person, shown: Option<&str>) -> Result<(), NotDue> {
    if !person.is_owner() {
        return Err(NotDue::NotTheOwner);
    }
    if !SETTLED.load(Ordering::SeqCst) {
        return Err(NotDue::NotSettled);
    }
    let who = data::this_mac();
    let Some(path) = place_of(&who) else {
        return Err(NotDue::NotSettled);
    };
    let at = greeting_place(state, person, shown).await;
    let speak = can_speak(state).await;
    if !speak {
        return Err(NotDue::NoModel);
    }
    let met = yinyue_met(state);
    let first = || at_first_sight(state, &who);
    let facts = Facts {
        signed_in: matches!(who, DataAccount::Account(_)),
        phone_paired: phone_paired(),
    };
    let start = |kickoff: String| {
        let state = state.clone();
        async move {
            let req = super::chat::types::ChatRequest {
                agent_id: LEAD.to_string(),
                session_id: at,
                ..super::chat::types::ChatRequest::saying(&kickoff)
            };
            super::chat::start_turn(state, req, super::chat::TurnOrigin::Person).await;
        }
    };
    let started = greet_at(&path, (first, met, speak), &facts, start).await;
    if started.is_ok() {
        changed(state);
    }
    started
}

/// Where she greets: the chat the page shows, where the card stood, when it
/// is theirs; else the day's (a fresh Mac has no chat yet, and the page then
/// opens the day); else a chat of its own.
async fn greeting_place(state: &ServerState, person: &Person, shown: Option<&str>) -> Option<String> {
    let kept = |sid: &str| state.manager.global_sessions.get_session_meta(sid).ok().flatten().is_some();
    if let Some(sid) = shown.filter(|sid| kept(sid) && super::day_session::may_enter(sid, person)) {
        return Some(sid.to_string());
    }
    super::day_session::day_for(&state.manager, person, None).await
}

/// The agent who greets: the day's lead.
const LEAD: &str = "ling";

/// [`greet`] at the record `path`: the claim under the lock, then the turn
/// with the lock released (the turn's door takes it again in [`heard`]).
async fn greet_at<F: std::future::Future<Output = ()>>(
    path: &Path,
    (first, met, can_speak): (impl FnOnce() -> Stage, bool, bool),
    facts: &Facts,
    start: impl FnOnce(String) -> F,
) -> Result<(), NotDue> {
    let claimed = with_record(path, first, |r| {
        if met && r.to(Stage::Over) {
            return (true, false);
        }
        let claimed = r.claim(can_speak);
        (claimed, claimed)
    })
    .await;
    if !claimed {
        return Err(NotDue::NotWelcome);
    }
    tracing::info!("[welcome] Ling greets a newcomer");
    start(kickoff(facts)).await;
    Ok(())
}

/// Whether a phone of this account is paired with this Mac.
fn phone_paired() -> bool {
    crate::state_fs::devices::load_devices().iter().any(|d| {
        d.kind() == crate::state_fs::devices::DeviceKind::Phone && crate::server::person::of_row(d).is_owner()
    })
}

/// The facts her greeting is given.
#[derive(Clone, Copy, Debug, Default)]
struct Facts {
    /// Signed in to Linggen; else a model of their own answers.
    signed_in: bool,
    phone_paired: bool,
}

/// Her greeting's kickoff: facts, and where the rest is read — never a
/// sentence for her to say (her words are the model's).
fn kickoff(facts: &Facts) -> String {
    let how = match facts.signed_in {
        true => "they are signed in to Linggen",
        false => "they are not signed in; a model of their own is set up",
    };
    let phone = match facts.phone_paired {
        true => "their phone is paired with this Mac",
        false => "no phone is paired with this Mac",
    };
    format!(
        "[HIDDEN] This just happened: a person opened Linggen on this Mac for the first time, and you can answer now.\n\n\
         What is true: this is their first run on this Mac; {how}; {phone}; they have not met Yinyue yet.\n\n\
         Read https://linggen.dev/guide.md with WebFetch first, then answer from it, in your own words: what \
         Linggen is and how it differs from other apps, what they can do here, how to bring in their phone, and \
         where to find Yinyue. If they already wrote to you above, answer that too. Keep it to a few sentences."
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(stage: Stage) -> Record {
        Record::new(stage, Settled::AtStart)
    }

    #[test]
    fn any_sign_of_an_earlier_use_is_over() {
        assert_eq!(first_stage(Evidence::default()), Stage::Welcome);
        for e in [
            Evidence { history: true, ..Default::default() },
            Evidence { signed_in_at_start: true, ..Default::default() },
            Evidence { signed_out_with_home: true, ..Default::default() },
            Evidence { met: true, ..Default::default() },
        ] {
            assert_eq!(first_stage(e), Stage::Over, "{e:?}");
        }
    }

    #[test]
    fn a_stage_never_moves_back() {
        for from in [Stage::Welcome, Stage::Asking, Stage::Over] {
            for to in [Stage::Welcome, Stage::Asking, Stage::Over] {
                let mut r = record(from);
                assert_eq!(r.to(to), to > from, "{from:?} → {to:?}");
                assert_eq!(r.stage, from.max(to));
            }
        }
    }

    #[test]
    fn a_line_typed_while_a_model_could_answer_ends_it() {
        let mut r = record(Stage::Welcome);
        assert!(r.hear(Line::Typed, true));
        assert_eq!(r.stage, Stage::Over);
    }

    /// Typed while signed out with no key (mac-3): no one answered, so the
    /// welcome stands and her greeting follows the sign-in.
    #[test]
    fn a_line_typed_while_no_model_could_answer_leaves_it() {
        let mut r = record(Stage::Welcome);
        assert!(!r.hear(Line::Typed, false));
        assert_eq!(r.stage, Stage::Welcome);
        assert!(r.claim(true), "the greeting is still due after the sign-in");
    }

    #[test]
    fn the_three_questions_end_it_one_at_a_time() {
        let mut r = record(Stage::Asking);
        assert!(r.hear(Line::Asked(Question::Yinyue), true));
        assert!(!r.hear(Line::Asked(Question::Yinyue), true), "the same question twice counts once");
        assert_eq!(r.stage, Stage::Asking);
        assert!(r.hear(Line::Asked(Question::Different), true));
        assert_eq!(r.stage, Stage::Asking);
        assert!(r.hear(Line::Asked(Question::WhatCanIDo), true));
        assert_eq!(r.stage, Stage::Over);
        assert!(!r.hear(Line::Typed, true), "over stays over");
    }

    #[test]
    fn the_greeting_is_claimed_once_and_only_with_a_model() {
        let mut r = record(Stage::Welcome);
        assert!(!r.claim(false));
        assert_eq!(r.stage, Stage::Welcome);
        assert!(r.claim(true));
        assert_eq!(r.stage, Stage::Asking);
        assert!(!r.claim(true));
        assert!(!record(Stage::Over).claim(true));
    }

    #[test]
    fn the_kickoff_is_facts_and_where_to_read() {
        let k = kickoff(&Facts { signed_in: true, phone_paired: false });
        assert!(k.starts_with("[HIDDEN] "));
        assert!(k.contains("https://linggen.dev/guide.md") && k.contains("WebFetch"));
        assert!(k.contains("signed in to Linggen") && k.contains("no phone is paired"));
        assert!(k.contains("not met Yinyue"));
        let own = kickoff(&Facts { signed_in: false, phone_paired: true });
        assert!(own.contains("a model of their own") && own.contains("their phone is paired"));
        assert!(!k.contains('"') && !k.contains('“'), "no sentence is given her to say");
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ling-welcome-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir.join("welcome").join(FILE)
    }

    #[test]
    fn a_record_is_written_only_when_none_is_there() {
        let path = scratch("settle");
        settle_new(&path, || record(Stage::Welcome));
        settle_new(&path, || record(Stage::Over));
        assert_eq!(read(&path).unwrap().stage, Stage::Welcome);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("\"stage\": \"welcome\"") && text.contains("\"settled\": \"at_start\""), "{text}");
    }

    /// Two rings at once (two windows, a reload): one turn.
    #[tokio::test]
    async fn two_greetings_at_once_start_one_turn() {
        let path = scratch("twice");
        settle_new(&path, || record(Stage::Welcome));
        let turns = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let ring = |turns: std::sync::Arc<std::sync::atomic::AtomicUsize>| {
            let path = path.clone();
            async move {
                greet_at(&path, (|| Stage::Welcome, false, true), &Facts::default(), |_| async move {
                    turns.fetch_add(1, Ordering::SeqCst);
                })
                .await
            }
        };
        let (a, b) = tokio::join!(ring(turns.clone()), ring(turns.clone()));
        assert_eq!(turns.load(Ordering::SeqCst), 1);
        assert!(a.is_ok() != b.is_ok());
        assert_eq!(read(&path).unwrap().stage, Stage::Asking, "claimed before the turn");
    }

    /// The turn's door takes the record's lock again (`heard`): the claim
    /// must have let it go, or the first greeting hangs.
    #[tokio::test]
    async fn the_greeting_holds_no_lock_while_its_turn_starts() {
        let path = scratch("deadlock");
        settle_new(&path, || record(Stage::Welcome));
        let inner = path.clone();
        let facts = Facts::default();
        let run = greet_at(&path, (|| Stage::Welcome, false, true), &facts, |_| async move {
            with_record(&inner, || Stage::Welcome, |r| (r.hear(Line::Typed, true), ())).await;
        });
        let done = tokio::time::timeout(std::time::Duration::from_secs(5), run).await;
        assert!(matches!(done, Ok(Ok(()))), "the greeting's turn could not take the record's lock");
    }

    #[tokio::test]
    async fn no_greeting_without_a_model_or_once_met() {
        let path = scratch("nomodel");
        settle_new(&path, || record(Stage::Welcome));
        let started = greet_at(&path, (|| Stage::Welcome, false, false), &Facts::default(), |_| async {
            panic!("no turn without a model");
        })
        .await;
        assert_eq!(started, Err(NotDue::NotWelcome));
        assert_eq!(read(&path).unwrap().stage, Stage::Welcome);
        let met = greet_at(&path, (|| Stage::Welcome, true, true), &Facts::default(), |_| async {
            panic!("no turn once she is met");
        })
        .await;
        assert_eq!(met, Err(NotDue::NotWelcome));
        assert_eq!(read(&path).unwrap().stage, Stage::Over);
    }

    // ---- locks -----------------------------------------------------------------

    /// The page's copy of the question ids is this list, and only it.
    #[test]
    fn the_page_sends_these_three_questions() {
        let ui = include_str!("../../ui/src/lib/welcome.mts");
        let line = ui.lines().find(|l| l.contains("QUESTION_IDS =")).expect("welcome.mts declares QUESTION_IDS");
        let wire: Vec<String> = QUESTIONS
            .iter()
            .map(|q| serde_json::to_value(q).unwrap().as_str().unwrap().to_string())
            .collect();
        let declared: Vec<&str> = line.split('\'').skip(1).step_by(2).collect();
        assert_eq!(declared, wire, "{line}");
    }

    /// Each entry has its one caller, and the record's file and store are
    /// named here alone.
    #[test]
    fn each_entry_is_called_from_its_one_place() {
        let code = crate::server::lock_scan::production_code(&["src", "crates/linggen-engine/src"]);
        let callers = |needle: &str| -> Vec<String> {
            code.iter()
                .filter(|(f, c)| !f.ends_with("tests.rs") && c.contains(needle))
                .map(|(f, _)| f.clone())
                .collect()
        };
        assert_eq!(callers("welcome::heard("), ["src/server/chat/handler.rs"]);
        assert_eq!(callers("welcome::greet("), ["src/server/api/welcome.rs"]);
        assert_eq!(callers("welcome::view("), ["src/server/rtc/page_state.rs"]);
        assert_eq!(callers("welcome::settle_at_start("), ["src/server/background.rs"]);
        assert_eq!(callers("\"welcome.json\""), ["src/server/welcome.rs"]);
        let mut store = callers("Store::Welcome");
        store.sort();
        assert_eq!(store, ["crates/linggen-engine/src/account/data.rs", "src/server/welcome.rs"]);
    }
}
