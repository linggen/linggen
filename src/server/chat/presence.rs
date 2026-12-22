//! Whether an agent is there at all in a skill's sessions.
//!
//! A skill may keep an agent away until its own state says otherwise
//! (`place.<agent>.absent_until` — `doc/skill-spec.md` § Place). While the
//! agent is absent, nothing runs for it in that skill's sessions: a message
//! to it is refused before any model call and no app moment reaches it. The
//! engine names no app and no agent — it reads what the skill declares.
//!
//! Outside a skill that gates the agent, the agent is there when it is there
//! at all (`engine::agent::met`): one that appears only once met is absent
//! from every other session until it has been. A skill's own gate stays
//! authoritative at its own table — but no gate seats an agent that is away
//! because no account is signed in (`Standing::SignedOut`).
//!
//! A gate's state is an account's own data (`doc/product-spec.md` design
//! principle 9): it is read as the person the session or turn is for
//! reaches the app (`Person::reach_app`); one who does not reach it finds
//! the agent away.

use crate::account::data::AppReach;
use crate::engine::agent::met::Standing;
use crate::engine::agent::AgentManager;
use crate::engine::skill::params::SessionParams;
use crate::engine::skill::Skill;
use crate::engine::turn_place::TurnPlace;
use crate::server::person::Person;

/// The skill a place stands in, when it has one that resolves.
async fn place_skill(manager: &AgentManager, place: &TurnPlace) -> Option<Skill> {
    manager.skills.get_skill(place.skill.as_deref()?).await
}

/// Whether `agent` is absent from `skill` right now: the skill's own gate
/// when it has one (`Skill::keeps_away_in`, read through the session's
/// bound values, in the app's data as `reach` reaches it), else whether the
/// agent is there at all (`standing`). Signed out, it is absent from all.
fn absent_from(
    skill: &Skill,
    params: &SessionParams,
    agent: &str,
    standing: Standing,
    reach: Option<&AppReach>,
) -> bool {
    match &skill.place {
        _ if standing == Standing::SignedOut => true,
        Some(places) if places.is_gated(agent) => skill.keeps_away_in(agent, params, reach),
        _ => standing != Standing::Here,
    }
}

/// Whether `agent` is absent from the skill bound to `session_id` — or, for
/// a session with no skill, from the machine. A moment naming a session
/// comes from no page: the session's own place, read as the person the
/// session is kept for.
pub(crate) async fn absent_in_session(
    manager: &AgentManager,
    session_id: &str,
    agent: &str,
) -> bool {
    let meta = manager
        .global_sessions
        .get_session_meta(session_id)
        .ok()
        .flatten();
    let place = TurnPlace::of_session(meta.as_ref());
    let whose = Person::from_wire(meta.as_ref().and_then(|m| m.user_id.as_deref()));
    absent_at(manager, Some(&place), agent, &whose).await
}

/// Whether `agent` is absent from the app a turn's `place` stands in, read
/// through the place's bound values as `whose` reaches the app — or, at
/// home or with no place yet, from the machine.
pub(crate) async fn absent_at(
    manager: &AgentManager,
    place: Option<&TurnPlace>,
    agent: &str,
    whose: &Person,
) -> bool {
    let standing = manager.agent_standing_now(agent).await;
    let Some(place) = place else {
        return standing != Standing::Here;
    };
    match place_skill(manager, place).await {
        Some(skill) => {
            let reach = whose.reach_app(&skill.name);
            absent_from(&skill, &place.params, agent, standing, reach.as_ref())
        }
        None => standing != Standing::Here,
    }
}

/// Whether `agent` is absent from the skill named `skill_name` — or, for a
/// name that is no skill, from the machine — as this Mac's own use reaches
/// the app.
pub(crate) async fn absent_in_skill(manager: &AgentManager, skill_name: &str, agent: &str) -> bool {
    let standing = manager.agent_standing_now(agent).await;
    match manager.skills.get_skill(skill_name).await {
        Some(skill) => {
            let reach = crate::server::person::owner().reach_app(&skill.name);
            absent_from(
                &skill,
                &SessionParams::new(),
                agent,
                standing,
                reach.as_ref(),
            )
        }
        None => standing != Standing::Here,
    }
}

#[cfg(test)]
mod tests {
    use crate::account::data::{AppReach, AppRoot, DataAccount};
    use crate::engine::agent::met::Standing;
    use crate::engine::skill::params::SessionParams;
    use crate::engine::skill::SkillSource;

    /// [`super::absent_from`] as the home account reaches the skill.
    fn absent_from(
        skill: &crate::engine::skill::Skill,
        params: &SessionParams,
        agent: &str,
        here: bool,
    ) -> bool {
        let home = AppReach::for_test(&skill.name);
        let standing = if here {
            Standing::Here
        } else {
            Standing::Unmet
        };
        super::absent_from(skill, params, agent, standing, Some(&home))
    }

    fn none() -> SessionParams {
        SessionParams::new()
    }

    fn skill(extra: &str, dir: Option<&std::path::Path>) -> crate::engine::skill::Skill {
        let text = format!("---\nname: zz\ndescription: d\n{extra}---\nBody.");
        let mut skill =
            crate::extensions::skills::parse_skill_text(&text, SkillSource::Global).unwrap();
        skill.skill_dir = dir.map(|d| d.to_path_buf());
        skill
    }

    /// Kept away until the skill's own state says she's there; everyone
    /// else, and every skill that declares nothing, is always there.
    #[test]
    fn an_agent_is_absent_until_the_skills_state_says_otherwise() {
        let dir = tempfile::tempdir().unwrap();
        let gated =
            "place:\n  yinyue:\n    absent_until: {file: state.json, path: companion.joined}\n";
        let s = skill(gated, Some(dir.path()));
        assert!(absent_from(&s, &none(), "yinyue", true));
        assert!(!absent_from(&s, &none(), "ling", true));

        std::fs::write(
            dir.path().join("state.json"),
            r#"{"companion":{"joined":"2026-09-18"}}"#,
        )
        .unwrap();
        assert!(!absent_from(&s, &none(), "yinyue", true));

        assert!(
            absent_from(&skill(gated, None), &none(), "yinyue", true),
            "unreadable: away"
        );
        assert!(!absent_from(
            &skill("", Some(dir.path())),
            &none(),
            "yinyue",
            true
        ));
    }

    /// The skill's own gate is authoritative at its table, whether or not the
    /// agent is there elsewhere; a skill with no gate for her follows the
    /// machine — she isn't at its table before she is met.
    #[test]
    fn a_skill_with_its_own_gate_decides_and_one_without_follows_the_machine() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("state.json"),
            r#"{"companion":{"joined":"2026-09-18"}}"#,
        )
        .unwrap();
        let gated =
            "place:\n  yinyue:\n    absent_until: {file: state.json, path: companion.joined}\n";
        let own = skill(gated, Some(dir.path()));
        assert!(
            !absent_from(&own, &none(), "yinyue", false),
            "its gate says she is there"
        );
        let home = AppReach::for_test(&own.name);
        assert!(
            super::absent_from(&own, &none(), "yinyue", Standing::SignedOut, Some(&home)),
            "no account signed in: no gate brings her back"
        );

        let open = skill("members: [ling, yinyue]\n", Some(dir.path()));
        assert!(
            absent_from(&open, &none(), "yinyue", false),
            "not met: not at its table"
        );
        assert!(!absent_from(&open, &none(), "yinyue", true));
        assert!(!absent_from(&open, &none(), "ling", true));
    }

    /// A session bound to a save reads her gate from that save's own state;
    /// the main save, and every unbound session, are untouched by it.
    #[test]
    fn a_session_bound_to_a_save_reads_that_saves_state() {
        let dir = tempfile::tempdir().unwrap();
        let gated = "session-params:\n  save: {pattern: \"[a-z0-9-]{1,32}\"}\nplace:\n  yinyue:\n    absent_until: {file: data/state.json, session_file: \"data/saves/{{session.save}}/state.json\", path: companion.awake}\n";
        let s = skill(gated, Some(dir.path()));
        let save = |name: &str| SessionParams::from([("save".to_string(), name.to_string())]);
        let awake = r#"{"companion":{"awake":true}}"#;
        std::fs::create_dir_all(dir.path().join("data/saves/lx")).unwrap();
        std::fs::write(dir.path().join("data/state.json"), awake).unwrap();
        assert!(
            !absent_from(&s, &none(), "yinyue", true),
            "main save: awake"
        );
        assert!(
            absent_from(&s, &save("lx"), "yinyue", true),
            "scratch: no state yet"
        );

        std::fs::write(dir.path().join("data/saves/lx/state.json"), awake).unwrap();
        std::fs::write(dir.path().join("data/state.json"), "{}").unwrap();
        assert!(
            !absent_from(&s, &save("lx"), "yinyue", true),
            "scratch: awake"
        );
        assert!(absent_from(&s, &none(), "yinyue", true), "main: asleep");
        assert!(absent_from(&s, &save("other"), "yinyue", true));
    }

    /// A gate is read in the reaching account's own data: another account
    /// is not met by the home account's state, its own state lets the agent
    /// in, and a use that reaches no app finds the agent away.
    #[test]
    fn a_gate_is_read_in_the_reaching_accounts_own_data() {
        let dir = tempfile::tempdir().unwrap();
        let skill_dir = dir.path().join("skills/zz");
        let own = dir.path().join("accounts/u-b/apps/zz");
        let gated = "place:\n  yinyue:\n    absent_until: {file: data/state.json, path: companion.joined}\n";
        let s = skill(gated, Some(&skill_dir));
        let joined = r#"{"companion":{"joined":"2026-09-18"}}"#;
        std::fs::create_dir_all(skill_dir.join("data")).unwrap();
        std::fs::write(skill_dir.join("data/state.json"), joined).unwrap();
        let theirs = AppReach::for_test_as(
            "zz",
            DataAccount::Account("u-b".into()),
            AppRoot::Own(own.clone()),
        );
        assert!(!absent_from(&s, &none(), "yinyue", true), "home: met");
        assert!(
            super::absent_from(&s, &none(), "yinyue", Standing::Here, Some(&theirs)),
            "theirs: not yet"
        );
        std::fs::create_dir_all(own.join("data")).unwrap();
        std::fs::write(own.join("data/state.json"), joined).unwrap();
        assert!(
            !super::absent_from(&s, &none(), "yinyue", Standing::Here, Some(&theirs)),
            "theirs: met"
        );
        assert!(
            super::absent_from(&s, &none(), "yinyue", Standing::Here, None),
            "no reach: away"
        );
    }
}
