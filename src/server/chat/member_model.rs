//! The model a member's turn runs on: what the turn asks for, and what comes
//! of it by the one rule (`model_choice::resolve`).

use super::ChatRunCtx;
use crate::engine::agent::AgentManager;
use std::sync::Arc;

/// Where the model a turn asks for comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum TurnModel {
    /// The surface's picker — kept as the member's model once it runs.
    Request(String),
    /// The model the session keeps for the member.
    Member(String),
    /// The companion's own setting (`pet.model`).
    Pet(String),
    /// Nothing asked: the agent's own default.
    Default,
}

impl TurnModel {
    fn id(&self) -> Option<&str> {
        match self {
            TurnModel::Request(m) | TurnModel::Member(m) | TurnModel::Pet(m) => Some(m),
            TurnModel::Default => None,
        }
    }
}

/// The model `target`'s turn asks for. The request's model is the picker's,
/// which shows the member the surface answers with by default — a message
/// addressed to another member runs on that member's own model.
pub(super) fn turn_model(
    req_model: Option<&str>,
    target: &str,
    members: &[crate::state_fs::sessions::SessionMember],
    pet_model: Option<String>,
) -> TurnModel {
    let req_model = req_model.map(str::trim).filter(|m| !m.is_empty());
    if let Some(m) = req_model {
        if target == super::members::default_responder(members) {
            return TurnModel::Request(m.to_string());
        }
    }
    if let Some(m) = members
        .iter()
        .find(|m| m.id == target)
        .and_then(|m| m.model.clone())
    {
        return TurnModel::Member(m);
    }
    if super::members::is_companion(target) {
        if let Some(m) = pet_model {
            return TurnModel::Pet(m);
        }
    }
    TurnModel::Default
}

/// Set the engine's model for this turn by the one rule
/// (`model_choice::resolve`), against the agent's own default. `asker` is
/// the turn's policy's (`SessionPolicy::asker`): a room's guest runs only
/// the room's `shared_models`, a household person only the models they were
/// given. The picker's model is
/// kept as the member's once it runs — in the day's session it is for the
/// turn alone ([`turn_only`]); a kept or picked model that is replaced is
/// cleared, so the member stops asking for it.
///
/// The app's standing model occupies the frontmatter slot in `AgentManager`;
/// explicit request and session picks still win. A blocked app supplies none.
pub(super) async fn resolve_effective_model(
    engine: &mut crate::engine::AgentEngine,
    asker: crate::engine::model_choice::Asker<'_>,
    asked: &TurnModel,
    (session_id, member): (Option<&str>, &str),
    manager: &Arc<AgentManager>,
    app: Option<&str>,
) {
    use crate::engine::model_choice::{self, Rule};
    let may_switch = engine.switching(session_id).session_allows();
    let standing = super::members::app_standing_model(manager, app, member, may_switch).await;
    let choice = model_choice::resolve(
        &engine.model_manager,
        asked.id(),
        standing.as_deref().unwrap_or(&engine.default_model_id),
        Rule { asker, may_switch },
    );
    let place = format!("session '{}', {member}", session_id.unwrap_or("?"));
    engine.run_on(&choice, &place).await;
    let Some(sid) = session_id else {
        return;
    };
    if matches!(asked, TurnModel::Request(_)) && turn_only(manager, sid) {
        return;
    }
    match asked {
        TurnModel::Request(_) if choice.is_asked() => {
            let live = Some(choice.model().to_string());
            super::members::set_model(manager, sid, member, live).await;
        }
        TurnModel::Request(_) | TurnModel::Member(_) if choice.clears_pin() => {
            super::members::set_model(manager, sid, member, None).await;
        }
        _ => {}
    }
}

/// The member's own model for a turn nobody asked a model for — the kept
/// one (the picker's), else the companion's Pet one, else the agent's
/// default — by [`resolve_effective_model`], with the asker the engine's
/// policy names. What a chat turn without a picked model does; a light reply
/// and an approved plan's run do the same.
pub(super) async fn choose_members_model(
    engine: &mut crate::engine::AgentEngine,
    ctx: &ChatRunCtx,
) {
    let sid = ctx.session_id.as_deref().unwrap_or("default");
    let members = super::members::of_session(&ctx.manager, sid).await;
    let pet = ctx.manager.get_config_snapshot().await.pet;
    let asked = turn_model(
        None,
        &ctx.agent_id,
        &members,
        crate::server::resident::resolve_pet_model(&pet.model),
    );
    // A guest's session keeps to the models the room shares here too.
    let by = engine.asked_by();
    let app = ctx
        .place
        .skill
        .as_deref()
        .filter(|name| ctx.policy.is_skill_allowed(name));
    resolve_effective_model(
        engine,
        by.asker(),
        &asked,
        (Some(sid), &ctx.agent_id),
        &ctx.manager,
        app,
    )
    .await;
}

/// In the day's session (setting on) a model sent with a message is for
/// that turn alone: the member keeps one model for the day, set only by the
/// picker (`PATCH /api/sessions`), so a page opened earlier, or one that
/// pins its app's model, never moves the other pages onto its own.
fn turn_only(manager: &AgentManager, session_id: &str) -> bool {
    manager.daily_session() && crate::server::day_session::is_day(session_id)
}

#[cfg(test)]
mod tests {
    use super::{turn_model, TurnModel};
    use crate::state_fs::sessions::SessionMember;

    /// A door asks `model_choice::Switching::session_allows`: an asked model
    /// this machine lacks gives way to the standing one, and the pick is
    /// cleared, unless the SESSION's switch is off — then it is kept and the
    /// turn fails on it. The routing config's switch is the mid-call
    /// fallback's, and changes nothing here.
    #[tokio::test]
    async fn a_door_gives_way_to_the_standing_model_unless_the_sessions_switch_is_off() {
        use super::{resolve_effective_model, TurnModel};
        use crate::engine::agent::AgentManager;
        use crate::engine::model_choice::Asker;
        use crate::engine::{AgentEngine, AgentRole, EngineConfig, InterfaceMode};
        use std::sync::Arc;
        let root = tempfile::tempdir().unwrap();
        let (spec, body) = crate::extensions::agents::parse_agent_markdown(include_str!(
            "../../../agents/ling.md"
        ))
        .unwrap();
        for (config_on, session_switch, kept) in [
            (true, None, false),
            (true, Some(true), false),
            (false, None, false),
            (false, Some(true), false),
            (true, Some(false), true),
            (false, Some(false), true),
        ] {
            let session = format!("s-door-{config_on}-{session_switch:?}");
            // The routing config's switch reaches the engine as it does in
            // a turn: its settings are read as the turn starts.
            let mut config = crate::config::Config::default();
            config.routing.model_fallback = config_on;
            let (mut manager, _events) = AgentManager::new(
                config.clone(),
                None,
                Arc::new(crate::engine::test_registries::Empty),
                Arc::new(crate::engine::test_registries::Empty),
                Arc::new(crate::engine::test_registries::Empty),
                InterfaceMode::Web,
            );
            Arc::get_mut(&mut manager)
                .expect("a fresh manager")
                .global_sessions = crate::state_fs::SessionStore::leaked(
                root.path().join(format!("sessions-{session}")),
            );
            manager
                .global_sessions
                .add_session(&crate::state_fs::sessions::SessionMeta {
                    id: session.clone(),
                    model_fallback: session_switch,
                    effort: None,
                    agents: vec![crate::state_fs::sessions::SessionMember {
                        id: "ling".into(),
                        model: Some("ghost-model".into()),
                    }],
                    ..Default::default()
                })
                .unwrap();
            let models = Arc::new(crate::provider::models::ModelManager::new_with_credentials(
                vec![],
                &crate::credentials::Credentials::default(),
            ));
            let cfg =
                EngineConfig::from_app_config(&config, root.path().into(), InterfaceMode::Web);
            let mut engine =
                AgentEngine::new(cfg, models, "gpt-6-luna".into(), AgentRole::Lead).unwrap();
            engine.set_spec("ling".into(), spec.clone(), body.clone());
            engine.set_manager_context(manager.clone());
            engine.read_changes_if_any(&manager).await;
            let standing = engine.default_model_id.clone();
            resolve_effective_model(
                &mut engine,
                Asker::Owner,
                &TurnModel::Member("ghost-model".into()),
                (Some(&session), "ling"),
                &manager,
                None,
            )
            .await;
            let want = if kept {
                "ghost-model"
            } else {
                standing.as_str()
            };
            assert_eq!(
                engine.model_id, want,
                "config {config_on}, session {session_switch:?}"
            );
            let meta = manager
                .global_sessions
                .get_session_meta(&session)
                .unwrap()
                .unwrap();
            let pick = meta.member("ling").and_then(|m| m.model.as_deref());
            let want_pick = kept.then_some("ghost-model");
            assert_eq!(
                pick, want_pick,
                "the pick: config {config_on}, session {session_switch:?}"
            );
        }
    }

    /// The picker's "Default" names the model the session's turn runs on
    /// with nothing picked — the one rule, not the routing list's first
    /// entry. Here the first routing default has no key (so the turn passes
    /// over it), and an app's SKILL.md declares a model of its own: the
    /// label and the turn must agree in a plain chat and at the app.
    #[tokio::test]
    async fn the_default_label_names_the_model_the_turn_runs_on() {
        use super::{resolve_effective_model, TurnModel};
        use crate::engine::agent::AgentManager;
        use crate::engine::model_choice::Asker;
        use crate::engine::{AgentEngine, AgentRole, EngineConfig, InterfaceMode};
        use std::sync::Arc;
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("agents")).unwrap();
        let ling = "---\nname: ling\ndescription: d\ntools: []\n---\nYou are ling.\n";
        std::fs::write(root.path().join("agents/ling.md"), ling).unwrap();
        let (spec, body) = crate::extensions::agents::parse_agent_markdown(ling).unwrap();
        let model = |id: &str, key: Option<&str>| -> crate::config::ModelConfig {
            serde_json::from_value(serde_json::json!({
                "id": id, "provider": "openai", "url": "https://api.example.com/v1",
                "model": id, "api_key": key,
                // A ChatGPT sign-in this scratch home does not have: the
                // first routing default cannot run now.
                "auth_mode": if key.is_some() { "api_key" } else { "chatgpt_oauth" },
            }))
            .unwrap()
        };
        let mut config = crate::config::Config::default();
        config.models = vec![
            model("m-route", None),
            model("m-other", Some("sk-x")),
            model("m-app", Some("sk-x")),
        ];
        config.routing.default_models = vec!["m-route".into(), "m-other".into()];
        config.routing.model_fallback = true;
        let app = crate::extensions::skills::parse_skill_text(
            "---\nname: cfo\ndescription: d\nmodel: m-app\n---\nBody.",
            crate::engine::skill::SkillSource::Global,
        )
        .unwrap();
        let (mut manager, _events) = AgentManager::new(
            config.clone(),
            None,
            Arc::new(crate::engine::test_registries::Installed(vec![app])),
            Arc::new(crate::extensions::agents::AgentLoader::new()),
            Arc::new(crate::engine::test_registries::Empty),
            InterfaceMode::Web,
        );
        Arc::get_mut(&mut manager)
            .expect("a fresh manager")
            .global_sessions = crate::state_fs::SessionStore::leaked(root.path().join("sessions"));
        let models = Arc::new(crate::provider::models::ModelManager::new_with_credentials(
            vec![],
            &crate::credentials::Credentials::default(),
        ));
        for (session, skill, want) in [
            ("s-plain", None, "m-other"),
            ("s-app", Some("cfo"), "m-app"),
        ] {
            manager
                .global_sessions
                .add_session(&crate::state_fs::sessions::SessionMeta {
                    id: session.into(),
                    skill: skill.map(Into::into),
                    cwd: root.path().to_string_lossy().into_owned(),
                    ..Default::default()
                })
                .unwrap();
            let named =
                crate::server::chat::members::default_model_of(&manager, session, Asker::Owner)
                    .await
                    .map(|c| c.model().to_string());
            let cfg =
                EngineConfig::from_app_config(&config, root.path().into(), InterfaceMode::Web);
            let mut engine =
                AgentEngine::new(cfg, models.clone(), "m-route".into(), AgentRole::Lead).unwrap();
            engine.set_spec("ling".into(), spec.clone(), body.clone());
            engine.set_manager_context(manager.clone());
            engine.read_changes_if_any(&manager).await;
            resolve_effective_model(
                &mut engine,
                Asker::Owner,
                &TurnModel::Default,
                (Some(session), "ling"),
                &manager,
                skill,
            )
            .await;
            assert_eq!(engine.model_id, want, "the turn of {session}");
            assert_eq!(named.as_deref(), Some(want), "the label of {session}");
        }
    }

    /// The picker's model is the default responder's: a message to Ling
    /// in a session where he answers runs on it; one addressed to her runs
    /// on her session model, else her pet setting, never the picker's.
    #[test]
    fn each_member_runs_on_its_own_model() {
        let members = vec![
            SessionMember::new("ling"),
            SessionMember {
                id: "yinyue".into(),
                model: Some("luna".into()),
            },
        ];
        let pet = || Some("pet-model".to_string());
        assert_eq!(
            turn_model(Some("sol"), "ling", &members, pet()),
            TurnModel::Request("sol".into())
        );
        assert_eq!(
            turn_model(Some("sol"), "yinyue", &members, pet()),
            TurnModel::Member("luna".into())
        );
        let plain = vec![SessionMember::new("ling"), SessionMember::new("yinyue")];
        assert_eq!(
            turn_model(Some("sol"), "yinyue", &plain, pet()),
            TurnModel::Pet("pet-model".into())
        );
        assert_eq!(turn_model(None, "ling", &plain, pet()), TurnModel::Default);
        assert_eq!(
            turn_model(Some("  "), "yinyue", &plain, None),
            TurnModel::Default
        );
    }
}
