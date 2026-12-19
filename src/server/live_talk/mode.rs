//! The two modes of a talk (doc/session.md § A live talk, its modes), and
//! the one place that knows them.
//!
//! - **Realtime** (聊天模式): a live voice model speaks, and her text side
//!   works beside it (`watch`, `text_side`, `tell_voice`).
//! - **Cascade** (工作模式): the page writes their speech down and sends it
//!   as an ordinary chat line said aloud (`heard`); the session's own model
//!   answers, and the page reads the reply aloud. No voice engine, no watch:
//!   the talk only holds the session's floor, so it is on record as open.
//!
//! What a place takes is its app's `live.modes` (absent: both); what a
//! session starts in is the mode last opened there (a switch sticks), else
//! cascade for a coding session (its folder a project, `preset::codes`), else realtime
//! ([`Modes::at`]). Whether a talk may be held at all is [`takes_talk`],
//! asked by the open door and by the page's state alike. Whether a turn is
//! listened to is [`answers_aloud`].
//!
//! Lock: no file but this one names a mode's variant
//! (`tests::a_mode_is_matched_in_one_place`); every other reads a fact of it.

use crate::engine::skill::record::LiveDecl;
use crate::server::chat::TurnStart;
use crate::state_fs::sessions::SessionMeta;
use serde::Serialize;

/// The mode of a talk. A closed set: matched here alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Mode {
    /// A live voice model, her text side beside it.
    Realtime,
    /// Speech written down, the session's own model, its reply read aloud.
    Cascade,
}

/// Every mode, in the order a page lists them.
const ALL: [Mode; 2] = [Mode::Realtime, Mode::Cascade];

/// What a page that names no mode opens: every page did before there were two.
impl Default for Mode {
    fn default() -> Self {
        Self::Realtime
    }
}

impl Mode {
    /// The word a page, an app's frontmatter and a session's file use.
    pub(crate) fn word(self) -> &'static str {
        match self {
            Self::Realtime => "realtime",
            Self::Cascade => "cascade",
        }
    }

    fn of_word(word: &str) -> Option<Self> {
        ALL.into_iter().find(|mode| mode.word() == word.trim())
    }

    /// The mode an `open` asks for: none named is realtime, as every page
    /// opened before there were two; a word no mode has is no mode.
    pub(crate) fn asked(word: Option<&str>) -> Option<Self> {
        match word.map(str::trim).filter(|w| !w.is_empty()) {
            None => Some(Self::default()),
            Some(word) => Self::of_word(word),
        }
    }

    /// Whether a voice model speaks in it: its own engine, the watch beside
    /// it, the voice's doors (`call`, `rows`) and her side's place in the
    /// session (so `tell_voice` finds a talk open).
    pub(crate) fn has_a_voice(self) -> bool {
        match self {
            Self::Realtime => true,
            Self::Cascade => false,
        }
    }
}

/// The modes a talk may be opened in at one place, and the one it starts in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Modes {
    pub(crate) default: Mode,
    pub(crate) allowed: Vec<Mode>,
}

impl Modes {
    /// The modes of a talk in the session `meta` keeps, at a place whose
    /// app declares `place` (`live:`; none at home). `default` is always
    /// one of `allowed`.
    pub(crate) fn at(meta: &SessionMeta, place: Option<&LiveDecl>) -> Self {
        let declared: Vec<Mode> = place
            .map(|decl| {
                ALL.into_iter()
                    .filter(|mode| decl.modes.iter().any(|w| w.trim() == mode.word()))
                    .collect()
            })
            .unwrap_or_default();
        // Absent, or naming no mode this engine knows: both.
        let allowed = if declared.is_empty() {
            ALL.to_vec()
        } else {
            declared
        };
        let here = |mode: &Mode| allowed.contains(mode);
        let picked = meta
            .talk_mode
            .as_deref()
            .and_then(Mode::of_word)
            .filter(here);
        let coding = crate::engine::session_spec::codes(meta)
            .then_some(Mode::Cascade)
            .filter(here);
        let default = picked
            .or(coding)
            .or(Some(Mode::Realtime).filter(here))
            .unwrap_or(allowed[0]);
        Self { default, allowed }
    }

    pub(crate) fn allows(&self, mode: Mode) -> bool {
        self.allowed.contains(&mode)
    }
}

/// Whether a talk may be held in the session `meta` keeps, with `agent` the
/// one who answers there, and in which modes at a place declaring `place`:
/// a session a person talks with Ling in (`takes_a_live_talk`), never her
/// companion's. The one judgment the open door (`turn::stand_to_talk`) and
/// the page's state (`page_state.takes_talk`) both ask.
pub(crate) fn takes_talk(
    meta: &SessionMeta,
    agent: &str,
    place: Option<&LiveDecl>,
) -> Option<Modes> {
    let hers = crate::server::chat::members::is_companion(agent);
    let may = crate::engine::session_spec::takes_a_live_talk(meta) && !hers;
    may.then(|| Modes::at(meta, place))
}

/// What the app of the place `place` declares of a talk (`live:`); none at
/// home, or for an app not installed.
pub(crate) async fn place_of(
    state: &crate::server::ServerState,
    place: &crate::engine::turn_place::TurnPlace,
) -> Option<LiveDecl> {
    let app = place.skill.as_deref()?;
    state
        .manager
        .skills
        .get_skill(app)
        .await
        .map(|skill| skill.live)
}

/// The pick a talk opened in `mode` leaves on its session: the next talk
/// there starts in it (a switch sticks). None when nothing changes.
pub(crate) fn picked(meta: &SessionMeta, mode: Mode) -> Option<String> {
    (meta.talk_mode.as_deref() != Some(mode.word())).then(|| mode.word().to_string())
}

/// Keep the mode a talk was opened in on its session ([`picked`]): the one
/// writer of `SessionMeta::talk_mode`.
pub(crate) fn keep_the_pick(store: &crate::state_fs::SessionStore, meta: &SessionMeta, mode: Mode) {
    let Some(word) = picked(meta, mode) else {
        return;
    };
    if let Err(error) = store.edit(&meta.id, |kept| kept.talk_mode = Some(word)) {
        tracing::warn!(
            "[live] the talk's mode is not kept in {}: {error:#}",
            meta.id
        );
    }
}

/// The mode of the talk on `session`'s floor, as a turn of the text side
/// meets it (`Talk::floor_mode`): none with no talk open.
pub(crate) fn on_the_floor(session: &str) -> Option<Mode> {
    crate::server::resident::running_talk(session).map(|talk| talk.floor_mode())
}

/// Whether the person listens to a turn: started by `start`, said aloud
/// (`heard`) or not, while the talk on the session's floor is `talk`.
/// Only while a cascade talk holds the floor: then a line said aloud, a
/// task's end told, and the look a switch left behind are answered for the
/// ear (`TurnStart::is_for_a_listener`); typed lines are not. The one
/// decider: its result rides the turn's settings (`TurnSettings::aloud`) and
/// marks its run (`AgentRunRecord::aloud`).
pub(crate) fn answers_aloud(start: TurnStart, heard: bool, talk: Option<Mode>) -> bool {
    let cascade = match talk {
        Some(Mode::Cascade) => true,
        Some(Mode::Realtime) | None => false,
    };
    cascade && start.is_for_a_listener(heard)
}

#[cfg(test)]
#[path = "mode_tests.rs"]
mod tests;
