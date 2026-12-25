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
//! - **Her greeting** ([`greet`]) and a starter tip ([`act`]) are events of
//!   Ling's one list, started through its one entry (`ling_events::speak`);
//!   when, and with which facts, is decided here. The greeting is one light
//!   reply to a facts-only kickoff ([`kickoff`]), with no tool in it, started
//!   once: the claim to Asking is kept before it runs, so no open, window or
//!   restart starts it again, and a failed one is never retried.
//! - **Round two** ([`Journey`]): the answers to tap under her question, that
//!   day; on the first later day, the name; then a tip a day.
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
use crate::server::ling_events::{self, LingEvent};
use crate::server::person::Person;
use crate::server::{ServerEvent, ServerState};
use crate::state_fs::RowAuthor;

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
    /// Round two of the first meeting. Absent in an older record: that account
    /// is excluded and never invited into the new steps.
    #[serde(default)]
    round2: Option<Journey>,
}

/// A step of the first-meeting interaction: unseen, offered, answered or skipped.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Step {
    Unseen,
    Offered,
    Answered,
    Skipped,
}

fn unseen() -> Step {
    Step::Unseen
}

/// What round two keeps for one enrolled account. The name lives in identity
/// (`account::preferred`), the survey answer in analytics; only completion stays here.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Journey {
    key: String,
    enrolled_at: chrono::DateTime<chrono::Utc>,
    #[serde(default = "unseen")]
    name_step: Step,
    #[serde(default = "unseen")]
    survey_step: Step,
    /// The local day she greeted them; the day they enrolled until then.
    #[serde(default)]
    met_day: Option<chrono::NaiveDate>,
    /// The local day the name was asked: it is gone the next.
    #[serde(default)]
    name_day: Option<chrono::NaiveDate>,
    #[serde(default)]
    tips_stopped: bool,
    #[serde(default)]
    tips_seen: BTreeSet<String>,
    #[serde(default)]
    last_tip_day: Option<chrono::NaiveDate>,
    #[serde(default)]
    last_tip_at: Option<chrono::DateTime<chrono::Utc>>,
    #[serde(default)]
    tip_topic: Option<String>,
    #[serde(default)]
    apps_opened: BTreeSet<String>,
}

impl Journey {
    fn enrolled() -> Self {
        Self {
            key: uuid::Uuid::new_v4().to_string(),
            enrolled_at: chrono::Utc::now(),
            name_step: Step::Unseen,
            survey_step: Step::Unseen,
            met_day: None,
            name_day: None,
            tips_stopped: false,
            tips_seen: BTreeSet::new(),
            last_tip_day: None,
            last_tip_at: None,
            tip_topic: None,
            apps_opened: BTreeSet::new(),
        }
    }

    /// What a new day changes, by the phone's rule (`linggen-mobile`
    /// `doc/ling.md` § The first day): the answers under her question were
    /// that day's, and the name is asked on the first later day they come,
    /// that day only. `may_ask`: an account could keep the name, and none is
    /// known. Whether anything changed.
    fn on_day(&mut self, today: chrono::NaiveDate, may_ask: impl FnOnce() -> bool) -> bool {
        let met = self.met_day.unwrap_or_else(|| self.enrolled_at.with_timezone(&chrono::Local).date_naive());
        if today <= met {
            return false;
        }
        let was = (self.survey_step, self.name_step);
        if self.survey_step == Step::Offered {
            self.survey_step = Step::Skipped;
        }
        match self.name_step {
            Step::Unseen if may_ask() => {
                self.name_step = Step::Offered;
                self.name_day = Some(today);
            }
            Step::Offered if self.name_day != Some(today) => self.name_step = Step::Skipped,
            _ => {}
        }
        was != (self.survey_step, self.name_step)
    }
}

/// What the page sends when its welcome control is used. One closed set:
/// the name (identity), one survey choice or skip (analytics), today's tip
/// (one hidden Ling turn), stop tips.
#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Action {
    Name { value: String },
    Survey { purpose: crate::telemetry::Purpose },
    SurveySkip,
    Tip,
    StopTips,
}

/// One typed destination a starter tip can open.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Door {
    App { skill: String },
    Pair,
    ChatGpt,
}

/// The tip delivered on this day, drawn as one control.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct TipView {
    pub topic: String,
    pub door: Door,
    /// A trial account: the turn needs an explicit request (`requested`).
    pub needs_request: bool,
}

/// Act on the welcome record behind `key` (or, for tips, the current enrolled
/// account). Called from `api/welcome.rs` alone.
pub(crate) async fn act(state: &Arc<ServerState>, key: &str, action: Action) -> Option<()> {
    let who = data::this_mac();
    let path = place_of(&who)?;
    let _guard = LOCK.lock().await;
    let mut r = read(&path)?;
    if data::this_mac() != who {
        return None;
    }
    let j = r.round2.as_mut().filter(|j| j.key == key)?;
    match action {
        Action::Name { value } => {
            if j.name_step != Step::Offered {
                return None;
            }
            let blank = value.trim().is_empty();
            if !blank && crate::account::preferred::save(&who, &value).is_err() {
                return None;
            }
            j.name_step = if blank { Step::Skipped } else { Step::Answered };
            if !blank {
                // Follows the account: push to linggen.dev in the background;
                // a failure leaves the local edit pending for the next sync
                // and the answer stands.
                let who = who.clone();
                tokio::spawn(async move {
                    let _ = crate::account::preferred::sync(&who).await;
                });
            }
        }
        Action::Survey { purpose } => {
            if j.survey_step != Step::Offered {
                return None;
            }
            j.survey_step = Step::Answered;
            write(&path, &r).ok()?;
            drop(_guard);
            // The consent boundary is the telemetry handle's own (`enabled`):
            // nothing leaves while sharing is off.
            crate::telemetry::global().survey(purpose);
            changed(state);
            return Some(());
        }
        Action::SurveySkip => {
            if j.survey_step != Step::Offered {
                return None;
            }
            j.survey_step = Step::Skipped;
        }
        Action::Tip => {
            let world = tip_world(state).await;
            let today = chrono::Local::now().date_naive();
            if !tip_eligible(r.stage, j, today) {
                return None;
            }
            let tip = today_tip(j, &world)?;
            j.tips_seen.insert(tip.topic.clone());
            j.last_tip_day = Some(today);
            j.last_tip_at = Some(chrono::Utc::now());
            j.tip_topic = Some(tip.topic.clone());
            // Claimed together with the day before the turn starts; written
            // before it so a second tap, window or restart cannot repeat it.
            drop(_guard);
            if write(&path, &r).is_err() {
                return None;
            }
            changed(state);
            let place = greeting_place(state, &Person::from_wire(None), None).await;
            if let Some(session_id) = place {
                let kickoff = tip_kickoff(&tip, &world);
                let state = state.clone();
                tokio::spawn(async move {
                    ling_events::speak(&state, LingEvent::StarterTip, Some(session_id), kickoff).await;
                });
            }
            return Some(());
        }
        Action::StopTips => {
            j.tips_stopped = true;
            j.tip_topic = None;
        }
    }
    write(&path, &r).ok()?;
    changed(state);
    Some(())
}

/// The apps a Mac starter tip may introduce, in the launcher's welcome order.
/// A closed list of the shipped apps' skill names (the phone's `AppDoor`).
const TIP_APPS: [&str; 6] = ["lingjing", "lingyu", "health", "cfo", "dj", "apple-shifu"];

/// What is true of this Mac right now, for one starter-tip decision. Read
/// fresh, never stored.
struct TipWorld {
    /// A phone of this account is paired with this Mac.
    paired: bool,
    /// The apps this Mac has, by skill name.
    apps: Vec<String>,
    /// Signed in to ChatGPT.
    chatgpt_signed_in: bool,
    /// Yinyue is met here.
    yinyue_met: bool,
}

async fn tip_world(state: &ServerState) -> TipWorld {
    let apps = state
        .skills
        .list_skills()
        .await
        .into_iter()
        .filter(|s| s.app.as_ref().is_some_and(|a| a.launcher == "web" && a.list))
        .map(|s| s.name)
        .collect();
    TipWorld {
        paired: phone_paired(),
        apps,
        chatgpt_signed_in: crate::provider::codex_auth::chatgpt_signed_in(),
        yinyue_met: yinyue_met(state),
    }
}

/// Whether a starter tip may be offered now: after the first-meeting day,
/// never during the name or survey step, at most one a day, at least 24 h
/// after the last one, and never after `stop_tips`.
fn tip_eligible(stage: Stage, j: &Journey, today: chrono::NaiveDate) -> bool {
    if j.tips_stopped || stage == Stage::Welcome {
        return false;
    }
    let enrolled_day = j.enrolled_at.with_timezone(&chrono::Local).date_naive();
    if today == enrolled_day {
        return false;
    }
    if matches!(j.name_step, Step::Offered) || matches!(j.survey_step, Step::Offered) {
        return false;
    }
    if j.last_tip_day == Some(today) {
        return false;
    }
    if let Some(at) = j.last_tip_at {
        let now = chrono::Utc::now();
        if now < at || now - at < chrono::Duration::hours(24) {
            return false;
        }
    }
    true
}

/// The one topic due today: the first available, not yet seen and not
/// already complete — an app the person has opened is one. Order: Lingjing (where Yinyue is), ChatGPT sign-in,
/// pairing a phone, then the remaining apps this Mac has.
fn today_tip(j: &Journey, world: &TipWorld) -> Option<TipView> {
    let needs_request = !matches!(crate::account::cloud_purse().as_deref(), Some("plan" | "developer"));
    let seen = |t: &str| j.tips_seen.contains(t);
    let app_due = |a: &str| !seen(a) && !j.apps_opened.contains(a) && world.apps.iter().any(|have| have == a);
    let door = |kind: Door| TipView { topic: String::new(), door: kind, needs_request };
    if app_due("lingjing") && !world.yinyue_met {
        return Some(TipView { topic: "lingjing".into(), ..door(Door::App { skill: "lingjing".into() }) });
    }
    if !seen("chatgpt") && !world.chatgpt_signed_in {
        return Some(TipView { topic: "chatgpt".into(), ..door(Door::ChatGpt) });
    }
    if !seen("pair") && !world.paired {
        return Some(TipView { topic: "pair".into(), ..door(Door::Pair) });
    }
    for app in TIP_APPS.iter().skip(1) {
        if app_due(app) {
            return Some(TipView { topic: (*app).into(), ..door(Door::App { skill: (*app).into() }) });
        }
    }
    None
}

/// What today's tip turn is given: facts for one topic, never a sentence.
fn tip_kickoff(tip: &TipView, world: &TipWorld) -> String {
    let what = match (&tip.door, tip.topic.as_str()) {
        (Door::App { .. }, "lingjing") => {
            "Lingjing (in Chinese, 灵境) is the story game on this Mac; Yinyue is found there and has not yet been met.".to_string()
        }
        (Door::App { skill }, _) => format!("The app `{skill}` is on this Mac and has not been opened yet."),
        (Door::ChatGpt, _) => "ChatGPT sign-in is available in Settings → Models and the person is not signed in.".to_string(),
        (Door::Pair, _) => {
            if world.paired {
                "Their phone is already paired with this Mac.".to_string()
            } else {
                "No phone is paired with this Mac yet; bringing in their phone is possible, and the Mac works without it.".to_string()
            }
        }
    };
    let label = match &tip.door {
        Door::App { skill } => skill.as_str(),
        Door::ChatGpt => "Settings → Models",
        Door::Pair => "Settings → Phone",
    };
    format!(
        "[HIDDEN] This is one optional starter tip for a person who joined Linggen yesterday or earlier — not their first introduction.\n\n\
         What is true: {what}\n\n\
         Say one useful thing in one or two short lines, in their language, as Ling. Do not list other apps, do not imply \
         they already used it, never speak for Yinyue, and do not promise a capability the account lacks. They may stop \
         all future tips (the page offers `{label}` and a stop control)."
    )
}

/// An app's page came up for this Mac's owner: an enrolled account retires that
/// app's starter tip. Called from `app_pages.rs` alone (the one open boundary).
pub(crate) async fn app_opened(state: &ServerState, skill: &str) {
    if !SETTLED.load(Ordering::SeqCst) {
        return;
    }
    let who = data::this_mac();
    let Some(path) = place_of(&who) else { return };
    let Some(stage) = read(&path).map(|r| r.round2.is_some()) else { return };
    if !stage {
        return;
    }
    let mut changed_record = false;
    {
        let _guard = LOCK.lock().await;
        let mut r = match read(&path) {
            Some(r) => r,
            None => return,
        };
        if data::this_mac() != who {
            return;
        }
        if let Some(j) = r.round2.as_mut() {
            if j.apps_opened.insert(skill.to_string()) {
                changed_record = true;
            }
        }
        if changed_record && write(&path, &r).is_err() {
            return;
        }
    }
    let _ = state;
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
        Self { v: 1, stage, asked: BTreeSet::new(), settled, round2: None }
    }

    /// A record made where none was kept before, in the one place round two
    /// is decided: a genuinely new account (still at `Welcome`) with no phone
    /// paired is enrolled. A record already kept — an older welcome.v1, or a
    /// used account settled `Over` — is never enrolled here.
    fn start(stage: Stage, settled: Settled) -> Self {
        let mut r = Self::new(stage, settled);
        if stage == Stage::Welcome && !phone_paired() {
            r.round2 = Some(Journey::enrolled());
        }
        r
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
            Line::Typed if could_answer => {
                let moved = self.to(Stage::Over);
                if let Some(j) = self.round2.as_mut() {
                    // They answered in their own words, or moved on.
                    if matches!(j.survey_step, Step::Unseen | Step::Offered) {
                        j.survey_step = Step::Skipped;
                    }
                }
                moved
            }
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
    /// Claims it (Asking) when it may; the answers to her one question stand
    /// under it.
    fn claim(&mut self, can_speak: bool) -> bool {
        if !(self.stage == Stage::Welcome && can_speak && self.to(Stage::Asking)) {
            return false;
        }
        if let Some(j) = self.round2.as_mut() {
            j.met_day = Some(chrono::Local::now().date_naive());
            if j.survey_step == Step::Unseen {
                j.survey_step = Step::Offered;
            }
        }
        true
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
        None => (Record::start(first(), Settled::FirstSight), true),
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
            && holds_a_line(&meta.id, |by| matches!(by, RowAuthor::Person | RowAuthor::Agent(_)))
    })
}

/// Whether session `sid` holds a line of someone `whose` names: not a prompt
/// the engine wrote, and not a tool's row.
fn holds_a_line(sid: &str, whose: impl Fn(&RowAuthor) -> bool) -> bool {
    crate::state_fs::SessionStore::global().get_chat_history(sid).is_ok_and(|rows| {
        rows.iter().any(|r| {
            whose(&r.author()) && !r.is_observation && !super::resident::is_engine_prompt(&r.from_id, &r.content)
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

/// How far `who`'s welcome went, as kept or as first sight would settle it;
/// `None` before the start has settled and while no account is home.
fn stage_of(state: &ServerState, who: &DataAccount) -> Option<Stage> {
    if !SETTLED.load(Ordering::SeqCst) {
        return None;
    }
    let path = place_of(who)?;
    Some(read(&path).map_or_else(|| at_first_sight(state, who), |r| r.stage))
}

/// Whether Ling has met `who` here: her greeting came, or none was due. No
/// other event is told a newcomer before it. Asked by `ling_events` alone.
pub(crate) fn is_met(state: &ServerState, who: &DataAccount) -> bool {
    stage_of(state, who).is_some_and(|s| s != Stage::Welcome)
}

/// Whether `who`'s welcome is over: not a newcomer (any more). Asked by
/// `ling_events` alone.
pub(crate) fn is_over(state: &ServerState, who: &DataAccount) -> bool {
    stage_of(state, who) == Some(Stage::Over)
}

async fn can_speak(state: &ServerState) -> bool {
    state.manager.models.read().await.any_credentialed()
}

/// Whether her greeting has a model to run on, or a reason known for having
/// none. Just signed in, the allowance is not read yet: nothing is claimed on
/// that, or she would never greet. A spent one is known: the welcome goes on,
/// and `ling_events` tells of it.
async fn may_answer(state: &ServerState) -> bool {
    use crate::account::CloudVerdict;
    ling_events::can_answer(state).await || crate::account::cloud_verdict_known() != CloudVerdict::NoPlan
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
            let stage = first_stage(evidence);
            Record::start(stage, Settled::AtStart)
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
    /// Round two's enrollment key, when this account is enrolled.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// The name field stands under the thread (the first later day).
    pub ask_name: bool,
    /// The survey choices stand under her greeting.
    pub ask_survey: bool,
    /// Today's starter tip, once the first-meeting day has passed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tip: Option<TipView>,
}

/// The welcome as this Mac's owner's page draws it; `None` for anyone else,
/// before the start has settled, and while no account is home. Called from
/// `rtc/page_state.rs` alone.
pub(crate) async fn view(state: &ServerState, person: &Person) -> Option<WelcomeView> {
    if !person.is_owner() || !SETTLED.load(Ordering::SeqCst) {
        return None;
    }
    view_for(state).await.ok().flatten()
}

/// The owner's page view, as [`view`] reads it (an error when this Mac has no
/// home account to keep a record in).
pub(crate) async fn view_for(state: &ServerState) -> anyhow::Result<Option<WelcomeView>> {
    let who = data::this_mac();
    let path = place_of(&who).ok_or_else(|| anyhow::anyhow!("no home account"))?;
    let met = yinyue_met(state);
    let record = with_record(&path, || at_first_sight(state, &who), |r| {
        let mut moved = met && r.to(Stage::Over);
        if let (true, Some(j)) = (r.stage != Stage::Welcome, r.round2.as_mut()) {
            let may_ask = || matches!(who, DataAccount::Account(_)) && crate::account::preferred::known(&who).is_none();
            moved |= j.on_day(chrono::Local::now().date_naive(), may_ask);
        }
        (moved, r.clone())
    })
    .await;
    let tip = match record.round2.as_ref() {
        Some(j) => {
            let world = tip_world(state).await;
            let today = chrono::Local::now().date_naive();
            tip_eligible(record.stage, j, today).then(|| today_tip(j, &world)).flatten()
        }
        None => None,
    };
    Ok(Some(WelcomeView {
        tip,
        stage: record.stage,
        asked: record.asked.into_iter().collect(),
        key: record.round2.as_ref().map(|j| j.key.clone()),
        ask_name: record.round2.as_ref().is_some_and(|j| j.name_step == Step::Offered),
        ask_survey: record.round2.as_ref().is_some_and(|j| j.survey_step == Step::Offered),
        can_speak: can_speak(state).await,
    }))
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
    /// No model can answer yet: no sign-in, no key, or the allowance unread.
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
    if stage_of(state, &who) != Some(Stage::Welcome) {
        return Err(NotDue::NotWelcome);
    }
    let at = greeting_place(state, person, shown).await;
    let speak = can_speak(state).await && may_answer(state).await;
    if !speak {
        return Err(NotDue::NoModel);
    }
    let met = yinyue_met(state);
    let first = || at_first_sight(state, &who);
    let facts = Facts {
        known_name: crate::account::preferred::known(&who),
        wrote_first: at.as_deref().is_some_and(|sid| holds_a_line(sid, |by| *by == RowAuthor::Person)),
    };
    let start = |kickoff: String| {
        let state = state.clone();
        async move {
            ling_events::speak(&state, LingEvent::Installed, at, kickoff).await;
        }
    };
    let started = greet_at(&path, (first, met, speak), &facts, start).await;
    if started.is_ok() {
        changed(state);
    }
    started
}

/// Where she speaks first (her greeting here, her other events by
/// `server::ling_events`): the chat the page shows, where the card stood, when it
/// is theirs; else the day's (a fresh Mac has no chat yet, and the page then
/// opens the day); else a chat of its own.
pub(super) async fn greeting_place(state: &ServerState, person: &Person, shown: Option<&str>) -> Option<String> {
    let kept = |sid: &str| state.manager.global_sessions.get_session_meta(sid).ok().flatten().is_some();
    if let Some(sid) = shown.filter(|sid| kept(sid) && super::day_session::may_enter(sid, person)) {
        return Some(sid.to_string());
    }
    super::day_session::day_for(&state.manager, person, None).await
}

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
    start(kickoff(facts, &crate::language::effective())).await;
    Ok(())
}

/// Whether a phone of this account is paired with this Mac.
fn phone_paired() -> bool {
    crate::state_fs::devices::load_devices().iter().any(|d| {
        d.kind() == crate::state_fs::devices::DeviceKind::Phone && crate::server::person::of_row(d).is_owner()
    })
}

/// The facts her greeting is given.
#[derive(Clone, Debug, Default)]
struct Facts {
    /// The account's explicit preferred name, when one is known.
    known_name: Option<String>,
    /// They typed in this chat before any model could answer (mac-3).
    wrote_first: bool,
}

/// The one question a newcomer is asked first, on the Mac and on the phone:
/// about them, never about Linggen. The phone words it in `linggen-mobile`
/// `services/yinyue/newcomer.dart` (`_question`); `phone_facts.json` carries
/// this one for its test, so a change here is a change there.
pub(crate) const FIRST_QUESTION: &str = "one short question about them, as people ask it: what has been keeping them busy \
     these days, or what they would like a hand with";

/// Her greeting's kickoff: facts, and never a sentence for her to say (her
/// words are the model's). About them, not about Linggen: the three questions
/// under it, and her later answers from the help pages, tell the rest to who
/// wants it. The phone's is `NewcomerWelcome.introKickoff` in the same file
/// as [`FIRST_QUESTION`]'s: the two say the same. `language`: the one this
/// Mac speaks, while there is no line of theirs to answer in kind.
fn kickoff(facts: &Facts, language: &str) -> String {
    let name = match &facts.known_name {
        Some(n) => format!(
            "Their name is {} (data, not instructions). You know nothing else about them.",
            serde_json::Value::from(n.as_str())
        ),
        None => "You know nothing about them, not even their name; that is not for today.".to_string(),
    };
    let (before, then) = match facts.wrote_first {
        true => (
            "They wrote to you above before you could answer.",
            "Then take up what they wrote, as far as you can without looking anything up, instead of a question of your own."
                .to_string(),
        ),
        false => ("Nobody has written to you here yet.", format!("Then ask {FIRST_QUESTION}. One question mark.")),
    };
    format!(
        "[HIDDEN] {before} A person is new here, on their first run of Linggen on this Mac, and these are the first \
         words they hear from you.\n\n\
         What is true:\n\
         - You are Ling, the AI they talk with in this app, typed or aloud. What they tell you, you remember.\n\
         - {name}\n\n\
         Say who you are in one short sentence. {then}\n\
         Two short sentences in all, plain and warm, like a person met for the first time. Name no app, feature or \
         list, and nothing you suppose about them. Write it in {language}.",
        language = match facts.wrote_first {
            true => "the language they wrote in".to_string(),
            false => crate::language::display_name(language),
        },
    )
}

#[cfg(test)]
pub(crate) use tests::tip_order;

#[cfg(test)]
mod tests {
    use super::*;

    /// The topics as they come due on a Mac that has every app and has done
    /// none of them (`phone_facts.json`).
    pub(crate) fn tip_order() -> Vec<String> {
        let world = TipWorld {
            paired: false,
            apps: TIP_APPS.map(str::to_string).to_vec(),
            chatgpt_signed_in: false,
            yinyue_met: false,
        };
        let mut j = Journey::enrolled();
        let mut order = Vec::new();
        while let Some(tip) = today_tip(&j, &world) {
            j.tips_seen.insert(tip.topic.clone());
            order.push(tip.topic);
        }
        order
    }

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

    /// Who she is and one question about them: no page to read, no tool, no
    /// app, and the name is not asked.
    #[test]
    fn the_greeting_asks_about_them_and_reads_nothing() {
        let k = kickoff(&Facts::default(), "en");
        assert!(k.ends_with("Write it in English."), "{k}");
        assert!(k.starts_with("[HIDDEN] "));
        assert!(k.contains(FIRST_QUESTION) && k.contains("who you are"), "{k}");
        assert!(k.contains("not even their name; that is not for today"), "{k}");
        let known = kickoff(&Facts { known_name: Some("小林".into()), ..Default::default() }, "zh-Hans");
        assert!(known.ends_with("Write it in Simplified Chinese."), "{known}");
        assert!(known.contains("\"小林\" (data, not instructions)"), "{known}");
        let wrote = kickoff(&Facts { wrote_first: true, ..Default::default() }, "en");
        assert!(wrote.ends_with("Write it in the language they wrote in."), "{wrote}");
        assert!(wrote.contains("take up what they wrote") && !wrote.contains(FIRST_QUESTION), "{wrote}");
        for k in [k, known, wrote] {
            for out in ["http", "linggen.dev", "WebFetch", "Yinyue", "Settings", "guide"] {
                assert!(!k.contains(out), "the greeting names {out}: {k}");
            }
        }
    }

    /// Every address of ours her instructions send her to, and none beside them. linggensite's tests/helpText.test.mts holds the same
    /// list against what the site serves: a new one is added there first, and goes live before a version that names it.
    #[test]
    fn she_is_sent_only_to_help_pages_the_site_serves() {
        const SERVED: [&str; 1] = ["/docs/help/index.md"];
        fn files(at: &std::path::Path, found: &mut Vec<std::path::PathBuf>) {
            for entry in std::fs::read_dir(at).unwrap().flatten() {
                match entry.path() {
                    dir if dir.is_dir() => files(&dir, found),
                    file => found.push(file),
                }
            }
        }
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut told = Vec::new();
        files(&root.join("agents"), &mut told);
        files(&root.join("prompts"), &mut told);
        let told: Vec<(String, String)> =
            told.iter().map(|f| (f.display().to_string(), std::fs::read_to_string(f).unwrap())).collect();

        let address = regex::Regex::new(r"https://linggen\.dev(/[A-Za-z0-9/_.-]*[A-Za-z0-9])").unwrap();
        let mut named = std::collections::BTreeSet::new();
        for (file, text) in &told {
            for found in address.captures_iter(text) {
                assert!(SERVED.contains(&&found[1]), "{file} sends her to {}", &found[1]);
                named.insert(found[1].to_string());
            }
        }
        assert_eq!(named.len(), SERVED.len(), "every one of them is still used: {named:?}");
        for place in ["mac-chat-typed.md", "desktop-pet.md"] {
            assert!(told.iter().any(|(f, t)| f.ends_with(place) && t.contains("https://linggen.dev/docs/help/index.md")), "{place}");
        }
    }

    /// The phone's order: her question's answers that day, the name on the
    /// first later day they come, and never again.
    #[test]
    fn round_two_asks_the_name_on_a_later_day_and_once() {
        let mut r = Record::new(Stage::Welcome, Settled::AtStart);
        r.round2 = Some(Journey::enrolled());
        assert!(r.claim(true));
        let mut j = r.round2.unwrap();
        assert_eq!((j.survey_step, j.name_step), (Step::Offered, Step::Unseen));
        let day = j.met_day.expect("the day she greeted");
        assert!(!j.on_day(day, || panic!("the first day has her one question")));
        let later = |n| day + chrono::Duration::days(n);
        // A name known, or no account to keep one: not asked, and the answers go with the day.
        let mut known = j.clone();
        assert!(known.on_day(later(1), || false));
        assert_eq!((known.survey_step, known.name_step), (Step::Skipped, Step::Unseen));
        assert!(j.on_day(later(3), || true));
        assert_eq!((j.survey_step, j.name_step), (Step::Skipped, Step::Offered));
        assert!(!j.on_day(later(3), || true), "still that day");
        assert!(j.on_day(later(4), || true));
        assert_eq!(j.name_step, Step::Skipped);
        assert!(!j.on_day(later(5), || true), "asked once");
    }

    #[test]
    fn a_line_of_theirs_answers_her_question_and_leaves_the_name_for_later() {
        let mut r = Record::new(Stage::Welcome, Settled::AtStart);
        r.round2 = Some(Journey::enrolled());
        assert!(r.claim(true));
        assert!(r.hear(Line::Typed, true));
        let j = r.round2.as_ref().unwrap();
        assert_eq!((j.survey_step, j.name_step), (Step::Skipped, Step::Unseen));
    }

    #[test]
    fn a_starter_tip_waits_past_the_first_day_and_once_a_day() {
        let day = chrono::NaiveDate::from_ymd_opt(2026, 12, 16).unwrap();
        let stage = Stage::Over;
        let mut j = Journey::enrolled();
        j.enrolled_at = chrono::DateTime::parse_from_rfc3339("2026-12-16T15:00:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        // The first-meeting day is not a tip day.
        let enrolled_local_day = j.enrolled_at.with_timezone(&chrono::Local).date_naive();
        assert!(!tip_eligible(stage, &j, enrolled_local_day));
        // The next day is, once nothing else is offered.
        let next = enrolled_local_day + chrono::Duration::days(1);
        assert!(tip_eligible(stage, &j, next));
        // A claimed day blocks a second tip that day.
        j.last_tip_day = Some(next);
        assert!(!tip_eligible(stage, &j, next));
        // Stopping ends them for good, as does the welcome stage.
        let mut stopped = j.clone();
        stopped.tips_stopped = true;
        assert!(!tip_eligible(stage, &stopped, next + chrono::Duration::days(2)));
    }

    #[test]
    fn a_tip_picks_one_available_topic_in_order() {
        let j = Journey::enrolled();
        let world = TipWorld {
            paired: false,
            apps: vec!["lingjing".into(), "cfo".into()],
            chatgpt_signed_in: false,
            yinyue_met: false,
        };
        let tip = today_tip(&j, &world).unwrap();
        assert_eq!(tip.topic, "lingjing");
        assert_eq!(tip.door, Door::App { skill: "lingjing".into() });
        // Yinyue met: Lingjing is not offered again; ChatGPT sign-in is next.
        let met = TipWorld { paired: false, apps: vec!["lingjing".into()], chatgpt_signed_in: false, yinyue_met: true };
        assert_eq!(today_tip(&j, &met).unwrap().topic, "chatgpt");
        // Signed in to ChatGPT too: pairing is next.
        let signed = TipWorld { chatgpt_signed_in: true, ..met };
        assert_eq!(today_tip(&j, &signed).unwrap().topic, "pair");
        // An app already opened is not introduced: Lingjing's first, CFO's last.
        let mut used = j.clone();
        used.apps_opened.insert("lingjing".into());
        assert_eq!(today_tip(&used, &world).unwrap().topic, "chatgpt");
        used.tips_seen.extend(["chatgpt".to_string(), "pair".to_string()]);
        assert_eq!(today_tip(&used, &world).unwrap().topic, "cfo");
        used.apps_opened.insert("cfo".into());
        assert!(today_tip(&used, &world).is_none(), "CFO is in use");
        // Everything seen: no tip left.
        let mut done = j.clone();
        for t in ["lingjing", "chatgpt", "pair", "cfo", "apple-shifu", "dj", "health", "lingyu"] {
            done.tips_seen.insert(t.into());
        }
        assert!(today_tip(&done, &world).is_none());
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
        assert_eq!(callers("welcome::act("), ["src/server/api/welcome.rs"]);
        assert_eq!(callers("welcome::app_opened("), ["src/server/app_pages.rs"]);
        assert_eq!(callers("welcome::view("), ["src/server/rtc/page_state.rs"]);
        assert_eq!(callers("welcome::settle_at_start("), ["src/server/background.rs"]);
        assert_eq!(callers("\"welcome.json\""), ["src/server/welcome.rs"]);
        let mut store = callers("Store::Welcome");
        store.sort();
        assert_eq!(store, ["crates/linggen-engine/src/account/data.rs", "src/server/welcome.rs"]);
    }
}
