//! Which session policy a turn runs under: the one place that decides what
//! every turn that is not the owner's is held to — a room guest by the
//! room's config, any other person by their own settings
//! (`server::people`), the owner by nothing. Every turn asks
//! [`turn_policy`] (lock:
//! `structure_lock_tests::which_turn_gets_the_owner_policy_is_decided_in_one_place`).
//!
//! A household turn uses the same decision at both doors (`person_turn`):
//! the current settings, no more than any level stamped on the request.

use crate::engine::permission::PermissionMode;
use crate::engine::session_policy::{
    AuthorityCheck, ConsumerCeiling, LiveAuthority, SessionPolicy,
};
use crate::engine::session_spec::Approval;
use crate::engine::AgentEngine;
use crate::server::people::{self, People, Refusal};
use crate::server::person::Person;
use crate::server::ServerState;
use std::sync::Arc;

/// Who stands behind a turn, as far as its policy goes.
#[derive(Debug, Clone, Copy)]
pub(crate) enum TurnBy<'a> {
    /// A person as resolved by the typed or task-end door, with one reading
    /// of the household's settings and the names of the installed apps.
    Person {
        person: &'a Person,
        people: &'a People,
        installed: &'a [String],
    },
    Consumer,
    /// A typed turn from the owner, including their own paired devices.
    Owner,
    /// A turn nobody typed — a task end, a delivered message, her turn told
    /// there, a plan run, a light reply — judged by whose session it runs in
    /// ([`session_turn`]): never the owner's policy in another person's.
    InSession(&'a SessionTurn),
    /// The prompt export: what the owner's turn at the page's place sends.
    Export,
}

/// The policy a turn of `by` runs under.
pub(crate) fn turn_policy(by: TurnBy<'_>) -> SessionPolicy {
    match by {
        TurnBy::Person {
            person,
            people,
            installed,
        } if !person.is_owner() => {
            let ceiling = people.ceiling_of(person, installed);
            SessionPolicy::person(ceiling.skills, ceiling.models, person.data_account())
        }
        TurnBy::Consumer => SessionPolicy::consumer(room_ceiling()),
        TurnBy::InSession(SessionTurn::Persons(turn)) => turn.policy.clone(),
        TurnBy::Person { .. }
        | TurnBy::Owner
        | TurnBy::InSession(SessionTurn::Owners)
        | TurnBy::Export => SessionPolicy::owner(),
    }
}

/// The mode the owner's turn starts in when its page or device names none:
/// `agent.default_approval_mode` (Claude Code's `defaultMode`; Auto when
/// unset, never Full Access). The one place that reads it — the owner's own
/// chat at this Mac (`handler`) and the owner's paired devices
/// ([`device_approval_for_row`]) both ask here.
pub(crate) fn owner_default_approval(agent: &crate::config::AgentConfig) -> Approval {
    match agent.default_approval() {
        crate::config::DefaultApproval::Ask => Approval::Ask,
        crate::config::DefaultApproval::Auto => Approval::Auto,
    }
}

/// [`owner_default_approval`] as a role's mode: Full Access is never one.
fn role_mode_of(approval: Approval) -> people::RoleMode {
    match approval {
        Approval::Auto => people::RoleMode::Auto,
        Approval::Ask | Approval::Full => people::RoleMode::Ask,
    }
}

fn device_approval_for_row(
    device: &crate::state_fs::devices::PairedDevice,
    person: &Person,
    people: &People,
    requested: Option<Approval>,
    owner_default: Approval,
) -> Option<Approval> {
    use crate::server::people::RoleMode;
    let (initial, max) = if person.is_owner() {
        (role_mode_of(owner_default), RoleMode::Auto)
    } else {
        let Some(role_id) = people.role_id_of(person) else {
            return Some(Approval::Ask);
        };
        let role = people.roles().iter().find(|role| role.id == role_id)?;
        (role.default_mode, role.maximum_mode)
    };
    Some(remote_choice(
        initial,
        max,
        device.settings.get("approval_maximum"),
        requested,
    ))
}

fn revalidate_paired_device_in(
    device: Option<&crate::state_fs::devices::PairedDevice>,
    standing: &crate::server::person::Standing,
    expected: &Person,
    people: &People,
    stamped_level: Option<PermissionMode>,
    requested: Option<Approval>,
    owner_default: Approval,
) -> Result<(PermissionMode, Approval), String> {
    let device = device.ok_or_else(|| "Paired device was revoked".to_string())?;
    if standing.person() != expected {
        return Err("Paired device account changed".to_string());
    }
    let live_level = standing.level();
    let effective_level = stamped_level.map_or(live_level, |cap| cap.min(live_level));
    let approval = device_approval_for_row(device, expected, people, requested, owner_default)
        .ok_or_else(|| "Paired device role is no longer valid".to_string())?;
    Ok((effective_level, approval))
}

/// Revalidate a paired device after queueing or during an in-flight turn.
/// Fails closed if the device was revoked, switched accounts, or lost its role;
/// never elevates above `stamped_level`. `owner_default`: the owner's
/// starting mode ([`owner_default_approval`]).
pub(super) fn revalidate_paired_device(
    id: &str,
    expected: &Person,
    stamped_level: Option<PermissionMode>,
    requested: Option<Approval>,
    owner_default: Approval,
) -> Result<(PermissionMode, Approval), String> {
    let devices = crate::state_fs::devices::load_devices();
    let device = devices.iter().find(|d| d.id == id);
    let standing = crate::server::person::standing_of(id);
    let people = people::current();
    revalidate_paired_device_in(
        device,
        &standing,
        expected,
        &people,
        stamped_level,
        requested,
        owner_default,
    )
}

/// Evaluate live authority for a paired/household turn without elevating.
pub(super) async fn evaluate_live_authority(
    state: &ServerState,
    device_id: Option<&str>,
    expected_person: &Person,
    initial_level: Option<PermissionMode>,
    requested_approval: Option<Approval>,
    turn_skill: Option<&str>,
) -> Result<LiveAuthority, String> {
    let mut effective_level = initial_level;
    let mut approval_cap = None;
    if let Some(id) = device_id {
        let owner_default =
            owner_default_approval(&state.manager.get_config_snapshot().await.agent);
        let (dev_level, dev_approval) = revalidate_paired_device(
            id,
            expected_person,
            initial_level,
            requested_approval,
            owner_default,
        )?;
        effective_level = Some(dev_level);
        approval_cap = Some(dev_approval);
    }
    if !expected_person.is_owner() {
        // The same door the turn was admitted through (`person_turn`).
        let judged = person_turn(state, expected_person.clone(), effective_level)
            .await
            .map_err(|why| match why {
                Refusal::NoModel => "No shared model available".to_string(),
                Refusal::OverLimit => "Daily token limit reached".to_string(),
            })?;
        if let Some(skill) = turn_skill {
            if !judged.policy.is_skill_allowed(skill) {
                return Err(format!("App '{skill}' is no longer allowed"));
            }
        }
        return Ok(LiveAuthority {
            ceiling: Some(judged.level).filter(|l| *l < PermissionMode::Admin),
            policy: Some(judged.policy),
            approval: approval_cap,
        });
    }
    Ok(LiveAuthority {
        ceiling: effective_level.filter(|l| *l < PermissionMode::Admin),
        policy: None,
        approval: approval_cap,
    })
}

/// Build the engine-side live authority callback for a paired or household turn.
pub(super) fn live_authority_check(
    state: Arc<ServerState>,
    device_id: Option<String>,
    expected_person: Person,
    initial_level: Option<PermissionMode>,
    requested_approval: Option<Approval>,
    turn_skill: Option<String>,
) -> AuthorityCheck {
    Arc::new(move || {
        let state = Arc::clone(&state);
        let device_id = device_id.clone();
        let expected_person = expected_person.clone();
        let turn_skill = turn_skill.clone();
        Box::pin(async move {
            evaluate_live_authority(
                &state,
                device_id.as_deref(),
                &expected_person,
                initial_level,
                requested_approval,
                turn_skill.as_deref(),
            )
            .await
        })
    })
}

fn remote_choice(
    initial: people::RoleMode,
    max: people::RoleMode,
    device_limit: Option<&serde_json::Value>,
    requested: Option<crate::engine::session_spec::Approval>,
) -> crate::engine::session_spec::Approval {
    use crate::engine::session_spec::Approval;
    use crate::server::people::RoleMode;
    let cap = match device_limit {
        None => RoleMode::Auto,
        Some(value) if value == "auto" => RoleMode::Auto,
        _ => RoleMode::Ask,
    };
    let choice = match requested {
        Some(Approval::Ask) => RoleMode::Ask,
        Some(Approval::Auto) => RoleMode::Auto,
        _ => initial,
    };
    match choice.min(max).min(cap) {
        RoleMode::Ask => Approval::Ask,
        RoleMode::Auto => Approval::Auto,
    }
}

#[test]
fn remote_choices_respect_both_caps_and_never_restore_local_full() {
    use crate::engine::session_spec::Approval as A;
    use crate::server::people::RoleMode::{Ask, Auto};
    let ask = serde_json::json!("ask");
    let invalid = serde_json::json!("full");
    for requested in [None, Some(A::Ask), Some(A::Auto), Some(A::Full)] {
        assert_eq!(remote_choice(Auto, Auto, Some(&ask), requested), A::Ask);
        assert_eq!(remote_choice(Auto, Auto, Some(&invalid), requested), A::Ask);
        assert_eq!(remote_choice(Ask, Ask, None, requested), A::Ask);
        assert_ne!(remote_choice(Auto, Auto, None, requested), A::Full);
    }
    assert_eq!(remote_choice(Ask, Auto, None, Some(A::Auto)), A::Auto);
    assert_eq!(remote_choice(Auto, Auto, None, Some(A::Ask)), A::Ask);
    assert_eq!(remote_choice(Ask, Auto, None, Some(A::Full)), A::Ask);
}

/// A household turn admitted under its person's current settings. Its use
/// is charged to the same person that the decision was made for.
#[derive(Debug)]
pub(crate) struct PersonTurn {
    person: Person,
    pub policy: SessionPolicy,
    pub level: PermissionMode,
}

impl PersonTurn {
    /// A person's turn as a test judges one.
    #[cfg(test)]
    pub(crate) fn for_test(person: Person, policy: SessionPolicy, level: PermissionMode) -> Self {
        Self {
            person,
            policy,
            level,
        }
    }

    pub(crate) async fn count(&self, state: &ServerState, engine: &mut AgentEngine) {
        let (usage, _) = engine.take_spend();
        people::record_turn(state, &self.person, (usage.prompt + usage.output) as u64).await;
    }
}

/// Decide whether a person's turn can run, and what it runs under. A typed
/// turn cannot exceed the device's stamped level; an unattended task end
/// has no device stamp. Both read the current settings when taking the turn.
pub(crate) async fn person_turn(
    state: &ServerState,
    person: Person,
    device_level: Option<PermissionMode>,
) -> Result<PersonTurn, Refusal> {
    let installed: Vec<_> = people::installed(&state.skills)
        .await
        .into_iter()
        .map(|s| s.name)
        .collect();
    let people = people::current();
    if let Some(why) = people::turn_refusal_with(state, &person, &people).await {
        return Err(why);
    }
    let policy = turn_policy(TurnBy::Person {
        person: &person,
        people: &people,
        installed: &installed,
    });
    let level = people.level_of(&person);
    Ok(PersonTurn {
        person,
        policy,
        level: device_level.map_or(level, |stamp| stamp.min(level)),
    })
}

/// Whose session a turn nobody typed runs in, and so what it runs under
/// (`TurnBy::InSession`).
#[derive(Debug)]
pub(crate) enum SessionTurn {
    /// The owner's own session, or no stored one: this Mac's own use.
    Owners,
    /// A household person's session: judged as their typed turn is, by their
    /// current settings and at their level.
    Persons(PersonTurn),
}

/// The turn nobody typed in `session`, judged by whose session it is — the
/// one door every such turn passes (`TurnBy::InSession`). A person's session
/// gives their policy and level, or their refusal (no shared model, over
/// their limit); any other session is the owner's.
pub(crate) async fn session_turn(
    state: &ServerState,
    session: &str,
) -> Result<SessionTurn, Refusal> {
    let Some(person) = people::household_person_of_session(state, session) else {
        return Ok(SessionTurn::Owners);
    };
    person_turn(state, person, None)
        .await
        .map(SessionTurn::Persons)
}

impl SessionTurn {
    /// The person's turn, when the session is a person's.
    pub(crate) fn person(&self) -> Option<&PersonTurn> {
        match self {
            Self::Owners => None,
            Self::Persons(turn) => Some(turn),
        }
    }

    /// The ceiling the turn stands under: the person's level in theirs.
    pub(crate) fn ceiling(&self) -> Option<PermissionMode> {
        self.person().map(|turn| turn.level)
    }

    /// Type `engine`'s spec for this turn in `session`: in a person's
    /// session their policy under their level, as their typed turn is
    /// (`chat::typed_spec`); the owner's session keeps the spec it has.
    pub(crate) fn type_engine(
        &self,
        state: &Arc<ServerState>,
        session: &str,
        engine: &mut AgentEngine,
    ) {
        let Some(turn) = self.person() else {
            return;
        };
        let creator = state
            .manager
            .global_sessions
            .get_session_meta(session)
            .ok()
            .flatten()
            .map(|meta| meta.creator)
            .unwrap_or_default();
        super::typed_spec(
            state,
            session,
            engine,
            &turn.policy,
            (&creator, Some(turn.level)),
        )
        .apply(engine);
    }

    /// Count the turn's use to its person, when it is a person's.
    pub(crate) async fn count(&self, state: &ServerState, engine: &mut AgentEngine) {
        if let Some(turn) = self.person() {
            turn.count(state, engine).await;
        }
    }
}

/// An unattended or already queued turn has no HTTP reply. Keep its refusal
/// as a system row, with the same fact the typed door returns immediately.
pub(crate) async fn keep_refusal(state: &ServerState, session: &str, agent: &str, why: Refusal) {
    let status = why.status();
    let line = match why {
        Refusal::NoModel => format!("No shared model ({status})"),
        Refusal::OverLimit => format!("Daily token limit reached ({status})"),
    };
    super::helpers::persist_and_emit_with_images(
        &state.manager.global_sessions,
        &state.events_tx,
        agent,
        ("system", "user", &line),
        Some(session),
        false,
        None,
        (None, None),
        &[],
        false,
    )
    .await;
}

/// Record a post-queue access refusal (revoked device, account switch, or
/// revoked app grant) on the session so the queued turn closes cleanly.
pub(super) async fn keep_access_refusal(
    state: &ServerState,
    session: &str,
    agent: &str,
    reason: &str,
) {
    let line = format!("Access refused: {reason}");
    super::helpers::persist_and_emit_with_images(
        &state.manager.global_sessions,
        &state.events_tx,
        agent,
        ("system", "user", &line),
        Some(session),
        false,
        None,
        (None, None),
        &[],
        false,
    )
    .await;
}

/// What the owner's room config lets a consumer use, read when one asks.
fn room_ceiling() -> ConsumerCeiling {
    let room = crate::server::rtc::room_config::load_room_config();
    ConsumerCeiling {
        tools: room.allowed_tools,
        skills: room.allowed_skills,
        models: room.shared_models,
    }
}

#[cfg(test)]
mod default_mode_tests {
    use super::*;

    /// The owner's paired device starts in the owner's default mode, still Ask
    /// or Auto only; another person's starts in their role's.
    #[test]
    fn an_owners_device_starts_in_the_owners_default_mode() {
        use crate::engine::session_spec::Approval as A;
        let device = crate::state_fs::devices::PairedDevice {
            id: "dev-o".into(),
            ..Default::default()
        };
        let owner = crate::server::person::owner();
        let people = People::default();
        for (default, want) in [(A::Auto, A::Auto), (A::Ask, A::Ask), (A::Full, A::Ask)] {
            assert_eq!(
                device_approval_for_row(&device, &owner, &people, None, default),
                Some(want)
            );
        }
        assert_eq!(
            device_approval_for_row(&device, &owner, &people, Some(A::Full), A::Auto),
            Some(A::Auto)
        );
        let mut agent: crate::config::AgentConfig = toml::from_str("max_iters = 5").unwrap();
        assert_eq!(owner_default_approval(&agent), A::Auto);
        agent.default_approval_mode = Some(crate::config::DefaultApproval::Ask);
        assert_eq!(owner_default_approval(&agent), A::Ask);
    }

    /// The owner's default mode is read in one place: only
    /// `owner_default_approval` reads the setting, and only the chat's admission,
    /// the live recheck (here) and the page's state call it.
    #[test]
    fn the_default_mode_is_read_here_alone() {
        let code = crate::server::lock_scan::production_code(&["src", "crates/linggen-engine/src"]);
        let readers = |needle: &str| -> Vec<String> {
            let mut found: Vec<String> = code
                .iter()
                .filter(|(_, c)| {
                    c.lines()
                        .filter(|l| !l.trim_start().starts_with("//"))
                        .any(|l| l.contains(needle))
                })
                .map(|(f, _)| f.clone())
                .collect();
            found.sort();
            found
        };
        assert_eq!(
            readers(".default_approval()"),
            ["src/server/chat/policy.rs"]
        );
        assert_eq!(
            readers("agent.default_approval_mode"),
            Vec::<String>::new(),
            "the setting is read through AgentConfig::default_approval"
        );
        assert_eq!(
            readers("owner_default_approval("),
            [
                "src/server/chat/handler.rs",
                "src/server/chat/policy.rs",
                "src/server/rtc/page_state.rs"
            ]
        );
    }
}

#[cfg(test)]
mod tests {
    use super::{turn_policy, TurnBy};
    use crate::engine::session_policy::SessionPolicy;
    use crate::server::people::People;

    fn policy_for(id: Option<&str>, people: &People) -> SessionPolicy {
        turn_policy(TurnBy::Person {
            person: &crate::server::person::asking(id),
            people,
            installed: &installed(),
        })
    }

    /// Three apps that keep their data per account, and one that is the
    /// Mac's home account's alone.
    fn installed() -> Vec<String> {
        for app in ["pa-music", "pa-cfo", "pa-game"] {
            crate::account::data::declare_for_test(app);
        }
        vec![
            "pa-music".into(),
            "pa-cfo".into(),
            "pa-game".into(),
            "home-only".into(),
        ]
    }

    fn household() -> People {
        let mut people = People::default();
        let person = crate::server::person::asking(Some("u-friend"));
        let set = |v: serde_json::Value| v.as_object().cloned().unwrap();
        people
            .set(&person, &set(serde_json::json!({"apps": ["pa-music", "pa-game", "home-only"], "models": ["deepseek-flash"]})))
            .unwrap();
        people.keep_for_owner(vec!["pa-game".into()]);
        people
    }

    /// A turn nobody typed in the owner's session, the export, and a request
    /// typed as the owner's, or by the owner's own phone, are the owner's.
    #[test]
    fn the_owners_session_the_export_and_the_owner_run_under_the_owners_policy() {
        let owners = super::SessionTurn::Owners;
        for by in [TurnBy::InSession(&owners), TurnBy::Export, TurnBy::Owner] {
            assert_eq!(turn_policy(by), SessionPolicy::owner(), "{by:?}");
        }
        let owners_phone = crate::server::person::Person::test_owner().wire();
        assert_eq!(
            policy_for(Some(&owners_phone), &household()),
            SessionPolicy::owner()
        );
    }

    /// A paired phone that is not the owner's, and a request that names no
    /// one, run under a ceiling of apps and of this Mac's models — never the
    /// owner's policy; their tools stay with their level.
    #[test]
    fn a_person_who_is_not_the_owner_is_held_to_their_own_ceiling() {
        let people = household();
        let friend = policy_for(Some("u-friend"), &people);
        // A share of a retired Linggen Cloud id also shares the model it became.
        assert_eq!(
            friend.allowed_models,
            Some(vec![
                "deepseek-flash".to_string(),
                "deepseek-v4.1-flash".to_string()
            ])
        );
        let skills = friend.allowed_skills.clone().expect("apps are held");
        assert_eq!(skills.len(), 1, "{skills:?}");
        assert!(
            skills.contains("pa-music"),
            "game is the owner's alone, cfo is not theirs, home-only keeps no data per account"
        );
        assert!(
            friend.allowed_tools.is_none() && !friend.locked,
            "tools are the level's, not the policy's"
        );
        // Guest has only the preset's model (Linggen Cloud's, since the presets start there) and none of the
        // installed fixture apps.
        let stranger = policy_for(Some("u-stranger"), &people);
        assert_eq!(
            stranger.allowed_models,
            Some(vec![
                crate::provider::models::LINGGEN_CLOUD_MODEL_ID.to_string()
            ])
        );
        assert_eq!(stranger.allowed_skills.map(|s| s.len()), Some(0));
        // A request that names no one is no one: the defaults, not the owner, and no model at all.
        assert_eq!(policy_for(None, &people).allowed_models, Some(vec![]));
    }

    /// A room's consumer is under the room's ceiling, its own kind of
    /// policy (locked, the consumer's prompt), as before.
    #[test]
    fn a_room_consumer_is_under_the_rooms_ceiling() {
        let room = turn_policy(TurnBy::Consumer);
        assert!(room.locked);
        assert!(
            room.allowed_tools.is_some()
                && room.allowed_skills.is_some()
                && room.allowed_models.is_some()
        );
    }

    #[test]
    fn revalidate_paired_device_fails_closed_on_revoke_or_switch_and_never_elevates() {
        use super::revalidate_paired_device_in;
        use crate::engine::permission::PermissionMode::{Chat, Edit, Read};
        use crate::engine::session_spec::Approval;
        use crate::state_fs::devices::{DeviceKind, PairedDevice};

        let mut people = People::default();
        let standing_edit = crate::server::person::for_test("u-acct-a", Edit);
        let standing_chat = crate::server::person::for_test("u-acct-a", Chat);
        let standing_b = crate::server::person::for_test("u-acct-b", Edit);
        let person_a = standing_edit.person().clone();
        let device = PairedDevice {
            id: "dev-a".into(),
            kind: Some(DeviceKind::Phone),
            verified_account: Some("u-acct-a".into()),
            contract: Some(2),
            ..Default::default()
        };

        // Revoked device fails closed.
        assert!(revalidate_paired_device_in(
            None,
            &standing_edit,
            &person_a,
            &people,
            Some(Edit),
            Some(Approval::Auto),
            Approval::Auto,
        )
        .is_err());

        // Account switch fails closed.
        assert!(revalidate_paired_device_in(
            Some(&device),
            &standing_b,
            &person_a,
            &people,
            Some(Edit),
            Some(Approval::Auto),
            Approval::Auto,
        )
        .is_err());

        // Role/device downgrade lowers effective level from stamped Edit -> Chat.
        let (lvl, appr) = revalidate_paired_device_in(
            Some(&device),
            &standing_chat,
            &person_a,
            &people,
            Some(Edit),
            Some(Approval::Auto),
            Approval::Auto,
        )
        .unwrap();
        assert_eq!(lvl, Chat);
        assert_eq!(appr, Approval::Ask);

        // Upgrade after queueing NEVER elevates above stamped Read.
        let (lvl, _) = revalidate_paired_device_in(
            Some(&device),
            &standing_edit,
            &person_a,
            &people,
            Some(Read),
            None,
            Approval::Auto,
        )
        .unwrap();
        assert_eq!(lvl, Read);

        // Device approval_maximum downgrade caps Auto -> Ask even when role allows Auto.
        let mut dev_ask = device.clone();
        dev_ask
            .settings
            .insert("approval_maximum".into(), serde_json::json!("ask"));
        let _ = people.set(
            &person_a,
            serde_json::json!({"level": "edit"}).as_object().unwrap(),
        );
        let (_, appr) = revalidate_paired_device_in(
            Some(&dev_ask),
            &standing_edit,
            &person_a,
            &people,
            Some(Edit),
            Some(Approval::Auto),
            Approval::Auto,
        )
        .unwrap();
        assert_eq!(appr, Approval::Ask);
    }
}
