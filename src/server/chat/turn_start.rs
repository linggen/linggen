//! Who started a turn: one closed set, and everything a start decides read
//! from it here — what the turn may read without asking, whether its words
//! are a person's, whether they were spoken aloud (and so heard back), and
//! which kind of turn it is for Yinyue's reply (held or shown, which speaking
//! contract, which finalizer).
//!
//! A door says its start once, when it builds the turn's [`ChatRunCtx`]
//! (`start`); nothing else names a kind of start. Each projection below is
//! one exhaustive `match`, so a new kind of start does not compile until it
//! says what it reads, how it is attributed and whether it is held.
//! Lock: `structure_lock::a_start_is_decided_and_projected_in_one_place`.
//!
//! Not decided here, and why: the session policy (`policy::TurnBy` — decided
//! before the start, because the owner's chat needs the policy's preset), and
//! the starts the engine makes itself (a mission, a Task child, the MCP door's
//! headless run). Those are members of the engine crate's own closed set,
//! `ReadStart`, which `reads` projects onto and which alone says what any
//! start may read (lock: `a_standing_for_reads_is_named_in_one_place`).

use super::handler::TurnOrigin;
use crate::engine::permission::{ReadOrigin, ReadStart};
use crate::engine::session_spec::Driver;
use crate::engine::side::Side;
use crate::engine::turn_place::TurnSettings;
use crate::engine::AgentEngine;
use crate::server::resident::Origin;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TurnStart {
    /// The owner typed it, at this Mac, in their own chat. The only start a
    /// secret file may be asked of its owner for.
    OwnerHere,
    /// A person's words through any other door: a remote surface, a room's
    /// guest, an app's or a skill's page, her avatar.
    Person,
    /// A person's words spoken to her avatar and heard (`/api/stt`, then her
    /// door's `asked_aloud`): a person's words in every way [`Self::Person`]
    /// is, kept as a line they spoke, and answered aloud even where the page
    /// shows the line. Built by [`Self::at_her_avatar`] alone.
    Aloud,
    /// A person's live talk with a voice model (`server::live_talk`): one
    /// open turn of the session, its words theirs, its calls asked for by
    /// the voice. Not the owner typing, so no secret file is asked of it, and
    /// her voice says her words itself.
    LiveVoice,
    /// A chat message a speaker relayed in (`sender`): not the sender's words.
    Relayed,
    /// A message kept in a restart's plan and sent again.
    Resumed,
    /// What the engine or another agent started for an agent that is not hers:
    /// a task's end told, a delivered `agent_chat`, a delegated run, a light
    /// reply, an approved plan's run.
    Engine,
    /// A turn of hers the engine started (never `Origin::Person`: a person's
    /// words to her are [`Self::Person`]). Built by [`Self::told`],
    /// [`Self::at_her_door`] and [`Self::resent_at_her_door`] alone.
    Hers(Origin),
    /// A turn of the text side the engine starts beside a live talk, to
    /// look at what is said there (design-one-agent-many-models § 7.4): a
    /// typed turn at the talk's place, its kickoff no row, the person's
    /// words already rows of the voice. A person's typed message during a
    /// talk is not this: it keeps its own start.
    BesideTheTalk,
    /// Ling's greeting or starter tip (`server::ling_events::speak`): a
    /// hidden kickoff the engine wrote, whose reply is shown as it comes. No
    /// one asked, so its failure is no line of the chat.
    LingsEvent,
}

impl TurnStart {
    pub(super) fn accepts_approval(self) -> bool {
        matches!(self, Self::OwnerHere)
    }

    /// A chat message's start. `door`: where it was admitted; `relayed`: a
    /// speaker's `sender` came with it; `owners_own_chat`: the session is the
    /// owner's own plain chat — theirs, no room guest, no skill's page, the
    /// chat preset.
    pub(super) fn of_chat(door: TurnOrigin, relayed: bool, owners_own_chat: bool) -> Self {
        match (door, relayed) {
            (TurnOrigin::Resumed, _) => Self::Resumed,
            (TurnOrigin::LingsEvent, _) => Self::LingsEvent,
            (_, true) => Self::Relayed,
            (TurnOrigin::LocalPerson, false) if owners_own_chat => Self::OwnerHere,
            (TurnOrigin::LocalPerson | TurnOrigin::Person, false) => Self::Person,
        }
    }

    /// The start of a turn told to `agent` (a task's end, or the turn a
    /// restart continues): hers when it is her turn, else the engine's.
    pub(crate) fn told(agent: &str, told: Origin) -> Self {
        Self::of_her_kind(Origin::for_agent(agent, told), Self::Engine)
    }

    /// The start of a turn at her door, of the origin her door names: a
    /// `Person` origin there is a person's words (her avatar chat).
    pub(crate) fn at_her_door(origin: Origin) -> Self {
        Self::of_her_kind(origin, Self::Person)
    }

    /// [`Self::at_her_door`] for a turn kept in a restart's plan and run
    /// again: a person's words sent again are not spoken now.
    pub(crate) fn resent_at_her_door(origin: Origin) -> Self {
        Self::of_her_kind(origin, Self::Resumed)
    }

    /// The start of a person's words to her avatar: spoken (heard, then
    /// written as a line) or typed.
    pub(crate) fn at_her_avatar(asked_aloud: bool) -> Self {
        match asked_aloud {
            true => Self::Aloud,
            false => Self::Person,
        }
    }

    /// `origin` as a start: her kinds are `Hers`; `Origin::Person` is
    /// `person`, which the door chose.
    fn of_her_kind(origin: Origin, person: Self) -> Self {
        match origin.is_hers() {
            true => Self::Hers(origin),
            false => person,
        }
    }

    /// What the turn stands as for reads, given what the session stood as
    /// when the turn before it ended: only the owner's own typing stands as
    /// the owner (a secret file may be asked of them); any other start keeps
    /// how freely it may look and nothing more. Projected onto the engine's
    /// own closed set of starts, which says what each reads (`ReadStart`).
    fn reads(self, was: ReadOrigin) -> ReadOrigin {
        match self {
            Self::OwnerHere => ReadStart::OwnerTyped,
            Self::Person
            | Self::Aloud
            | Self::LiveVoice
            | Self::BesideTheTalk
            | Self::Relayed
            | Self::Resumed
            | Self::Engine
            | Self::LingsEvent
            | Self::Hers(_) => ReadStart::Unattended(was),
        }
        .standing()
    }

    /// Whether the turn answers a person's own words in this session: what
    /// it files as the user's voice, and whether it may relay their answer to
    /// a waiting question (`answer_prompt`).
    fn person_spoke(self) -> bool {
        match self {
            Self::OwnerHere | Self::Person | Self::Aloud | Self::LiveVoice => true,
            Self::BesideTheTalk
            | Self::Relayed
            | Self::Resumed
            | Self::Engine
            | Self::LingsEvent
            | Self::Hers(_) => false,
        }
    }

    /// Whether the person spoke these words aloud: the line is kept marked as
    /// heard, and her answer is spoken even where the page shows it (a
    /// person who asked by voice is not reading). Muted, it is still words only.
    pub(crate) fn asked_aloud(self) -> bool {
        match self {
            Self::Aloud => true,
            Self::OwnerHere
            | Self::Person
            | Self::LiveVoice
            | Self::BesideTheTalk
            | Self::Relayed
            | Self::Resumed
            | Self::Engine
            | Self::LingsEvent
            | Self::Hers(_) => false,
        }
    }

    /// Whether the turn speaks to someone listening, when a talk that reads
    /// replies aloud holds the floor (`live_talk::mode::answers_aloud`, the
    /// one decider, adds the talk): a person's line said aloud (`heard`), a
    /// task's end told, and a look beside a talk (the one a switch of mode
    /// leaves behind). A typed line is read on the screen; her turns,
    /// relayed and resent lines, and a live voice's own turn are not this.
    pub(crate) fn is_for_a_listener(self, heard: bool) -> bool {
        match self {
            Self::OwnerHere | Self::Person => heard,
            Self::Engine | Self::BesideTheTalk => true,
            Self::Aloud
            | Self::LiveVoice
            | Self::Relayed
            | Self::Resumed
            | Self::LingsEvent
            | Self::Hers(_) => false,
        }
    }

    /// The kind of turn for her reply: held, contract, finalizer
    /// ([`Origin`]). Every start but hers is the answer path.
    pub(crate) fn origin(self) -> Origin {
        match self {
            Self::OwnerHere
            | Self::Person
            | Self::Aloud
            | Self::LiveVoice
            | Self::BesideTheTalk
            | Self::Relayed
            | Self::Resumed
            | Self::Engine
            | Self::LingsEvent => Origin::Person,
            Self::Hers(origin) => origin,
        }
    }

    /// Which side of Ling the turn is (`engine::side`): a live talk is the
    /// voice's; every other start is the text side's, a turn beside a talk
    /// included.
    pub(crate) fn side(self) -> Side {
        match self {
            Self::LiveVoice => Side::Voice,
            Self::OwnerHere
            | Self::Person
            | Self::Aloud
            | Self::BesideTheTalk
            | Self::Relayed
            | Self::Resumed
            | Self::Engine
            | Self::LingsEvent
            | Self::Hers(_) => Side::Text,
        }
    }

    /// Whether the turn's kickoff is kept as a row of the session. A turn
    /// beside a talk keeps none: its kickoff rides as the run's note, so a
    /// lesson's many looks fill no thread (design § 7.3): nothing the turn
    /// would write for its kickoff (the row, its recall, the world, the
    /// memory start) is written (`runtime::push_user_turn_with_recall`).
    pub(crate) fn keeps_its_kickoff(self) -> bool {
        match self {
            Self::BesideTheTalk => false,
            Self::OwnerHere
            | Self::Person
            | Self::Aloud
            | Self::LiveVoice
            | Self::Relayed
            | Self::Resumed
            | Self::Engine
            | Self::LingsEvent
            | Self::Hers(_) => true,
        }
    }

    /// Whether the turn's reply is held for its caller: neither shown as it
    /// comes nor kept by the engine (`RunSetup::reply_held`). Her held kinds
    /// are said by her finalizer; a look beside a talk is the watch's to keep
    /// or drop (`live_talk::watch`): a SILENT one leaves nothing. So a held
    /// turn never takes in what a person types meanwhile, steered or not
    /// (`runtime::wire_inbox`): a reply held for its caller would not answer
    /// them. Their words wait and run as their own turn (`turn_line`). What
    /// is said aloud and the voice's asks still reach a look at its next
    /// step, by its run's mailbox, not this inbox.
    pub(crate) fn holds_its_reply(self) -> bool {
        match self {
            Self::BesideTheTalk => true,
            Self::Hers(origin) => origin.held(),
            Self::OwnerHere
            | Self::Person
            | Self::Aloud
            | Self::LiveVoice
            | Self::Relayed
            | Self::Resumed
            | Self::Engine
            | Self::LingsEvent => false,
        }
    }

    /// Whether the chat shows that the turn failed (its error line, the
    /// sign-in card). A held turn of hers, and Ling's own event turn, is one
    /// nobody asked for: its failure is in the log and the run's record, never a line of the chat
    /// (`helpers::end_failed_turn`). A look beside a talk serves what the
    /// person asked for aloud, so its failure shows.
    pub(crate) fn tells_its_failure(self) -> bool {
        match self {
            Self::Hers(origin) => !origin.held(),
            Self::LingsEvent => false,
            Self::OwnerHere
            | Self::Person
            | Self::Aloud
            | Self::LiveVoice
            | Self::BesideTheTalk
            | Self::Relayed
            | Self::Resumed
            | Self::Engine => true,
        }
    }

    /// Whether a SILENT after words leaves the words as the turn's reply
    /// (`RunSetup::keeps_words_over_a_silence`): a look beside a talk is told
    /// more at its next steps (its mailbox), and a SILENT then has nothing to
    /// add to what it said. Every other turn's caller reads its newest reply
    /// as it always did (Yinyue's finalizer, a task's teller, a delegate).
    pub(crate) fn keeps_words_over_a_silence(self) -> bool {
        match self {
            Self::BesideTheTalk => true,
            Self::OwnerHere
            | Self::Person
            | Self::Aloud
            | Self::LiveVoice
            | Self::Relayed
            | Self::Resumed
            | Self::Engine
            | Self::LingsEvent
            | Self::Hers(_) => false,
        }
    }

    /// Who drives the turn: the engine's own loop, or a live voice — its
    /// side's (`Side::facts`). Nothing else says so of a turn (the prompt
    /// export asks for either, to show it).
    pub(super) fn driver(self) -> Driver {
        self.side().facts().driver
    }

    /// Put this start's standing for reads, and its driver, on the engine's
    /// session — decided here, where every turn of a session meets, and
    /// never left over from the turn before.
    pub(crate) fn stand_for_reads(self, engine: &mut AgentEngine) {
        let (was, drove) = (
            engine.session_spec().read_origin,
            engine.session_spec().driver,
        );
        let (stands, drives) = (self.reads(was), self.driver());
        if stands != was || drives != drove {
            engine.respec(|spec| {
                spec.read_origin = stands;
                spec.driver = drives;
            });
        }
    }

    /// The turn is over: no voice is left driving the session.
    pub(super) fn stand_down(self, engine: &mut AgentEngine) {
        if self.driver() != Driver::default() {
            engine.respec(|spec| spec.driver = Driver::default());
        }
    }

    /// `turn` as this start begins it: whether a person spoke is the
    /// start's, whatever the caller built.
    pub(crate) fn settings(self, turn: TurnSettings) -> TurnSettings {
        TurnSettings {
            person_spoke: self.person_spoke(),
            heard: self.heard(turn.heard),
            ..turn
        }
    }

    /// The words heard, kept on a spoken turn alone — and a spoken turn that
    /// was handed none holds an empty line, which names no option: what a
    /// relayed answer (`answer_prompt`) is weighed against is never absent
    /// on a turn the person spoke, and never present on one they did not.
    fn heard(self, words: Option<String>) -> Option<String> {
        match self {
            Self::Aloud => Some(words.unwrap_or_default()),
            Self::OwnerHere
            | Self::Person
            | Self::LiveVoice
            | Self::BesideTheTalk
            | Self::Relayed
            | Self::Resumed
            | Self::Engine
            | Self::LingsEvent
            | Self::Hers(_) => None,
        }
    }
}

/// Every start and what it says, for the phone's case file (`session_cases_tests`).
#[cfg(test)]
impl TurnStart {
    /// The start after this one, none after the last: a new kind of start
    /// does not compile until it is in the file.
    fn next(self) -> Option<Self> {
        Some(match self {
            Self::OwnerHere => Self::Person,
            Self::Person => Self::Aloud,
            Self::Aloud => Self::LiveVoice,
            Self::LiveVoice => Self::BesideTheTalk,
            Self::BesideTheTalk => Self::Relayed,
            Self::Relayed => Self::Resumed,
            Self::Resumed => Self::Engine,
            Self::Engine => Self::LingsEvent,
            Self::LingsEvent => Self::Hers(Origin::Asked),
            Self::Hers(origin) => Self::Hers(origin.next()?),
        })
    }

    pub(super) fn exported() -> Vec<serde_json::Value> {
        std::iter::successors(Some(Self::OwnerHere), |start| start.next())
            .map(|start| {
                serde_json::json!({
                    "start": match start {
                        Self::Hers(origin) => format!("Hers({origin:?})"),
                        other => format!("{other:?}"),
                    },
                    "person_spoke": start.person_spoke(),
                    "asked_aloud": start.asked_aloud(),
                    "side": format!("{:?}", start.side()),
                    "driver": start.driver(),
                    "keeps_its_kickoff": start.keeps_its_kickoff(),
                    "holds_its_reply": start.holds_its_reply(),
                    "tells_its_failure": start.tells_its_failure(),
                    "keeps_words_over_a_silence": start.keeps_words_over_a_silence(),
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use TurnOrigin::{LocalPerson, Person as Remote, Resumed};

    /// Every kind of start × what it says — the design table, executable.
    /// (reads after an owner's turn, reads after a task, a person spoke, the
    /// origin's name.)
    /// Her avatar's spoken words are hers to answer aloud, never a cascade
    /// talk's line (`live_talk::mode::answers_aloud` holds the rest of the table).
    #[test]
    fn her_avatars_words_are_not_a_listeners_turn() {
        for heard in [false, true] {
            assert!(!TurnStart::Aloud.is_for_a_listener(heard));
        }
    }

    #[test]
    fn every_start_projects_as_the_table_says() {
        use ReadOrigin::{LocalOwner, LocalTask, Other};
        let rows = [
            (TurnStart::OwnerHere, LocalOwner, LocalOwner, true, "user"),
            (TurnStart::Person, LocalTask, LocalTask, true, "user"),
            (TurnStart::Aloud, LocalTask, LocalTask, true, "user"),
            (TurnStart::LiveVoice, LocalTask, LocalTask, true, "user"),
            (TurnStart::Relayed, LocalTask, LocalTask, false, "user"),
            (TurnStart::Resumed, LocalTask, LocalTask, false, "user"),
            (TurnStart::Engine, LocalTask, LocalTask, false, "user"),
            (
                TurnStart::BesideTheTalk,
                LocalTask,
                LocalTask,
                false,
                "user",
            ),
            (TurnStart::LingsEvent, LocalTask, LocalTask, false, "user"),
            (
                TurnStart::Hers(Origin::Asked),
                LocalTask,
                LocalTask,
                false,
                "asked",
            ),
            (
                TurnStart::Hers(Origin::Glance),
                LocalTask,
                LocalTask,
                false,
                "glance",
            ),
        ];
        for (start, after_owner, after_task, spoke, name) in rows {
            assert_eq!(start.reads(LocalOwner), after_owner, "{start:?}");
            assert_eq!(start.reads(LocalTask), after_task, "{start:?}");
            assert_eq!(
                start.reads(Other),
                if start == TurnStart::OwnerHere {
                    LocalOwner
                } else {
                    Other
                },
                "{start:?}"
            );
            assert_eq!(start.person_spoke(), spoke, "{start:?}");
            assert_eq!(start.asked_aloud(), start == TurnStart::Aloud, "{start:?}");
            assert_eq!(start.origin().name(), name, "{start:?}");
            let voice = matches!(start, TurnStart::LiveVoice);
            assert_eq!(start.driver() == Driver::LiveVoice, voice, "{start:?}");
            assert_eq!(start.side() == Side::Voice, voice, "{start:?}");
            assert_eq!(
                start.keeps_its_kickoff(),
                start != TurnStart::BesideTheTalk,
                "{start:?}"
            );
            let held = start == TurnStart::BesideTheTalk || start.origin().held();
            assert_eq!(start.holds_its_reply(), held, "{start:?}");
            let unasked = matches!(start, TurnStart::Hers(Origin::Glance) | TurnStart::LingsEvent);
            assert_eq!(start.tells_its_failure(), !unasked, "{start:?}");
            assert_eq!(
                start.keeps_words_over_a_silence(),
                start == TurnStart::BesideTheTalk,
                "{start:?}"
            );
        }
    }

    #[test]
    fn a_chat_message_is_started_by_its_door_and_session() {
        assert_eq!(
            TurnStart::of_chat(LocalPerson, false, true),
            TurnStart::OwnerHere
        );
        // Not the owner's own plain chat (a skill's page, a room's guest).
        assert_eq!(
            TurnStart::of_chat(LocalPerson, false, false),
            TurnStart::Person
        );
        // Not at this Mac: a person's words, no standing as the owner.
        assert_eq!(TurnStart::of_chat(Remote, false, true), TurnStart::Person);
        assert_eq!(
            TurnStart::of_chat(LocalPerson, true, true),
            TurnStart::Relayed
        );
        assert_eq!(TurnStart::of_chat(Remote, true, false), TurnStart::Relayed);
        // A resent message is nobody's typing now, whoever typed it once.
        assert_eq!(TurnStart::of_chat(Resumed, false, true), TurnStart::Resumed);
        assert_eq!(TurnStart::of_chat(Resumed, true, true), TurnStart::Resumed);
        let event = TurnOrigin::LingsEvent;
        assert_eq!(TurnStart::of_chat(event, false, true), TurnStart::LingsEvent);
    }

    #[test]
    fn a_turn_told_is_hers_only_to_her() {
        assert_eq!(TurnStart::told("ling", Origin::TaskEnd), TurnStart::Engine);
        assert_eq!(TurnStart::told("ling", Origin::Person), TurnStart::Engine);
        assert_eq!(
            TurnStart::told("yinyue", Origin::TaskEnd),
            TurnStart::Hers(Origin::TaskEnd)
        );
        // A delegated run in her session is not her person's words.
        assert_eq!(TurnStart::told("yinyue", Origin::Person), TurnStart::Engine);
    }

    /// What a turn holds of the words heard follows its start: a spoken turn
    /// keeps them (an empty line when none came), every other start none.
    #[test]
    fn the_words_heard_are_a_spoken_turns_and_no_other_starts() {
        let words = || TurnSettings {
            heard: Some("Allow".into()),
            ..Default::default()
        };
        assert_eq!(
            TurnStart::Aloud.settings(words()).heard.as_deref(),
            Some("Allow")
        );
        assert_eq!(
            TurnStart::Aloud
                .settings(TurnSettings::default())
                .heard
                .as_deref(),
            Some(""),
            "fail closed"
        );
        for start in [
            TurnStart::OwnerHere,
            TurnStart::Person,
            TurnStart::LiveVoice,
            TurnStart::Relayed,
            TurnStart::Resumed,
            TurnStart::Engine,
            TurnStart::LingsEvent,
            TurnStart::BesideTheTalk,
            TurnStart::Hers(Origin::Glance),
            TurnStart::resent_at_her_door(Origin::Person),
        ] {
            assert_eq!(start.settings(words()).heard, None, "{start:?}");
        }
    }

    /// Her avatar's door: spoken words are `Aloud`, typed ones `Person`, and
    /// only a spoken one is asked aloud — a person's words in both.
    #[test]
    fn her_avatar_hears_a_spoken_line_as_asked_aloud_and_a_typed_one_not() {
        assert_eq!(TurnStart::at_her_avatar(true), TurnStart::Aloud);
        assert_eq!(TurnStart::at_her_avatar(false), TurnStart::Person);
        assert!(TurnStart::at_her_avatar(true).asked_aloud());
        assert!(!TurnStart::at_her_avatar(false).asked_aloud());
        for start in [
            TurnStart::at_her_avatar(true),
            TurnStart::at_her_avatar(false),
        ] {
            assert!(start.person_spoke());
            assert_eq!(start.origin(), Origin::Person);
        }
        // Said again from a restart's plan, no one speaks now.
        assert!(!TurnStart::resent_at_her_door(Origin::Person).asked_aloud());
    }

    #[test]
    fn her_kinds_are_hers_and_a_persons_is_the_answer_path() {
        assert_eq!(
            TurnStart::at_her_door(Origin::Person).origin(),
            Origin::Person
        );
        assert_eq!(
            TurnStart::at_her_door(Origin::Glance),
            TurnStart::Hers(Origin::Glance)
        );
        assert_eq!(
            TurnStart::resent_at_her_door(Origin::Asked),
            TurnStart::Hers(Origin::Asked)
        );
    }
}

#[cfg(test)]
mod structure_lock {
    use crate::server::lock_scan::production_code;

    /// Files (with a count each) whose production code holds `needle`.
    fn found(needle: &str) -> Vec<(String, usize)> {
        let mut out: Vec<(String, usize)> = production_code(&["src", "crates/linggen-engine/src"])
            .into_iter()
            // A test file is a module its parent marks as one.
            .filter(|(rel, _)| !rel.ends_with("tests.rs"))
            // A whole word's start: `Origin::Person` is not `TurnOrigin::Person`.
            .map(|(rel, code)| {
                let n = code
                    .match_indices(needle)
                    .filter(|(at, _)| {
                        !code[..*at].ends_with(|c: char| c.is_alphanumeric() || c == '_')
                    })
                    .count();
                (rel, n)
            })
            .filter(|(_, n)| *n > 0)
            .collect();
        out.sort();
        out
    }

    fn only_here(needle: &str) {
        let here = "src/server/chat/turn_start.rs";
        let elsewhere: Vec<_> = found(needle)
            .into_iter()
            .filter(|(rel, _)| rel != here && rel.starts_with("src/"))
            .collect();
        assert!(
            elsewhere.is_empty(),
            "`{needle}` is decided in `turn_start` alone: {elsewhere:?}"
        );
    }

    /// A tripwire for the plain forms, not a proof (the exhaustive matches
    /// are the compiler's part): what a start decides is written in
    /// `turn_start.rs` and nowhere else.
    #[test]
    fn a_start_is_decided_and_projected_in_one_place() {
        // Only `of_chat` says the owner typed a turn (the owner's standing is
        // `ReadStart::OwnerTyped`, held to its one door by
        // `a_standing_for_reads_is_named_in_one_place`).
        only_here("OwnerHere");
        // Whether a person spoke is the start's, and so is whether they spoke
        // aloud: the variant is named here alone, the door asks for it by flag.
        only_here("person_spoke");
        only_here("Aloud");
        // A turn of hers is made only from an origin the constructors read.
        only_here("Hers(");
        // The standing is put on the engine by the start, at the turn core.
        let calls: Vec<_> = found("stand_for_reads(")
            .into_iter()
            .filter(|(rel, _)| rel != "src/server/chat/turn_start.rs")
            .collect();
        assert_eq!(
            calls,
            [
                ("src/server/chat/handler.rs".to_string(), 1),
                ("src/server/chat/plan_flow.rs".to_string(), 1)
            ],
        );
    }

    /// Which driver a turn has is its start's alone, put on the session by
    /// the turn core and taken off at its end. The prompt export asks for
    /// one, to show what it would be told; the entrance of no turn does. And
    /// one file opens a live turn.
    #[test]
    fn a_turns_driver_is_its_starts_and_one_file_opens_a_live_turn() {
        let want = |rel: &str, n: usize| (rel.to_string(), n);
        let outside = |needle: &str| -> Vec<(String, usize)> {
            // A side's default driver is its own fact (`Side::facts`), which
            // `driver()` here reads.
            let own = [
                "crates/linggen-engine/src/engine/session_spec/",
                "crates/linggen-engine/src/engine/side.rs",
                "src/server/chat/turn_start.rs",
            ];
            found(needle)
                .into_iter()
                .filter(|(rel, _)| !own.iter().any(|o| rel.starts_with(o)))
                .collect()
        };
        assert_eq!(outside("driven_by("), [want("src/server/chat/admin.rs", 1)]);
        for set in ["driver = ", "driver: Driver::"] {
            assert!(outside(set).is_empty(), "`{set}`: {:?}", outside(set));
        }
        assert_eq!(
            outside("TurnStart::LiveVoice"),
            [want("src/server/live_talk/turn.rs", 1)]
        );
        assert_eq!(
            outside("stand_down("),
            [want("src/server/chat/handler.rs", 1)]
        );
        // A turn beside a talk is driven as a typed one (the voice's driver
        // would give it the lean prompt, no manuals), keeps no kickoff row
        // and holds its reply. The talk's watch is the one file that starts
        // one.
        use super::TurnStart;
        use crate::engine::session_spec::Driver;
        assert_eq!(TurnStart::BesideTheTalk.driver(), Driver::Typed);
        assert!(!TurnStart::BesideTheTalk.keeps_its_kickoff());
        assert!(TurnStart::BesideTheTalk.holds_its_reply());
        assert_eq!(
            outside("TurnStart::BesideTheTalk"),
            [want("src/server/live_talk/watch.rs", 1)]
        );
        // A look's talk rides on its turn's settings (`engine::look`), set
        // there alone: it is what tells the memory door a write comes from
        // a look (`tools::memory_mcp::practice_place_refuses`).
        for set in ["look: Some(", "impl TalkAsks for"] {
            assert_eq!(
                outside(set),
                [want("src/server/live_talk/watch.rs", 1)],
                "`{set}`"
            );
        }
    }

    /// The words a person spoke reach the one place that weighs a spoken
    /// answer (`answer_prompt`'s `relay_selection`) by one road: the start
    /// keeps them (`heard`), the engine's turn settings carry them onto the
    /// tools, and nothing else names them.
    #[test]
    fn the_words_heard_reach_answer_prompt_by_one_road() {
        let mut files: Vec<String> = found("heard_aloud")
            .into_iter()
            .map(|(rel, _)| rel)
            .collect();
        files.sort();
        assert_eq!(
            files,
            [
                "crates/linggen-engine/src/engine/tools/builtin/answer_prompt.rs",
                "crates/linggen-engine/src/engine/tools/mod.rs",
                "crates/linggen-engine/src/engine/turn_place/turn.rs",
            ]
        );
        // The decision is made in `relay_selection` alone, and called once.
        let tool = found("relay_selection(");
        assert_eq!(
            tool,
            [(
                "crates/linggen-engine/src/engine/tools/builtin/answer_prompt.rs".to_string(),
                2
            )],
            "the function, and its one call"
        );
    }

    /// What a turn may read without asking is decided by one exhaustive
    /// `match` (`ReadStart::standing`, engine crate): no other production code
    /// names a standing, derives one from another, or builds a start the
    /// match does not list. A new kind of start does not compile until it
    /// says what it reads.
    #[test]
    fn a_standing_for_reads_is_named_in_one_place() {
        let home = "crates/linggen-engine/src/engine/permission/read_scope.rs";
        let outside = |needle: &str| -> Vec<(String, usize)> {
            found(needle)
                .into_iter()
                .filter(|(rel, _)| rel != home)
                .collect()
        };
        for word in [
            "LocalOwner",
            "LocalDelegate",
            "LocalTask",
            "ReadOrigin::Other",
            "ReadOrigin::{",
            ".task_child(",
            ".unattended(",
        ] {
            let named = outside(word);
            assert!(
                named.is_empty(),
                "`{word}` names a standing for reads outside `read_scope.rs`: {named:?}"
            );
        }
        // The starts, one by one: each is made at its own door and nowhere
        // else — this is the design table. (A start moved to another door, or
        // a door made to use another start, fails here.)
        let want = |rel: &str, n: usize| (rel.to_string(), n);
        let engine = "crates/linggen-engine/src/engine/";
        let table: [(&str, Vec<(String, usize)>); 5] = [
            // The owner typed it, at this Mac, in their own chat.
            (
                "ReadStart::OwnerTyped",
                vec![want("src/server/chat/turn_start.rs", 1)],
            ),
            // A host program at this Mac, through the owner's own door.
            (
                "ReadStart::HostAtThisMac",
                vec![want("src/server/mcp/mod.rs", 1)],
            ),
            // Any other start of a turn nobody typed; an instruction file the engine reads for the prompt.
            (
                "ReadStart::Unattended(",
                vec![
                    want(&format!("{engine}permission/model.rs"), 1),
                    want("src/server/chat/turn_start.rs", 1),
                ],
            ),
            // A Task child, a Task tool call's and a batch of delegations' alike.
            (
                "ReadStart::TaskChild(",
                vec![want(&format!("{engine}tool_exec.rs"), 1)],
            ),
            // Not this Mac's door; a mission or a skill's page (`read_origin()`);
            // a check that names no turn (`check_permission_for`, no caller outside tests).
            (
                "ReadStart::NoStanding",
                vec![
                    want(&format!("{engine}permission/model.rs"), 1),
                    want(&format!("{engine}tool_exec.rs"), 1),
                    want("src/server/mcp/mod.rs", 1),
                ],
            ),
        ];
        for (start, sites) in table {
            assert_eq!(
                outside(start),
                sites,
                "`{start}` is made at its own doors only"
            );
        }
        // A session no start has been put on yet stands as no one: the
        // default, which is `NoStanding`, held in these places only.
        assert_eq!(
            outside("read_origin: Default::default()"),
            [want(&format!("{engine}session_spec/mod.rs"), 2)]
        );
        assert_eq!(
            outside("parent_read_origin: Default::default()"),
            [want(&format!("{engine}tools/mod.rs"), 1)],
        );
        // Where a standing is put on an engine or a child: it is only passed.
        assert_eq!(
            outside("read_origin ="),
            [
                want("crates/linggen-engine/src/engine/tools/delegation.rs", 1), // the child's, as given
                want("src/server/chat/turn_start.rs", 1), // `stand_for_reads`
                want("src/server/mcp_agent.rs", 1),       // the door's, as given
            ],
        );
    }

    /// A turn that can read gets its standing from its start, afresh: never
    /// what the turn before it left. Every file that builds a turn's context
    /// puts the standing on the engine (the turn core does) — but the light
    /// reply, which has no tools and reads nothing.
    #[test]
    fn a_turn_that_can_read_stands_for_reads_from_its_own_start() {
        const READS_NOTHING: &[&str] = &["src/server/chat/light.rs"];
        for (rel, code) in production_code(&["src"]) {
            let builds = code
                .replace("struct ChatRunCtx {", "")
                .replace("impl ChatRunCtx {", "")
                .contains("ChatRunCtx {");
            if !builds || rel.ends_with("tests.rs") || READS_NOTHING.contains(&rel.as_str()) {
                continue;
            }
            assert!(
                code.contains("stand_for_reads(") || code.contains("run_session_turn("),
                "{rel} builds a turn's context and never stands it for reads: it would read as the turn before it did"
            );
        }
    }

    /// Which guardrail an unprompted wake answers to is read from
    /// `unprompted_source` — before the turn and after it alike — never named
    /// beside a check. (A `Source` named to write its log word is no check.)
    #[test]
    fn a_guardrail_is_chosen_by_one_mapping_only() {
        for (rel, code) in production_code(&["src"]) {
            let own = [
                "src/server/resident/guard.rs",
                "src/server/resident/triggers.rs",
            ];
            if rel.ends_with("tests.rs") || own.contains(&rel.as_str()) {
                continue;
            }
            for line in code.lines().filter(|l| l.contains("Source::")) {
                let checks = ["held_now(", "pass_guards(", ".check("]
                    .iter()
                    .any(|c| line.contains(c));
                assert!(
                    !checks,
                    "{rel}: `{}` picks a guardrail by hand",
                    line.trim()
                );
            }
        }
    }

    /// `Origin::Person` has been the default for "not hers". Each use is
    /// looked at, then listed: a new one fails here.
    #[test]
    fn origin_person_is_never_a_new_default() {
        let want = |rel: &str, n: usize| (rel.to_string(), n);
        let used: Vec<_> = found("Origin::Person")
            .into_iter()
            .filter(|(rel, _)| rel != "src/server/chat/turn_start.rs")
            .collect();
        assert_eq!(
            used,
            [
                want("src/server/mcp_agent.rs", 1), // a delegated run told into a session
                want("src/server/resident/triggers.rs", 1), // `unprompted_source`: not unprompted
                want("src/server/resident/turn.rs", 1), // the sender string
                want("src/server/restart.rs", 1),   // a plan from before origins were kept
            ],
        );
    }
}
