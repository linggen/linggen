//! A live talk: a person talking with Ling through a voice model, as one open
//! turn of a session (doc/session.md § Typed or spoken), the voice side's
//! (`engine::side`): it holds the session's floor and its own engine, and the
//! text side goes on beside it — what the person types is answered there, and
//! the talk goes on. The voice's service and the page hold the sound; the
//! engine holds the session. The page opens the talk, sends what the voice
//! asks for and what was said, and stands at `next` for what comes later; the
//! turn itself is the ordinary one, its loop fed by the page
//! (`crate::engine::live_loop`).
//!
//! - [`routes`]: the five doors, and who may stand at them.
//! - [`mode`]: the two modes of a talk — realtime (a voice model) and
//!   cascade (the session's own model, read aloud by the page) — and the one
//!   place that knows them. A cascade talk has no voice: it holds the floor,
//!   answers `next` and `end`, and its turns are the text side's.
//! - [`turn`]: opens the turn, serves its calls, and unwinds it.
//! - [`rows`]: what was said, kept as the session's rows.
//! - [`text_side`]: the voice's one tool, answered at the `call` door.
//! - here: the talk itself, and what it tells its page beside the calls: the
//!   view's new items (`state`, from `server::talk_view`), what the
//!   person typed beside it (`typed`), and a card it was shown closing,
//!   tapped or answered aloud (`card_closed`), or answered aloud before it was
//!   asked (`card_unasked`). A running one is held by its turn's record
//!   (`resident::RunningOrigin`), the one list of what runs; an ended one is
//!   kept a while ([`ENDED`]) so its page can still be told why.
//!
//! Every way a talk ends goes through [`Talk::end`], the first reason wins,
//! and the watcher (`turn::watch`) unwinds what is still running.

pub(crate) mod mode;
pub(crate) mod routes;
mod rows;
pub(crate) mod text_side;
mod turn;
mod usage;
pub(crate) mod watch;

use crate::account::data::DataAccount;
use crate::engine::live_loop::{CallEnd, LiveAnswer, LiveCall, LiveOpening, LiveTalk};
use crate::util::LockExt;
use mode::Mode;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::oneshot;

pub(super) use turn::{end_all_for_a_restart, serve};

/// How long a talk lives with nobody at `next`: the page is gone, or cannot
/// reach us. Counted from when the last `next` was answered.
const SILENCE: Duration = Duration::from_secs(20);
/// How much of a typed line a `typed` event carries.
const TYPED_CHARS: usize = 200;

/// Why a talk ended, as its page is told it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ended {
    /// The page ended it.
    ByPage,
    /// Stop was pressed in the chat.
    Stopped,
    /// Nobody stood at `next`.
    PageGone,
    /// The same session was opened again, in either mode (a switch is an
    /// open), or the same person opened a talk in another session: the
    /// newest has it.
    OpenedAgain,
    /// The engine is restarting, or has restarted since.
    EngineRestart,
    /// The turn broke.
    Failed,
}

impl Ended {
    fn word(self) -> &'static str {
        match self {
            Self::ByPage => "ended",
            Self::Stopped => "stopped",
            Self::PageGone => "page_gone",
            Self::OpenedAgain => "opened_again",
            Self::EngineRestart => "engine_restart",
            Self::Failed => "failed",
        }
    }
}

/// Why a page is not given what it asks of a talk.
pub(crate) enum Refusal {
    BadRequest,
    /// Not over this machine's own socket.
    NotThisMac,
    /// The answer every owner-only route gives (`person::owners_only`).
    NotOwner(axum::response::Response),
    /// The session is not theirs to enter, or who they are cannot be told.
    NotTheirs,
    /// The place takes no talk in the mode asked (`live.modes`), or the
    /// door is a voice's and the talk has none (a cascade talk's `call`,
    /// `rows`).
    ModeNotHere,
    /// The door of a typed turn said no.
    TurnedAway(crate::server::chat::TurnedAway),
    /// A message typed at this page lands in that session, not the one named.
    WrongSession(String),
    /// No such session is kept.
    NoSession,
    /// No talk with her is held there.
    NotHere,
    PlaceTooLong,
    /// A turn that waits for talks (one the engine started) holds the
    /// session's floor: it came first and runs first.
    Busy,
    Restarting,
    /// A line could not be written: the page keeps it and sends it again.
    NotSaved,
    Ended(Option<Ended>),
}

/// How one call stands.
#[derive(Debug, Clone, PartialEq)]
enum CallState {
    Waiting,
    Over(LiveAnswer),
}

/// What a call that is over is answered with, or an event says of it.
/// `sound` is there only when the call made this Mac play some.
fn told_of(answer: &LiveAnswer) -> Value {
    let state = match answer.end {
        CallEnd::Done => "done",
        CallEnd::Refused => "refused",
        CallEnd::Failed => "failed",
    };
    match answer.sound {
        true => json!({"state": state, "result": answer.text, "sound": true}),
        false => json!({"state": state, "result": answer.text}),
    }
}

struct Call {
    state: CallState,
    /// Its page was answered before it was over: the end comes by `next`.
    late: bool,
}

#[derive(Default)]
struct Inner {
    calls: HashMap<String, Call>,
    /// Asked for and not started, in the order they came: one runs at a time.
    line: VecDeque<LiveCall>,
    running: Option<String>,
    /// The question on the screen the running call waits for.
    card: Option<String>,
    /// What `next` tells, oldest first, each under its number.
    events: Vec<(u64, Value)>,
    /// How many stand at `next` now, and since when nobody does.
    listeners: usize,
    quiet_since: Option<Instant>,
    /// The person has spoken since the last call was asked for.
    asked_anew: bool,
    /// The turn's run, once it has one.
    run: Option<String>,
    /// Who opened it, waiting for what the voice is told.
    opener: Option<oneshot::Sender<Opening>>,
    ended: Option<Ended>,
    /// The ids of the view's items told to this talk already: each is told
    /// once. In process only: a restart ends the talk.
    told: HashSet<String>,
    /// The cards the voice has been shown (`card-…`).
    cards: HashMap<String, ShownCard>,
    /// Her questions heard, newest last, at most [`HEARD_QUESTIONS`]: one
    /// that names a card shown after it asked that card (`saw_card`).
    heard: VecDeque<HeardQuestion>,
    /// The mode of the talk that ended this one by an open in the other
    /// mode (a switch): what its last look speaks to.
    handed_to: Option<Mode>,
    /// "Keep me posted" is on (her `text_side posted`): off by default, it
    /// ends with the talk.
    posted: Option<Posted>,
}

/// Progress told while "keep me posted" is on.
#[derive(Debug)]
struct Posted {
    /// Turned on, or progress last told, then.
    since: Instant,
    /// The words told last.
    last: Option<String>,
    /// How many were told: each progress item's number.
    told: u64,
}

/// A card the voice was shown.
#[derive(Debug, Default, Clone)]
struct ShownCard {
    /// The session's row count after her line that asked it aloud, heard (the
    /// page marks that line: `rows::Line::asks`); the newest such line. Only
    /// a person's words after it may answer the card (`text_side`).
    asked_at: Option<usize>,
    closed: bool,
    /// The tool call that raised it (`PendingAskUser::call`). A call that
    /// reaches several folders raises one card after another, with the same
    /// words: the person's yes to the first stands for the next (`saw_cards`).
    call: Option<String>,
    /// The folders and files its words name ([`card_names`]): her question
    /// that names one asked it, marked by the page or not.
    names: Vec<String>,
}

/// Her question as it was heard: the session's row count after it.
#[derive(Debug, Clone)]
struct HeardQuestion {
    row: usize,
    at: Instant,
    text: String,
}

/// How many of her questions are kept for a card shown after them.
const HEARD_QUESTIONS: usize = 8;
/// How long before a card is shown her question naming it still asks it:
/// she learns of a card from the text side's answer, before its note
/// reaches her (about 10 s on 2026-12-18).
const NAMED_BEFORE: Duration = Duration::from_secs(60);

/// The folders and files a card's words name, lower case: the last part of
/// each path, and each word that is a file name (`notes.txt`). A name under
/// three characters names nothing. A card that names none (a command) is
/// asked only by the page's mark.
fn card_names(text: &str) -> Vec<String> {
    let edge = |c: char| !(c.is_alphanumeric() || "_-./~".contains(c));
    let mut names: Vec<String> = Vec::new();
    for word in text.split(|c: char| c.is_whitespace() || "「」『』\"'`()（）,，:：;；?？!！".contains(c)) {
        let word = word.trim_matches(edge);
        let last = word.trim_end_matches(['/', '.']).rsplit('/').next().unwrap_or_default().to_lowercase();
        let named = word.contains('/') || last.contains('.');
        if named && last.chars().count() >= 3 && !names.contains(&last) {
            names.push(last);
        }
    }
    names
}

/// Her question names one of `names`.
fn names_one(question: &str, names: &[String]) -> bool {
    let question = question.to_lowercase();
    names.iter().any(|name| question.contains(name.as_str()))
}

/// What a page opens its voice with.
struct Opening {
    told: LiveOpening,
    /// The last rows of the session's thread, as `{who, text}`.
    rows: Vec<Value>,
}

pub(crate) struct Talk {
    pub(crate) id: String,
    pub(crate) session: String,
    /// Who talks here, with the person.
    agent: String,
    /// Its mode, fixed as it opens: a switch is a new talk.
    mode: Mode,
    /// Whose talk it is (`Person::data_account`): a person holds one talk on
    /// this Mac, the newest (`turn::take_the_floor`); another account's is
    /// never touched.
    account: Option<DataAccount>,
    /// Its place in the order talks were opened: the newest wins.
    number: u64,
    /// Where the talk's view of the session starts (`talk_view::start_row`),
    /// fixed as it opens.
    from_row: usize,
    /// Where its text side works, and the watch that has it look.
    seat: watch::Seat,
    watch: watch::Watch,
    inner: Mutex<Inner>,
    /// Bumped whenever something a waiter may wait for has changed.
    changed: tokio::sync::watch::Sender<u64>,
    /// The line ids of the session's rows, and whether rows are still taken.
    /// Held across a write, so a line is written once and none after the end.
    said: tokio::sync::Mutex<rows::Said>,
}

/// This engine's own mark in a talk's id: a talk of an engine that has since
/// restarted is told so.
static BOOT: std::sync::LazyLock<String> =
    std::sync::LazyLock::new(|| uuid::Uuid::new_v4().simple().to_string()[..12].to_string());
static NEXT_TALK: AtomicU64 = AtomicU64::new(1);

/// Talks that are over, newest last.
static ENDED: Mutex<VecDeque<Arc<Talk>>> = Mutex::new(VecDeque::new());
const ENDED_KEPT: usize = 16;

/// What a page standing at a talk finds.
pub(crate) enum Found {
    Talk(Arc<Talk>),
    /// No such talk here any more, for this reason.
    Over(Ended),
}

/// The talk `id` names in `session`: running, or over not long ago.
pub(crate) fn find(id: &str, session: &str) -> Found {
    let here = |talk: &Arc<Talk>| talk.id == id && talk.session == session;
    let running = crate::server::resident::running_talk(session).filter(here);
    let known = running.or_else(|| ENDED.lock_ok().iter().find(|talk| here(talk)).cloned());
    match known {
        Some(talk) => Found::Talk(talk),
        None if id.starts_with(&format!("talk-{}-", *BOOT)) => Found::Over(Ended::ByPage),
        None => Found::Over(Ended::EngineRestart),
    }
}

/// Who opens a talk, and in which mode.
#[derive(Debug, Clone, Default)]
pub(crate) struct Opened {
    pub(crate) mode: Mode,
    pub(crate) account: Option<DataAccount>,
}

impl Talk {
    fn new(
        session: &str,
        agent: &str,
        from_row: usize,
        seat: watch::Seat,
        opened: Opened,
    ) -> (Arc<Self>, oneshot::Receiver<Opening>) {
        let number = NEXT_TALK.fetch_add(1, Ordering::Relaxed);
        let id = format!("talk-{}-{number}", *BOOT);
        let (opener, opening) = oneshot::channel();
        let inner = Inner {
            quiet_since: Some(Instant::now()),
            opener: Some(opener),
            ..Default::default()
        };
        let talk = Arc::new(Self {
            id,
            session: session.to_string(),
            agent: agent.to_string(),
            mode: opened.mode,
            account: opened.account,
            number,
            from_row,
            seat,
            watch: Default::default(),
            inner: Mutex::new(inner),
            changed: tokio::sync::watch::Sender::new(0),
            said: Default::default(),
        });
        (talk, opening)
    }

    /// Over, and kept so its page can still be told why.
    fn keep_ended(self: &Arc<Self>) {
        let mut ended = ENDED.lock_ok();
        ended.push_back(self.clone());
        while ended.len() > ENDED_KEPT {
            ended.pop_front();
        }
    }

    /// Change the talk, and wake whoever waits for it.
    fn change<T>(&self, change: impl FnOnce(&mut Inner) -> T) -> T {
        let out = change(&mut self.inner.lock_ok());
        self.changed.send_modify(|n| *n += 1);
        out
    }

    fn look<T>(&self, look: impl FnOnce(&Inner) -> T) -> T {
        look(&self.inner.lock_ok())
    }

    /// What `see` finds in the talk, as soon as it finds something; `None`
    /// once `wait` is over.
    async fn until<T>(&self, wait: Duration, see: impl Fn(&Inner) -> Option<T>) -> Option<T> {
        let mut changed = self.changed.subscribe();
        let deadline = tokio::time::Instant::now() + wait;
        loop {
            if let Some(found) = self.look(&see) {
                return Some(found);
            }
            if tokio::time::timeout_at(deadline, changed.changed())
                .await
                .is_err()
            {
                return None;
            }
        }
    }

    /// End the talk: nothing more of it starts. The first reason stays.
    pub(crate) fn end(&self, why: Ended) {
        self.change(|t| {
            if t.ended.is_some() {
                return;
            }
            t.ended = Some(why);
            t.line.clear();
            t.opener = None;
            tracing::info!(
                "[live] {} in {} ended: {}",
                self.id,
                self.session,
                why.word()
            );
        });
    }

    fn ended(&self) -> Option<Ended> {
        self.look(|t| t.ended)
    }

    /// Whether a voice model speaks in this talk (`Mode::has_a_voice`).
    pub(crate) fn has_a_voice(&self) -> bool {
        self.mode.has_a_voice()
    }

    /// The talk on the session's floor as a turn of the text side meets it:
    /// this one's mode, or, once a switch ended it, the mode it was handed
    /// to — the floor's next holder (`mode::answers_aloud`).
    pub(crate) fn floor_mode(&self) -> Mode {
        self.look(|t| t.handed_to).unwrap_or(self.mode)
    }

    /// Whether this talk is the same person's as one opened by `account`:
    /// a person who carries no account is no one's to end.
    pub(super) fn same_person(&self, account: &Option<DataAccount>) -> bool {
        account.is_some() && self.account == *account
    }

    /// Whether a talk opened as `opened` in `session` ends this one: the
    /// session's own (in either mode), or the same person's elsewhere.
    /// Another account's talk never.
    pub(super) fn ends_for(&self, session: &str, opened: &Opened) -> bool {
        self.session == session || self.same_person(&opened.account)
    }

    /// A newer talk takes over: of this session (a switch, when `to` is the
    /// other mode) or of the same person elsewhere.
    fn opened_again(&self, to: Option<Mode>) {
        self.change(|t| {
            if t.ended.is_none() {
                t.handed_to = to.filter(|to| *to != self.mode);
            }
        });
        self.end(Ended::OpenedAgain);
    }

    /// The talk's run, once its turn has one: the voice's, never a turn of
    /// the text side beside it.
    pub(crate) fn run(&self) -> Option<String> {
        self.look(|t| t.run.clone())
    }

    /// The person said something: what they declined may be asked again.
    fn asked_anew(&self) {
        self.inner.lock_ok().asked_anew = true;
    }

    /// Ask for a call. One already asked for under this id is not run again.
    fn ask(&self, call: LiveCall) {
        self.change(|t| {
            if t.ended.is_some() || t.calls.contains_key(&call.id) {
                return;
            }
            t.calls.insert(
                call.id.clone(),
                Call {
                    state: CallState::Waiting,
                    late: false,
                },
            );
            let asked_anew = std::mem::take(&mut t.asked_anew);
            t.line.push_back(LiveCall { asked_anew, ..call });
        });
    }

    /// How the call `id` stands for its page, waiting up to `wait` for its
    /// end. A call answered before its end tells it by `next`.
    async fn answer(&self, id: &str, wait: Duration) -> Value {
        self.until(wait, |t| t.settled(id)).await;
        self.change(|t| t.answer_now(id))
    }

    /// Stand at `next`: what the talk has told since event `after`, as soon
    /// as there is any or the talk is over, or nothing once `wait` is.
    async fn next(&self, after: u64, wait: Duration) -> Value {
        let _here = Listening::at(self);
        self.until(wait, |t| {
            (t.ended.is_some() || t.told_since(after).next().is_some()).then_some(())
        })
        .await;
        self.look(|t| told(t.told_since(after).cloned().collect(), t.ended))
    }

    /// Whether a call still runs that the talk's end is to stop.
    fn to_unwind(&self) -> bool {
        self.look(Inner::must_unwind)
    }

    /// A talk with no voice, until it ends: by its page, by another open,
    /// by a restart, or as one nobody stands at `next` for. Its turns are
    /// the text side's, so nothing else is unwound.
    async fn until_it_ends(&self) {
        while self
            .until(turn::TICK, |t| t.ended.map(|_| ()))
            .await
            .is_none()
        {
            if self.silent_for(SILENCE) {
                self.end(Ended::PageGone);
            }
        }
    }

    /// Whether nobody has stood at `next` for `limit`.
    fn silent_for(&self, limit: Duration) -> bool {
        self.look(|t| t.quiet_since.is_some_and(|since| since.elapsed() >= limit))
    }

    /// What of `view` the voice is told as it opens: the text for its
    /// instruction, its pushed items marked told, so they are not pushed
    /// again (`TalkView::at_open`).
    pub(super) fn told_at_open(&self, view: &crate::server::talk_view::TalkView) -> String {
        self.change(|t| t.saw_cards(view));
        let Some((text, ids)) = view.at_open() else {
            return String::new();
        };
        self.change(|t| t.told.extend(ids));
        text
    }

    /// Tell the page the items of `view` not told to it yet, in one `state`
    /// event; each is told once. Built before, so no build runs under the
    /// talk's lock.
    fn tell_view(&self, view: &crate::server::talk_view::TalkView) {
        let shown: HashSet<&str> = view.cards().collect();
        let gone = |t: &Inner| t.open_cards().any(|card| !shown.contains(card));
        if self.look(|t| t.ended.is_some() || (view.untold(&t.told).is_empty() && !gone(t))) {
            return;
        }
        self.change(|t| {
            if t.ended.is_some() {
                return;
            }
            let closed: Vec<String> = t
                .open_cards()
                .filter(|card| !shown.contains(card))
                .map(str::to_string)
                .collect();
            for card in closed {
                t.card_closed(&card);
            }
            t.saw_cards(view);
            let items = view.untold(&t.told);
            if items.is_empty() {
                return;
            }
            let (ids, items): (Vec<String>, Vec<Value>) = items.into_iter().unzip();
            t.told.extend(ids);
            t.tell(json!({"kind": "state", "items": items}));
        });
    }

    /// "Keep me posted" on or off (her `text_side posted`): while on, progress
    /// on her open asks is told every `PROGRESS_EVERY`.
    pub(super) fn keep_posted(&self, on: bool) {
        let posted = on.then(|| Posted {
            since: Instant::now(),
            last: None,
            told: 0,
        });
        self.change(|t| t.posted = posted);
    }

    /// Whether "keep me posted" is on.
    pub(super) fn posted(&self) -> bool {
        self.look(|t| t.posted.is_some())
    }

    /// Tell the page progress of `view` when it is due
    /// (`talk_view::progress_due`, the one rule), as a `state` item.
    fn tell_progress(&self, view: &crate::server::talk_view::TalkView) {
        use crate::server::talk_view::progress_due;
        self.change(|t| {
            let Some(posted) = t.posted.as_mut().filter(|_| t.ended.is_none()) else {
                return;
            };
            if !progress_due(posted.since.elapsed(), view.progress(), posted.last.as_deref()) {
                return;
            }
            posted.told += 1;
            let Some(item) = view.progress_item(posted.told) else {
                return;
            };
            (posted.since, posted.last) = (Instant::now(), view.progress().map(str::to_string));
            t.tell(json!({"kind": "state", "items": [item.told()]}));
        });
    }

    /// The card `widget_id` was answered or dropped: a voice shown it is told
    /// at once (`card_closed`), so its page never asks it again.
    pub(super) fn card_answered(&self, widget_id: &str) {
        let card = format!("card-{widget_id}");
        self.change(|t| {
            if t.ended.is_none() {
                t.card_closed(&card);
            }
        });
    }

    /// The card `card` (`card-…`) as the voice was shown it; `None`: never.
    fn shown_card(&self, card: &str) -> Option<ShownCard> {
        self.look(|t| t.cards.get(card).cloned())
    }

    /// Her line asking the card `card` aloud was heard and kept: the
    /// session's rows from `at` on may answer it. Only a card she was shown
    /// and that is still open.
    fn card_asked(&self, card: &str, at: usize) {
        self.change(|t| {
            if let Some(shown) = t.cards.get_mut(card).filter(|shown| !shown.closed) {
                shown.asked_at = Some(at);
            }
        });
    }

    /// Her question `text`, heard and kept with the session at `row` rows:
    /// it asks every open card shown to her that it names (a folder or file
    /// the card offers), and a card shown soon after that it names. Hanli
    /// 2026-12-19: her ask often comes before the card's note reaches her,
    /// and the page then marks a later line that asks nothing.
    fn she_asked(&self, text: &str, row: usize) {
        self.change(|t| t.she_asked(text, row));
    }

    /// The voice answered the card `card` aloud but never asked it aloud as
    /// the page marks it (`text_side`): told once per refusal, as
    /// `card_unasked`, so the page asks it again and her next line is marked.
    pub(super) fn card_unasked(&self, card: &str) {
        self.change(|t| t.card_unasked(card));
    }

    /// The marks of the cards the session's talk before this one heard her
    /// ask, for the cards this one was shown too: a page that opens again (a
    /// reconnect) never asks again a question that was heard. A mark is a
    /// row of the session, so it holds in any talk of it.
    pub(super) fn asked_in_the_talk_before(self: &Arc<Self>) {
        let before = ENDED
            .lock_ok()
            .iter()
            .rev()
            .find(|t| t.session == self.session && !Arc::ptr_eq(t, self))
            .cloned();
        let Some(before) = before else { return };
        let marks: Vec<(String, usize)> = before.look(|t| {
            t.cards
                .iter()
                .filter_map(|(card, shown)| Some((card.clone(), shown.asked_at?)))
                .collect()
        });
        for (card, at) in marks {
            self.card_asked(&card, at);
        }
    }

    /// The voice read `view` itself (`text_side read`): its cards were shown.
    pub(super) fn read(&self, view: &crate::server::talk_view::TalkView) {
        self.change(|t| t.saw_cards(view));
    }

    /// The person typed `text` beside the talk: the page lets the voice say
    /// that the answer comes in the chat.
    pub(crate) fn typed(&self, text: &str) {
        // No voice to tell: a cascade talk's page reads the chat itself.
        if !self.has_a_voice() {
            return;
        }
        let text: String = text.trim().chars().take(TYPED_CHARS).collect();
        self.change(|t| {
            if t.ended.is_none() {
                t.tell(json!({"kind": "typed", "text": text}));
            }
        });
    }

    /// The question now on the screen for this talk's call, when there is
    /// one: told once each.
    fn card_is(&self, question: Option<String>) {
        if self.look(|t| t.card == question) {
            return;
        }
        self.change(|t| {
            t.card = question;
            if t.card.is_some() {
                let call = t.running.clone();
                t.tell(json!({"kind": "card_open", "call_id": call}));
            }
        });
    }
}

impl Inner {
    /// The cards `view` shows, kept from the first view that showed each.
    ///
    /// A card raised by the same tool call as one shown before it (the next
    /// folder the call reaches) takes its asked mark: the call's one yes, said
    /// to the wording she asked, is not asked again for every card. Only
    /// within one call; a card of another call starts unasked.
    fn saw_cards(&mut self, view: &crate::server::talk_view::TalkView) {
        for (card, call, text) in view.shown_cards() {
            self.saw_card(card, call, text);
        }
    }

    /// One card shown, with the call that raised it and its words: asked
    /// already when a card of the same call was, or when a question of hers
    /// heard in the last [`NAMED_BEFORE`] names it.
    fn saw_card(&mut self, card: &str, call: Option<&str>, text: &str) {
        if self.cards.contains_key(card) {
            return;
        }
        let same_call = |shown: &&ShownCard| call.is_some() && shown.call.as_deref() == call;
        let names = card_names(text);
        let recent = |q: &&HeardQuestion| q.at.elapsed() <= NAMED_BEFORE && names_one(&q.text, &names);
        let named = self.heard.iter().rev().find(recent).map(|q| q.row);
        let asked_at = self.cards.values().filter(same_call).filter_map(|shown| shown.asked_at).max().max(named);
        let call = call.map(str::to_string);
        self.cards.insert(card.to_string(), ShownCard { asked_at, closed: false, call, names });
    }

    /// Her question heard at `row`: kept for a card shown after it, and the
    /// asking of each open card it names.
    fn she_asked(&mut self, text: &str, row: usize) {
        if self.heard.len() == HEARD_QUESTIONS {
            self.heard.pop_front();
        }
        self.heard.push_back(HeardQuestion { row, at: Instant::now(), text: text.to_string() });
        let named = |shown: &&mut ShownCard| !shown.closed && names_one(text, &shown.names);
        for shown in self.cards.values_mut().filter(named) {
            shown.asked_at = Some(row);
        }
    }

    /// The person's yes went to `card`: one yes answers one call. Every
    /// question heard before it is spent, so a card of another call, open or
    /// still to come, is asked aloud again (seen 2026-12-22: a yes to "May I
    /// read your work folder?" also ran a command that names the folder). A
    /// card of the same call keeps the mark of this one (`saw_card`).
    fn yes_is_spent(&mut self, card: &str) {
        self.heard.clear();
        let call = self.cards.get(card).and_then(|shown| shown.call.clone());
        for (other, shown) in &mut self.cards {
            let same_call = call.is_some() && shown.call == call;
            if other != card && !same_call {
                shown.asked_at = None;
            }
        }
    }

    /// A card shown to the voice is closed: told once, as `card_closed`.
    fn card_closed(&mut self, card: &str) {
        let Some(shown) = self.cards.get_mut(card).filter(|shown| !shown.closed) else {
            return;
        };
        shown.closed = true;
        self.tell(json!({"kind": "card_closed", "id": card}));
    }

    /// A card shown to the voice, open and never asked aloud, was answered
    /// aloud: told as `card_unasked`. Any other card says nothing.
    fn card_unasked(&mut self, card: &str) {
        let unasked = self.cards.get(card).is_some_and(|shown| !shown.closed && shown.asked_at.is_none());
        if unasked && self.ended.is_none() {
            self.tell(json!({"kind": "card_unasked", "id": card}));
        }
    }

    /// The cards shown to the voice that have not closed.
    fn open_cards(&self) -> impl Iterator<Item = &str> {
        self.cards
            .iter()
            .filter(|(_, shown)| !shown.closed)
            .map(|(card, _)| card.as_str())
    }

    /// Number an event and keep it: a page whose answer was lost asks again
    /// from the last one it has.
    fn tell(&mut self, mut event: Value) {
        let n = self.events.last().map_or(0, |(n, _)| *n) + 1;
        event["n"] = json!(n);
        self.events.push((n, event));
    }

    /// A call the talk's end stops. A restart's end stops none: it may be the
    /// call that asked for it.
    fn must_unwind(&self) -> bool {
        self.running.is_some() && self.ended.is_some_and(|why| why != Ended::EngineRestart)
    }

    fn told_since(&self, after: u64) -> impl Iterator<Item = &Value> {
        self.events
            .iter()
            .filter(move |(n, _)| *n > after)
            .map(|(_, event)| event)
    }

    /// Something to say of the call `id` before its time is up: it is over,
    /// it waits for a yes, or the talk is.
    fn settled(&self, id: &str) -> Option<()> {
        let over = self
            .calls
            .get(id)
            .is_none_or(|call| call.state != CallState::Waiting);
        (over || self.ended.is_some() || self.waits_for_yes(id)).then_some(())
    }

    fn waits_for_yes(&self, id: &str) -> bool {
        self.card.is_some() && self.running.as_deref() == Some(id)
    }

    /// A call the talk answered at its own door (`text_side`): over as it is
    /// asked, so the same id sent again is answered the same.
    fn answered_at_the_door(&mut self, id: &str, answer: LiveAnswer) {
        self.calls.insert(
            id.to_string(),
            Call {
                state: CallState::Over(answer),
                late: false,
            },
        );
    }

    fn answer_now(&mut self, id: &str) -> Value {
        let (ended, waits_for_yes) = (self.ended, self.waits_for_yes(id));
        match (self.calls.get_mut(id), ended) {
            (
                Some(Call {
                    state: CallState::Over(answer),
                    ..
                }),
                _,
            ) => told_of(answer),
            (_, Some(why)) => ended_answer(why),
            (Some(call), None) => {
                call.late = true;
                json!({"state": if waits_for_yes { "waiting_for_yes" } else { "working" }})
            }
            (None, None) => json!({"state": "working"}),
        }
    }
}

/// What a page asking something of a talk that is over is told.
fn ended_answer(why: Ended) -> Value {
    json!({"state": "ended", "reason": why.word()})
}

/// What a page standing at `next` is told.
fn told(events: Vec<Value>, ended: Option<Ended>) -> Value {
    match ended {
        Some(why) => json!({"events": events, "ended": why.word()}),
        None => json!({"events": events}),
    }
}

/// Held while a page stands at `next`: the talk is not silent meanwhile,
/// whether the page is answered or hangs up.
struct Listening<'a>(&'a Talk);

impl<'a> Listening<'a> {
    fn at(talk: &'a Talk) -> Self {
        let mut t = talk.inner.lock_ok();
        t.listeners += 1;
        t.quiet_since = None;
        Self(talk)
    }
}

impl Drop for Listening<'_> {
    fn drop(&mut self) {
        let mut t = self.0.inner.lock_ok();
        t.listeners -= 1;
        if t.listeners == 0 {
            t.quiet_since = Some(Instant::now());
        }
    }
}

/// The talk as its turn's loop serves it.
struct Served {
    talk: Arc<Talk>,
    rows: Vec<Value>,
}

impl LiveTalk for Served {
    fn opened(&mut self, opening: LiveOpening) {
        let mut t = self.talk.inner.lock_ok();
        // The page begins to stand at `next` only now.
        t.quiet_since = t.quiet_since.map(|_| Instant::now());
        if let Some(page) = t.opener.take() {
            let _ = page.send(Opening {
                told: opening,
                rows: std::mem::take(&mut self.rows),
            });
        }
    }

    async fn next_call(&mut self) -> Option<LiveCall> {
        let mut changed = self.talk.changed.subscribe();
        loop {
            // Looked at and taken under one lock: nothing starts once ended.
            let next = {
                let mut t = self.talk.inner.lock_ok();
                if t.ended.is_some() {
                    return None;
                }
                let call = t.line.pop_front();
                t.running = call.as_ref().map(|c| c.id.clone());
                call
            };
            if next.is_some() {
                return next;
            }
            changed.changed().await.ok()?;
        }
    }

    fn answered(&mut self, id: &str, answer: LiveAnswer) {
        self.talk.change(|t| {
            (t.running, t.card) = (None, None);
            let Some(call) = t.calls.get_mut(id) else {
                return;
            };
            let mut event = told_of(&answer);
            call.state = CallState::Over(answer);
            if call.late {
                (event["kind"], event["call_id"]) = (json!("call"), json!(id));
                t.tell(event);
            }
        });
    }
}

#[cfg(test)]
mod card_cases_tests;
#[cfg(test)]
mod tests;
