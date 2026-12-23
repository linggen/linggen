//! Whose hands a run's session is in (`doc/session.md` § A run's session, once
//! a person types there). A mission or an `agent_run` caller starts a session
//! and works in it with its own agent and a narrow set of tools. A line a
//! person types there is Ling's, in that same session: the session passes into
//! the person's hands, and everything a turn is made of follows from its record
//! as it does for any chat of theirs — the preset ([`super::preset_of`]), who
//! answers (its members, Ling first), her tools and her memory.
//!
//! This file alone says when, and what changes on the record. Lock:
//! `lock_tests::whose_hands_a_session_is_in_is_decided_once`.

use super::preset::{preset_of, Preset};
use crate::agent_ids::LEAD_AGENT_ID;
use crate::state_fs::sessions::{SessionMember, SessionMeta};

/// The session param that says a person holds the session; its value is the
/// run's own agent, which a caller's follow-up goes back to. An engine that
/// does not know the param reads the session as it always did.
const HELD_PARAM: &str = "typed_over_run_of";

/// Whether the run of a session goes on: a turn, its background work, or a
/// turn waiting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Run {
    Going,
    Over,
}

/// Whether a run's session is in the person's hands.
pub fn is_held(meta: &SessionMeta) -> bool {
    meta.params.contains_key(HELD_PARAM)
}

/// Whether a line a person types in `meta`'s session now takes the session
/// over. A mission's: always — while it runs the line waits for its end. A
/// delegated run's: once the run is over; a line typed into one that is going
/// is part of the run, as its caller left it. Any other session is not a
/// run's: it stands as it is, an app's with its place and its declared cast.
pub fn typing_takes_over(meta: &SessionMeta, run: Run) -> bool {
    match preset_of(meta) {
        Preset::Mission => true,
        Preset::Delegate => run == Run::Over,
        Preset::Chat
        | Preset::App
        | Preset::Daily
        | Preset::Companion
        | Preset::Handoff
        | Preset::OneOff
        | Preset::OldClaude => false,
    }
}

/// Put a run's session in the person's hands: Ling first at its table (the
/// run's agent stays, with the model it had), the run's agent kept by name.
pub fn take(meta: &mut SessionMeta) {
    let run_agent = run_agent(meta);
    let ling = match meta.agents.iter().position(|m| m.id == LEAD_AGENT_ID) {
        Some(at) => meta.agents.remove(at),
        None => SessionMember::new(LEAD_AGENT_ID),
    };
    meta.agents.insert(0, ling);
    meta.params.insert(HELD_PARAM.into(), run_agent);
    // A mission's own turns are told by this word (a restart leaves them to
    // the mission's catch-up); a person's are not. A caller's word stays: it
    // says who made the session, which the lists show.
    if meta.creator == "mission" {
        meta.creator = "user".into();
    }
}

/// Give a delegated run's session back to its caller, who goes on with it:
/// the run's agent leads again. False when no person held it.
pub fn give_back(meta: &mut SessionMeta) -> bool {
    if meta.creator != "external" {
        return false;
    }
    let Some(run_agent) = meta.params.remove(HELD_PARAM) else {
        return false;
    };
    if let Some(at) = meta.agents.iter().position(|m| m.id == run_agent) {
        let member = meta.agents.remove(at);
        meta.agents.insert(0, member);
    }
    true
}

/// The agent a run's session was made for, whoever holds it now.
pub fn run_agent(meta: &SessionMeta) -> String {
    let first = || meta.agents.first().map(|m| m.id.clone());
    let kept = meta.params.get(HELD_PARAM).cloned();
    kept.or_else(first)
        .unwrap_or_else(|| LEAD_AGENT_ID.to_string())
}

/// Whose session it is to a turn: who made it, or the person who holds it.
pub fn owner_word(meta: &SessionMeta) -> &str {
    match is_held(meta) {
        true => "user",
        false => &meta.creator,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(creator: &str, mission: Option<&str>, agent: &str) -> SessionMeta {
        SessionMeta {
            id: "sess-1-a".into(),
            creator: creator.into(),
            mission_id: mission.map(Into::into),
            agents: vec![SessionMember {
                id: agent.into(),
                model: Some("run-model".into()),
            }],
            ..Default::default()
        }
    }

    fn ids(meta: &SessionMeta) -> Vec<&str> {
        meta.agents.iter().map(|m| m.id.as_str()).collect()
    }

    /// A mission's session, as its run left it or as an older engine marked it
    /// the person's: a chat of theirs once they type, Ling answering.
    #[test]
    fn a_missions_session_becomes_the_persons_chat() {
        for creator in ["mission", "user"] {
            let mut meta = session(creator, Some("dream"), "memory");
            assert_eq!(preset_of(&meta), Preset::Mission);
            for run in [Run::Going, Run::Over] {
                assert!(typing_takes_over(&meta, run), "{creator} {run:?}");
            }
            take(&mut meta);
            assert_eq!(preset_of(&meta), Preset::Chat);
            assert_eq!(ids(&meta), ["ling", "memory"]);
            assert_eq!(meta.agents[1].model.as_deref(), Some("run-model"));
            assert_eq!(meta.agents[0].model, None, "Ling runs on her own model");
            assert_eq!((owner_word(&meta), meta.creator.as_str()), ("user", "user"));
            assert_eq!(
                meta.mission_id.as_deref(),
                Some("dream"),
                "still listed as the mission's"
            );
            assert!(!typing_takes_over(&meta, Run::Over), "once");
            assert!(!give_back(&mut meta), "a mission's run never goes on in it");
        }
    }

    /// A delegated run's: only once it is over, and its caller's again when
    /// it goes on, with the run's agent first.
    #[test]
    fn a_delegated_runs_session_is_the_persons_until_its_caller_goes_on() {
        for agent in ["ling", "coder"] {
            let mut meta = session("external", None, agent);
            let was = meta.clone();
            assert!(
                !typing_takes_over(&meta, Run::Going),
                "a run is not broken into"
            );
            assert!(typing_takes_over(&meta, Run::Over));
            take(&mut meta);
            assert_eq!(preset_of(&meta), Preset::Chat);
            assert_eq!(meta.agents[0].id, "ling");
            assert_eq!(
                (owner_word(&meta), meta.creator.as_str()),
                ("user", "external")
            );
            assert_eq!(run_agent(&meta), agent);
            assert!(give_back(&mut meta));
            assert_eq!(preset_of(&meta), Preset::Delegate);
            assert_eq!(meta.agents[0], was.agents[0]);
            assert_eq!(meta.params, was.params);
            assert!(!give_back(&mut meta), "once");
        }
    }

    /// Any other session stands as it is, whoever types there.
    #[test]
    fn no_other_session_changes_hands() {
        let chat = session("user", None, "ling");
        let mut app = session("skill", None, "ling");
        app.skill = Some("dice".into());
        let mut npc = app.clone();
        npc.withheld_tools = vec!["Bash".into()];
        for meta in [chat, app, npc] {
            assert!(
                !typing_takes_over(&meta, Run::Over),
                "{:?}",
                preset_of(&meta)
            );
        }
    }
}
