//! What Ling's two sides share in a live talk: a view of the session, built
//! here alone and never stored (design-one-agent-many-models § 4). It is read
//! from what the session already records: the thread's rows (what was said,
//! the text side's calls and their results, the voice's `text_side` calls,
//! the text side's `tell_voice` calls) and the engine's live facts (the text
//! side's running turn, the session's background tasks, the open cards). No
//! file is written for it, in any session.
//!
//! - [`talk_view`] builds it; every reader calls it: the voice's
//!   `text_side{read}` (`live_talk::text_side`) and the talk's push of new
//!   items (`live_talk::turn::follow`).
//! - [`Section`] is the closed set of its parts; [`Section::weight`] alone
//!   says how an item reaches the voice (quiet, tell, or only when read),
//!   one rule for every place (Hanli 2026-12-21, doc/session.md § Two
//!   sides): told is only the first answer to an ask of hers, a card, and
//!   progress she asked to be kept posted on ([`progress_due`]).
//! - [`TalkView::render`] is the one text of it a voice reads.
//!
//! Locks: `server::talk_view::tests` (one builder, one renderer, one weight
//! decision, no file written).

use crate::engine::agent::LEAD_AGENT_ID;
use crate::engine::events::{BackgroundTask, ServerEvent};
use crate::engine::side::Side;
use crate::server::chat::{tool_row, ToolRow};
use crate::server::live_talk::watch::Served;
use crate::server::ServerState;
use crate::state_fs::sessions::ChatMsg;
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::time::Duration;

/// The voice's one tool, answered at the talk's door
/// (`live_talk::text_side`), never in the engine's loop.
pub(crate) const TEXT_SIDE: &str = crate::engine::tools::TEXT_SIDE;
/// The text side's tool for telling the voice (`engine::tools::builtin::tell_voice`).
pub(crate) const TELL_VOICE: &str = crate::engine::tools::TELL_VOICE;
/// `tell_voice`'s `for` when what is told is what the person asked for
/// aloud, with no ask of the voice's behind it.
pub(crate) const FOR_THEM: &str = "them";
/// What every item told to the voice begins with: her voice prompt says
/// what it means.
pub(crate) const MARKER: &str = "[your text side]";
/// Said with the answer to work she handed over, as it is pushed to her: these
/// are the words they wait for. Without it her reply to the answer itself was
/// "I'm looking that up" (the phone, 2026-12-22; the Mac, 2026-12-25). Said
/// here alone: the phone takes it from the case file.
pub(crate) const SAY_THE_ANSWER: &str = "\nThat work is over: nobody is on it any more. Your next words tell them what this says, in the language they speak, never that you are checking or on it.";
/// The most a render for the voice holds.
pub(crate) const RENDER_CHARS: usize = 1_500;
/// The running background tasks Doing shows beside the text side's turn.
const DOING_TASKS: usize = 3;
/// The answered (or dropped) asks shown beside the open ones.
const ASKED_CLOSED: usize = 3;
/// How much of a memory a Did quotes.
const MEMORY_CHARS: usize = 120;
/// How much of the typed line a Doing quotes.
const TYPED_CHARS: usize = 100;
/// "Keep me posted" (her `text_side posted`): how often progress on her
/// open asks is told while it is on.
pub(crate) const PROGRESS_EVERY: Duration = Duration::from_secs(30);

/// The parts of the view: a closed set, each read from a record that exists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Section {
    /// What the text side runs now: its turn, its newest call, its
    /// background tasks. Live.
    Doing,
    /// What the text side changed, from its calls' result rows: saved
    /// memories, written files, an app's write actions, tasks. Failures too.
    Did,
    /// What it found for the voice: its `tell_voice{kind: found}` rows.
    Found,
    /// Something the voice said wrong: its `tell_voice{kind: correct}` rows.
    Correction,
    /// A yes the person must give: the text side's open cards, and its
    /// `tell_voice{kind: ask_them}` rows.
    Question,
    /// What the voice asked of the text side: its `text_side{ask, remember}`
    /// rows, open until answered or dropped.
    Asked,
}

/// How an item reaches the voice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Weight {
    /// Into her context, with no reply asked for.
    Quiet,
    /// Said at the next quiet moment.
    Tell,
    /// Only when she reads the view.
    Never,
}

/// How many items of a section are shown, and how long each may be.
struct Caps {
    items: usize,
    chars: usize,
}

impl Section {
    fn caps(self) -> Caps {
        let (items, chars) = match self {
            // One run and up to `DOING_TASKS` tasks.
            Section::Doing => (1 + DOING_TASKS, 160),
            Section::Did => (8, 200),
            Section::Found => (6, 600),
            Section::Correction => (3, 300),
            // Every open card, with its choices: they are few.
            Section::Question => (usize::MAX, 700),
            // Every open ask, and `ASKED_CLOSED` answered (`keep_asked`).
            Section::Asked => (usize::MAX, 200),
        };
        Caps { items, chars }
    }

    /// How `item` of this section reaches the voice: the one place that
    /// decides it, for every place. A page turns a weight into its
    /// provider's frames; it never decides one.
    ///
    /// The text side hands back only the result of work she handed off, a
    /// card, and memory written (Hanli 2026-12-21: 「只给状态变化等关键信息…
    /// 也不能单独给, 触发语音的一轮」). Told, at a quiet moment: the first item
    /// that answers an ask of hers (a `tell_voice` naming it, a Did of the
    /// run that serves it, or that run's end), a card, and progress she asked
    /// for ([`Item::progress`]). Quiet: everything else — memory written, a
    /// find or a deed nobody asked for, a correction, an unasked question,
    /// a second answer to one ask, anything told [`FOR_THEM`]. Whether a
    /// thing answers her ask is the text side's judgment (`tell_voice`'s
    /// `for`), or the run that serves it; the engine only delivers it.
    pub(crate) fn weight(self, item: &Item) -> Weight {
        match self {
            Section::Doing if item.progress => Weight::Tell,
            Section::Doing => Weight::Never,
            // An ask is told back by what answers it, not by itself.
            Section::Asked => Weight::Never,
            // A yes only the person can give.
            Section::Question if item.is_card() => Weight::Tell,
            // Memory written is context: she knows it, nothing is asked.
            Section::Did if item.memory => Weight::Quiet,
            _ if item.answers.is_some() && !item.again => Weight::Tell,
            _ => Weight::Quiet,
        }
    }

    /// What is said with `item` as it is pushed: [`SAY_THE_ANSWER`] with one
    /// that is told and ends an ask of hers, never with a question or with
    /// work that goes on.
    fn said_with(self, item: &Item) -> &'static str {
        let ends = item.answers.is_some() && !item.goes_on;
        match (self, self.weight(item)) {
            (Section::Found | Section::Did, Weight::Tell) if ends => SAY_THE_ANSWER,
            _ => "",
        }
    }

    fn word(self) -> &'static str {
        match self {
            Section::Doing => "doing",
            Section::Did => "did",
            Section::Found => "found",
            Section::Correction => "correction",
            Section::Question => "question",
            Section::Asked => "asked",
        }
    }
}

/// One thing in the view.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Item {
    /// Its id, the same at every build: from its row's place in the session
    /// file, or from the live fact it is (a card's id, a task's).
    pub(crate) id: String,
    pub(crate) section: Section,
    /// What it says, without the marker.
    pub(crate) text: String,
    /// Still under way: a running turn or task, an open card, an open ask.
    pub(crate) open: bool,
    /// The Asked it answers, when it names one.
    pub(crate) answers: Option<String>,
    /// It is what the person asked for aloud: the text side said so
    /// (`tell_voice {for: them}`, [`FOR_THEM`]).
    pub(crate) for_them: bool,
    /// A card's tool call (`PendingAskUser::call`).
    pub(crate) call: Option<String>,
    /// It answers an ask an item before it answered already.
    pub(crate) again: bool,
    /// The ask it answers goes on in a background task: not its end.
    pub(crate) goes_on: bool,
    /// A memory kept or changed: a Did that is always quiet. One that could
    /// not be is an ordinary Did, told when it answers her ask.
    pub(crate) memory: bool,
    /// A Did of the run still serving the ask it answers: not pushed until
    /// that run is over, since its own words may follow ([`first_answers`]).
    pub(crate) waits: bool,
    /// Progress on her open asks, told because she asked to be kept posted
    /// ([`TalkView::progress_item`]).
    pub(crate) progress: bool,
    /// Newer is larger: its row's index; live facts are the newest.
    order: usize,
}

impl Item {
    fn new(id: String, section: Section, text: String, order: usize) -> Self {
        let text = cut(&text, section.caps().chars);
        Self {
            id,
            section,
            text,
            open: false,
            answers: None,
            for_them: false,
            call: None,
            again: false,
            goes_on: false,
            memory: false,
            waits: false,
            progress: false,
            order,
        }
    }

    fn open(self) -> Self {
        Self { open: true, ..self }
    }

    /// An open card of the session (`OpenCard::item`): a yes the person
    /// gives on the screen.
    fn is_card(&self) -> bool {
        self.section == Section::Question && self.id.starts_with("card-")
    }

    /// The item as a `state` event carries it to the page.
    pub(crate) fn told(&self) -> Value {
        let weight = self.section.weight(self);
        let says = self.section.said_with(self);
        json!({"id": self.id, "section": self.section, "weight": weight, "text": format!("{MARKER} {}{says}", self.text)})
    }
}

/// The view of a session for its talk: built by [`talk_view`], never kept.
#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct TalkView {
    items: Vec<Item>,
    /// What progress on her open asks says now, when an ask is open
    /// ([`TalkView::progress_item`]).
    progress: Option<String>,
}

impl TalkView {
    /// The ids of the open cards it shows (`card-…`).
    pub(crate) fn cards(&self) -> impl Iterator<Item = &str> {
        self.shown_cards().map(|(card, _, _)| card)
    }

    /// The open cards it shows, each with the tool call that raised it and
    /// its words (what it asks, the folder or file it names).
    pub(crate) fn shown_cards(&self) -> impl Iterator<Item = (&str, Option<&str>, &str)> {
        let cards = self.items.iter().filter(|item| item.is_card());
        cards.map(|item| (item.id.as_str(), item.call.as_deref(), item.text.as_str()))
    }

    /// The items, open first, then newest.
    pub(crate) fn items(&self) -> Vec<&Item> {
        let mut items: Vec<&Item> = self.items.iter().collect();
        items.sort_by_key(|item| (!item.open, std::cmp::Reverse(item.order)));
        items
    }

    /// The view as a voice reads it: at most [`RENDER_CHARS`], whole lines,
    /// open items first, then newest.
    pub(crate) fn render(&self) -> String {
        let mut out = String::from(MARKER);
        if self.items.is_empty() {
            out.push_str(" nothing under way and nothing new.");
            return out;
        }
        let mut size = out.chars().count();
        for item in self.items() {
            let line = format!("\n- {} {}: {}", item.section.word(), item.id, item.text);
            size += line.chars().count();
            if size > RENDER_CHARS {
                break;
            }
            out.push_str(&line);
        }
        out
    }

    /// The items to push to a voice told `told` already, as `state` items:
    /// each that reaches a voice unasked, once.
    pub(crate) fn untold(&self, told: &HashSet<String>) -> Vec<(String, Value)> {
        let pushed = |item: &&Item| self.weight(item) != Weight::Never && !item.waits && !told.contains(&item.id);
        self.items()
            .into_iter()
            .filter(pushed)
            .map(|item| (item.id.clone(), item.told()))
            .collect()
    }

    /// How `item` reaches the voice ([`Section::weight`]).
    pub(crate) fn weight(&self, item: &Item) -> Weight {
        item.section.weight(item)
    }

    /// What progress on her open asks says now; `None` with no ask open.
    pub(crate) fn progress(&self) -> Option<&str> {
        self.progress.as_deref()
    }

    /// The `n`th progress item of a talk she asked to be kept posted in: told
    /// (its weight), under an id of its own each time. `None` with no ask
    /// open. When it is due is [`progress_due`].
    pub(crate) fn progress_item(&self, n: u64) -> Option<Item> {
        let text = self.progress.clone()?;
        let item = Item::new(format!("progress-{n}"), Section::Doing, text, usize::MAX);
        Some(Item { progress: true, ..item.open() })
    }

    /// What a voice is told as its talk opens (design § 4.3): the items
    /// still under way and those that would reach it unasked, so she knows
    /// what was going on before she came; and the ids of the latter, told
    /// with it. `None` when there are none.
    pub(crate) fn at_open(&self) -> Option<(String, Vec<String>)> {
        let pushed = |item: &Item| self.weight(item) != Weight::Never && !item.waits;
        let items: Vec<&Item> = self.items().into_iter().filter(|i| i.open || pushed(i)).collect();
        if items.is_empty() {
            return None;
        }
        let mut out = format!("\n\n{MARKER} as this talk opens:");
        let mut ids = Vec::new();
        for item in &items {
            let line = format!("\n- {} {}: {}", item.section.word(), item.id, item.text);
            if out.chars().count() + line.chars().count() > RENDER_CHARS {
                break;
            }
            out.push_str(&line);
            if pushed(item) {
                ids.push(item.id.clone());
            }
        }
        Some((out, ids))
    }

    /// Whether the ask `id` is open, for a `text_side{drop}`.
    pub(crate) fn asked_is_open(&self, id: &str) -> bool {
        self.items
            .iter()
            .any(|item| item.section == Section::Asked && item.id == id && item.open)
    }
}

/// The view of `session` for a talk, from its row `from_row` on
/// ([`start_row`]) and the live facts as they are now. The one builder:
/// every reader calls it.
pub(crate) async fn talk_view(state: &ServerState, session: &str, from_row: usize) -> TalkView {
    let store = &state.manager.global_sessions;
    let (_, rows) = store.rows_since(session, from_row).unwrap_or_default();
    let talk = crate::server::resident::running_talk(session);
    let talk_run = talk.as_ref().and_then(|talk| talk.run());
    let live = Live {
        text_turn_runs: state.manager.has_pending_turn(session),
        tasks: state
            .tasks
            .list(session)
            .into_iter()
            .filter(BackgroundTask::is_running)
            .map(|task| started_by_its_root(state, task))
            .collect(),
        cards: open_cards(state, session, talk_run.as_deref()).await,
        app_writes: app_writes(state, &rows).await,
        served: talk.map(|talk| talk.served(state)).unwrap_or_default(),
    };
    build(&rows, from_row, &live)
}

/// `task`, its starting run read as that run's top-level one: a task a
/// subagent of the run serving an ask started is that ask's work too.
fn started_by_its_root(state: &ServerState, task: BackgroundTask) -> BackgroundTask {
    let run = task.run.as_deref().map(|run| crate::server::resident::root_run(&state.manager, run));
    BackgroundTask { run, ..task }
}

/// The row a talk's view starts from, fixed as it opens: the first row of
/// the newest text turn before it (a person's line or a prompt the engine
/// wrote to the text side), so typed work just before the talk is in it.
/// With no text turn, the session's end.
pub(crate) fn start_row(state: &ServerState, session: &str) -> usize {
    let rows = state
        .manager
        .global_sessions
        .get_chat_history(session)
        .unwrap_or_default();
    rows.iter()
        .rposition(starts_a_text_turn)
        .unwrap_or(rows.len())
}

/// A card open in a session, and whether a call of the voice's own asks it.
pub(crate) struct OpenCard {
    pub(crate) id: String,
    /// Its one question; `None` when it asks several (answered on the
    /// screen only).
    question: Option<crate::engine::tools::AskUserQuestion>,
    /// Its first question's words.
    asks: String,
    pub(crate) voice: bool,
    /// The tool call that raised it (`PendingAskUser::call`).
    call: Option<String>,
}

impl OpenCard {
    /// The Question item the voice is told: what it asks, under the card's
    /// id, and the choices she may answer for them once they said it aloud
    /// (`live_talk::text_side`), each a tap only when it is one
    /// (`permission::answer_is_a_tap`), and what a plain yes allows, when it
    /// allows one of them (`permission::plain_yes`).
    fn item(&self) -> Item {
        let id = format!("card-{}", self.id);
        let asks = cut(&self.asks, 160);
        let text = match &self.question {
            None => format!("needs their yes on the screen: \"{asks}\" ({id}; several questions: they answer it there)"),
            Some(question) => {
                let choice = |option: &crate::engine::tools::AskUserOption| {
                    let what = option.description.as_deref().map(|d| format!(" ({})", cut(d, 70))).unwrap_or_default();
                    let tap = match crate::engine::permission::answer_is_a_tap(question, &option.label) {
                        true => ", a tap on the screen only",
                        false => "",
                    };
                    format!("\"{}\"{what}{tap}", option.label)
                };
                let choices: Vec<String> = question.options.iter().map(choice).collect();
                // First: the item is cut at its section's length, and the choices are long.
                let yes = crate::engine::permission::plain_yes(question)
                    .map(|o| cut(o.description.as_deref().unwrap_or(&o.label), 160))
                    .map(|allows| format!(" A plain yes: choice \"yes\", which allows only this: {allows}."))
                    .unwrap_or_default();
                format!("needs their yes: \"{asks}\" ({id}).{yes} Choices: {}", choices.join("; "))
            }
        };
        Item { call: self.call.clone(), ..Item::new(id, Section::Question, text, usize::MAX).open() }
    }
}

/// The session's open cards (`pending_ask_user`), each marked as the voice's
/// when it was asked in the run tree of the talk's run `voice_run`. The one
/// reader of them for a talk: its own call's card says the call waits for a
/// yes (`live_talk::turn`), and every other is a Question here.
pub(crate) async fn open_cards(
    state: &ServerState,
    session: &str,
    voice_run: Option<&str>,
) -> Vec<OpenCard> {
    let pending = state.pending_ask_user.lock().await;
    let in_session = pending
        .iter()
        .filter(|(_, ask)| ask.session_id.as_deref() == Some(session));
    in_session
        .map(|(id, ask)| {
            let root = ask
                .run_id
                .as_deref()
                .map(|run| crate::server::resident::root_run(&state.manager, run));
            OpenCard {
                id: id.clone(),
                question: (ask.questions.len() == 1).then(|| ask.questions[0].clone()),
                asks: ask.questions.first().map(|q| q.question.clone()).unwrap_or_default(),
                voice: voice_run.is_some() && root.as_deref() == voice_run,
                call: ask.call.clone(),
            }
        })
        .collect()
}

/// Whether `event` may change `session`'s view: what was said or done there,
/// a status, a plan, a task, a card opened or answered.
pub(crate) fn touches_the_view(event: &ServerEvent, session: &str) -> bool {
    let of = |sid: Option<&String>| sid.is_some_and(|sid| sid == session);
    match event {
        ServerEvent::Message { session_id, .. }
        | ServerEvent::ContentBlockUpdate { session_id, .. }
        | ServerEvent::PlanUpdate { session_id, .. }
        | ServerEvent::AgentStatus { session_id, .. }
        | ServerEvent::SubagentSpawned { session_id, .. }
        | ServerEvent::SubagentResult { session_id, .. }
        | ServerEvent::AskUser { session_id, .. }
        | ServerEvent::WidgetResolved { session_id, .. }
        | ServerEvent::TurnComplete { session_id, .. } => of(session_id.as_ref()),
        ServerEvent::TasksUpdated { session_id, .. } => session_id == session,
        _ => false,
    }
}

/// What the view reads that is live, read once per build.
struct Live {
    text_turn_runs: bool,
    tasks: Vec<BackgroundTask>,
    cards: Vec<OpenCard>,
    /// The tool names, by place, that are an app's write actions.
    app_writes: HashSet<(String, String)>,
    /// Which run serves each ask, from the talk's watch (`live_talk::watch`).
    served: Served,
}

/// A call in the rows, with its result once it came.
struct Call {
    at: usize,
    /// When its row was written (seconds).
    when: u64,
    side: Side,
    name: String,
    args: Value,
    place: Option<String>,
    /// The run that made it.
    run: Option<String>,
    /// The result's text, and whether the call failed.
    result: Option<(String, bool)>,
}

/// The view from `rows` (the session's from row `from_row` on) and `live`.
fn build(rows: &[ChatMsg], from_row: usize, live: &Live) -> TalkView {
    let (calls, typed) = read_rows(rows, from_row);
    let mut items = Vec::new();
    let asks = asked(&calls);
    let mut answered: HashSet<String> = HashSet::new();
    for call in calls.iter().filter(|call| call.side == Side::Text) {
        let Some(mut item) = of_a_text_call(call, live, &asks) else {
            continue;
        };
        if item.section == Section::Did && item.answers.is_none() {
            item.answers = served_by(call, &asks, &live.served, &answered);
        }
        answered.extend(item.answers.clone());
        items.push(item);
    }
    first_answers(&mut items, &asks, &live.served);
    // An ask nothing else answered is answered by its run's end.
    let mut ends: Vec<&Ask> = asks
        .values()
        .filter(|ask| !ask.dropped && !answered.contains(&ask.id))
        .collect();
    ends.sort_by_key(|ask| ask.at);
    for ask in ends {
        let Some((run, Some(failed))) = live.served.asks.get(&ask.id) else {
            continue;
        };
        // Its run handed the work to a background task that still runs:
        // the ask goes on there, and the task's end tells it (`watch`).
        // Only a task that run started, after the ask.
        let behind = live
            .tasks
            .iter()
            .find(|task| run.is_some() && task.run == *run && task.started_at / 1000 >= ask.when);
        items.push(ask.ended(*failed, behind.map(|task| task.title.as_str())));
        answered.insert(ask.id.clone());
    }
    items.extend(keep_asked(
        asks.values()
            .map(|ask| ask.item(answered.contains(&ask.id)))
            .collect(),
    ));
    let progress = progress(&calls, &asks, &answered, live);
    items.extend(doing(&calls, typed, live));
    items.extend(live.cards.iter().filter(|card| !card.voice).map(OpenCard::item));
    let items = capped(items);
    TalkView { items, progress }
}

/// Which item is the first answer to each of her asks; every other answer
/// is `again`. The text side's own words (a `tell_voice` naming the ask)
/// win over a Did of the run that serves it: they say the result, a Did
/// only that a tool ran. A Did of a run still serving the ask `waits`: the
/// words may follow, so it is not pushed until that run is over.
///
/// Her `remember` is answered by the memory kept, quietly: she said she would
/// keep it, so the text side's own "saved" after it is `again`, or she says
/// it twice (2026-12-21). One that was not kept is told.
fn first_answers(items: &mut [Item], asks: &HashMap<String, Ask>, served: &Served) {
    let kept: HashSet<String> = items
        .iter()
        .filter(|item| item.memory)
        .filter_map(|item| item.answers.clone())
        .filter(|id| asks.get(id).is_some_and(|ask| ask.remember))
        .collect();
    let told: HashSet<String> = items
        .iter()
        .filter(|item| item.section != Section::Did)
        .filter_map(|item| item.answers.clone())
        .collect();
    let mut first = HashSet::new();
    for item in items.iter_mut() {
        let Some(ask) = item.answers.clone() else { continue };
        if kept.contains(&ask) {
            item.again = true;
            continue;
        }
        let did = item.section == Section::Did;
        let gives_way = did && told.contains(&ask);
        item.again = gives_way || first.contains(&ask);
        item.waits = did && !gives_way && served.asks.get(&ask).is_some_and(|(_, over)| over.is_none());
        if !gives_way {
            first.insert(ask);
        }
    }
}

/// Whether progress is told now, in a talk she asked to be kept posted in:
/// [`PROGRESS_EVERY`] since it was turned on or last told, a line to tell
/// (an ask of hers is open), and not the words told last. The one rule of
/// it (`talk_view_cases.json` `progress` holds the phone to it).
pub(crate) fn progress_due(since: Duration, line: Option<&str>, last: Option<&str>) -> bool {
    since >= PROGRESS_EVERY && line.is_some() && line != last
}

/// What progress on her open asks says: the asks, the text side's newest
/// call since the first of them, and its running background tasks. `None`
/// with no ask open.
fn progress(calls: &[Call], asks: &HashMap<String, Ask>, answered: &HashSet<String>, live: &Live) -> Option<String> {
    let mut open: Vec<&Ask> = asks.values().filter(|ask| !ask.dropped && !answered.contains(&ask.id)).collect();
    open.sort_by_key(|ask| ask.at);
    let first = open.first()?.at;
    let named: Vec<String> = open.iter().map(|ask| format!("{} (\"{}\")", ask.id, cut(&ask.what, 60))).collect();
    let mut text = format!("still working on your ask {}", named.join(", "));
    let newest = calls.iter().rev().find(|c| c.side == Side::Text && c.at > first && c.name != TELL_VOICE);
    if let Some(call) = newest {
        let state = if call.result.is_none() { "now" } else { "last" };
        text.push_str(&format!("; {state}: {}", call.name));
    }
    for task in live.tasks.iter().take(DOING_TASKS) {
        let activity = task.activity.as_deref().map(|a| format!(" ({a})")).unwrap_or_default();
        text.push_str(&format!("; background task: {}{activity}", task.title));
    }
    Some(text)
}

/// The calls in `rows`, each with its result, and the newest typed line of
/// the text side (its index and words).
fn read_rows(rows: &[ChatMsg], from_row: usize) -> (Vec<Call>, Option<(usize, String)>) {
    let mut calls: Vec<Call> = Vec::new();
    let mut typed = None;
    for (i, row) in rows.iter().enumerate() {
        let at = from_row + i;
        match tool_row(row, LEAD_AGENT_ID) {
            Some(ToolRow::Call { name, args }) => {
                calls.push(Call {
                    at,
                    when: row.timestamp,
                    side: row.side(),
                    name,
                    args,
                    place: row.place.clone(),
                    run: row.run_id.clone(),
                    result: None,
                });
            }
            // A result answers the first call of its name, on its side, still waiting.
            Some(ToolRow::Result { name, text }) => {
                let waiting = calls
                    .iter_mut()
                    .find(|c| c.result.is_none() && c.side == row.side() && c.name == name);
                if let Some(call) = waiting {
                    call.result = Some((text, row.failed));
                }
            }
            None if starts_a_text_turn(row) => typed = Some((at, row.content.clone())),
            None => {}
        }
    }
    (calls, typed)
}

/// A person's line or an engine prompt to the text side: where its turns start.
fn starts_a_text_turn(row: &ChatMsg) -> bool {
    !row.is_observation && row.side() == Side::Text && row.author().is_person()
}

/// What a voice asked of the text side, by id.
struct Ask {
    id: String,
    at: usize,
    /// When it was asked (seconds).
    when: u64,
    what: String,
    remember: bool,
    dropped: bool,
}

impl Ask {
    fn item(&self, answered: bool) -> Item {
        let kind = if self.remember { "to keep" } else { "your ask" };
        let state = match (answered, self.dropped) {
            (true, _) => " (answered)",
            (false, true) => " (dropped)",
            (false, false) => "",
        };
        let item = Item::new(
            self.id.clone(),
            Section::Asked,
            format!("{kind}: \"{}\"{state}", self.what),
            self.at,
        );
        match answered || self.dropped {
            true => item,
            false => item.open(),
        }
    }
}

impl Ask {
    /// The ask's run is over and nothing else answered it: a Did that says
    /// how it ended, told.
    /// `behind`: the background task it goes on in, still running.
    fn ended(&self, failed: bool, behind: Option<&str>) -> Item {
        let what = cut(&self.what, 60);
        let text = match (failed, behind) {
            (true, _) => format!("could not finish your ask {} (\"{what}\")", self.id),
            (false, Some(task)) => format!(
                "your ask {} (\"{what}\") goes on in a background task ({}); its result is told when it ends",
                self.id,
                cut(task, 60)
            ),
            (false, None) => format!("done with your ask {} (\"{what}\"); anything to show is in the chat", self.id),
        };
        // Going on behind is not the end: the end, when it comes, is an
        // item of its own, told too.
        let id = match (failed, behind) {
            (false, Some(_)) => format!("b{}", self.id),
            _ => format!("e{}", self.id),
        };
        let item = Item::new(id, Section::Did, text, usize::MAX - 1);
        Item { answers: Some(self.id.clone()), goes_on: !failed && behind.is_some(), ..item }
    }
}

/// The ask a Did of the text side answers: the one ask open on the call's
/// run (`live_talk::watch`), asked before it. With several open on that run
/// the Did is no answer to any: each closes by a `tell_voice{for}` naming
/// it, or by the run's end. ("Asked before it" is the ask's row, a moment
/// before it joined the run.)
fn served_by(call: &Call, asks: &HashMap<String, Ask>, served: &Served, answered: &HashSet<String>) -> Option<String> {
    let run = call.run.as_ref()?;
    let mut open = asks
        .values()
        .filter(|ask| !ask.dropped && ask.at < call.at && !answered.contains(&ask.id))
        .filter(|ask| served.asks.get(&ask.id).is_some_and(|(by, _)| by.as_ref() == Some(run)));
    match (open.next(), open.next()) {
        (Some(ask), None) => Some(ask.id.clone()),
        _ => None,
    }
}

/// The voice's asks in the calls, by id, with those it dropped marked.
fn asked(calls: &[Call]) -> HashMap<String, Ask> {
    let mut asks = HashMap::new();
    let voice = calls.iter().filter(|c| {
        c.side == Side::Voice && c.name == TEXT_SIDE && c.result.as_ref().is_some_and(|r| !r.1)
    });
    for call in voice {
        let field = |key: &str| {
            call.args
                .get(key)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        };
        match field("op").as_str() {
            op @ ("ask" | "remember") => {
                let (id, what, remember) = (field("asked"), field("what"), op == "remember");
                asks.insert(
                    id.clone(),
                    Ask {
                        id,
                        at: call.at,
                        when: call.when,
                        what,
                        remember,
                        dropped: false,
                    },
                );
            }
            "drop" => {
                if let Some(ask) = asks.get_mut(&field("id")) {
                    ask.dropped = true;
                }
            }
            _ => {}
        }
    }
    asks
}

/// What one call of the text side adds: a told item (`tell_voice`), or a
/// Did. Nothing while it runs, nor for a read.
fn of_a_text_call(call: &Call, live: &Live, asks: &HashMap<String, Ask>) -> Option<Item> {
    let (_, failed) = call.result.as_ref()?;
    let arg = |key: &str| {
        call.args
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or_default()
    };
    if call.name == TELL_VOICE {
        return told_by_the_text_side(call, *failed, asks);
    }
    let (done, undone) = match call.name.as_str() {
        "mcp__memory__memory_add" => {
            let memory = cut(arg("content"), MEMORY_CHARS);
            (
                format!("kept in memory: \"{memory}\""),
                format!("could not keep in memory: \"{memory}\""),
            )
        }
        "mcp__memory__memory_update" => {
            let memory = cut(
                if arg("content").is_empty() {
                    arg("id")
                } else {
                    arg("content")
                },
                MEMORY_CHARS,
            );
            (
                format!("changed a memory: \"{memory}\""),
                format!("could not change a memory: \"{memory}\""),
            )
        }
        "Write" | "Edit" => (
            format!("changed {}", arg("path")),
            format!("could not change {}", arg("path")),
        ),
        "Task" => (
            format!("ran a task: {}", arg("task")),
            format!("a task failed: {}", arg("task")),
        ),
        name => {
            let place = call.place.clone().unwrap_or_default();
            live.app_writes
                .contains(&(place.clone(), name.to_string()))
                .then_some(())?;
            let what = app_call(name, &place, &call.args);
            (format!("did {what}"), format!("could not do {what}"))
        }
    };
    let text = if *failed { undone } else { done };
    let memory = !*failed && call.name.starts_with("mcp__memory__");
    let item = Item::new(format!("d{}", call.at), Section::Did, text, call.at);
    Some(Item { memory, ..item })
}

/// How much of an app call's arguments a Did quotes.
const ARGS_CHARS: usize = 100;

/// An app's call as a Did names it: the tool, its place (none on the
/// phone), and what it was called with, so the voice can say what was done
/// (the song that plays, not only that something did).
fn app_call(name: &str, place: &str, args: &Value) -> String {
    let mut out = name.to_string();
    if !place.is_empty() {
        out.push_str(&format!(" in {place}"));
    }
    let mut words = Vec::new();
    args_said(args, &mut words);
    if !words.is_empty() {
        out.push_str(&format!(": {}", cut(&words.join(", "), ARGS_CHARS)));
    }
    out
}

/// The words and numbers in `args`, in order.
fn args_said(args: &Value, out: &mut Vec<String>) {
    match args {
        Value::String(text) if !text.trim().is_empty() => out.push(text.trim().to_string()),
        Value::Number(n) => out.push(n.to_string()),
        Value::Array(items) => items.iter().for_each(|item| args_said(item, out)),
        Value::Object(fields) => fields.values().for_each(|value| args_said(value, out)),
        _ => {}
    }
}

/// A `tell_voice` the engine answered: its kind's section, naming the ask it
/// answers, or that it is what the person asked for aloud. One that failed
/// (no talk was open) tells nothing.
fn told_by_the_text_side(call: &Call, failed: bool, asks: &HashMap<String, Ask>) -> Option<Item> {
    if failed {
        return None;
    }
    let arg = |key: &str| {
        call.args
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_string()
    };
    let text = arg("text");
    let (section, letter, said) = match arg("kind").as_str() {
        "found" => (Section::Found, "f", format!("found: {text}")),
        "correct" => (
            Section::Correction,
            "c",
            format!("{text} Correct it in your own words."),
        ),
        "ask_them" => (
            Section::Question,
            "q",
            format!("asks you to ask them: {text}"),
        ),
        _ => return None,
    };
    let answers = asks.get(&arg("for")).map(|ask| ask.id.clone());
    let for_them = answers.is_none() && arg("for") == FOR_THEM;
    let said = match answers.as_ref().and_then(|id| asks.get(id)) {
        Some(ask) => format!(
            "for your ask {} (\"{}\"): {text}",
            ask.id,
            cut(&ask.what, 60)
        ),
        None if for_them => format!("what they asked for: {text}"),
        None => said,
    };
    let item = Item::new(format!("{letter}{}", call.at), section, said, call.at);
    Some(Item {
        answers,
        for_them,
        ..item
    })
}

/// Every open ask, and the newest few that were answered or dropped.
fn keep_asked(mut asks: Vec<Item>) -> Vec<Item> {
    asks.sort_by_key(|item| std::cmp::Reverse(item.order));
    let (open, closed): (Vec<Item>, Vec<Item>) = asks.into_iter().partition(|item| item.open);
    open.into_iter()
        .chain(closed.into_iter().take(ASKED_CLOSED))
        .collect()
}

/// The text side at work now: its running turn (what was typed, its newest
/// call), and its running background tasks.
fn doing(calls: &[Call], typed: Option<(usize, String)>, live: &Live) -> Vec<Item> {
    let mut items = Vec::new();
    match &live.served.looking {
        // A look at what is said is no work to tell; one for her asks is.
        Some(asks) if asks.is_empty() => {}
        Some(asks) => {
            let mut asks = asks.clone();
            asks.sort();
            let text = format!("working on your ask {}", asks.join(", "));
            items.push(Item::new("doing-turn".to_string(), Section::Doing, text, usize::MAX).open());
        }
        None if live.text_turn_runs => items.push(typed_turn(calls, typed)),
        None => {}
    }
    items.extend(tasks_doing(live));
    items
}

/// The typed turn running: what was typed, and its newest call.
fn typed_turn(calls: &[Call], typed: Option<(usize, String)>) -> Item {
    let since = typed.as_ref().map_or(0, |(at, _)| *at);
    let newest = calls
        .iter()
        .rev()
        .find(|c| c.side == Side::Text && c.at > since);
    let mut text = match &typed {
        Some((_, words)) => format!("working on \"{}\"", cut(words, TYPED_CHARS)),
        None => "working".to_string(),
    };
    if let Some(call) = newest {
        let state = if call.result.is_none() { "now" } else { "last" };
        text.push_str(&format!("; {state}: {}", call.name));
    }
    Item::new("doing-turn".to_string(), Section::Doing, text, usize::MAX).open()
}

/// The session's running background tasks, the first few.
fn tasks_doing(live: &Live) -> impl Iterator<Item = Item> + '_ {
    live.tasks.iter().take(DOING_TASKS).map(|task| {
        let activity = task
            .activity
            .as_deref()
            .map(|a| format!(" ({a})"))
            .unwrap_or_default();
        let text = format!("background task: {}{activity}", task.title);
        Item::new(format!("task-{}", task.id), Section::Doing, text, usize::MAX).open()
    })
}

/// Each section held to its count, newest first; Asked is kept by
/// [`keep_asked`]. Items of one order (a running turn and an open card, both
/// live) stay as they were built, as on the phone (`_capped`).
fn capped(mut items: Vec<Item>) -> Vec<Item> {
    let mut newest: Vec<usize> = (0..items.len()).collect();
    newest.sort_by_key(|&i| std::cmp::Reverse(items[i].order));
    let mut seen: HashMap<Section, usize> = HashMap::new();
    let mut keep = vec![false; items.len()];
    for i in newest {
        let n = seen.entry(items[i].section).or_default();
        keep[i] = *n < items[i].section.caps().items;
        *n += 1;
    }
    let mut keep = keep.into_iter();
    items.retain(|_| keep.next().unwrap_or(false));
    items.sort_by_key(|item| item.order);
    items
}

/// The (place, tool) pairs among the text side's calls in `rows` that are an
/// app's write actions: an app's own tool, at its place, whose class is not
/// a read.
async fn app_writes(state: &ServerState, rows: &[ChatMsg]) -> HashSet<(String, String)> {
    let mut asked: HashSet<(String, String)> = HashSet::new();
    for row in rows.iter().filter(|r| r.side() == Side::Text) {
        if let (Some(ToolRow::Call { name, .. }), Some(place)) =
            (tool_row(row, LEAD_AGENT_ID), row.place.as_ref())
        {
            asked.insert((place.clone(), name));
        }
    }
    let mut writes = HashSet::new();
    for (place, name) in asked {
        let Some(skill) = state.manager.skills.get_skill(&place).await else {
            continue;
        };
        let read = crate::engine::permission::ActionClass::Read;
        if skill
            .tool_defs
            .iter()
            .any(|def| def.name == name && def.class != read)
        {
            writes.insert((place, name));
        }
    }
    writes
}

/// `text` cut to `most` characters.
fn cut(text: &str, most: usize) -> String {
    let text = text.trim();
    match text.chars().count() > most {
        true => format!(
            "{}…",
            text.chars()
                .take(most.saturating_sub(1))
                .collect::<String>()
        ),
        false => text.to_string(),
    }
}

#[cfg(test)]
mod tests;

/// The view's cases, exported for the phone's text side (C1): built here
/// through [`build`], kept in `live_talk/talk_view_cases.json`.
#[cfg(test)]
pub(crate) mod cases;
