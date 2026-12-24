//! Session policy — single source of truth for consumer permission restrictions.
//!
//! Built once from the user type, then applied to the engine.
//! Every enforcement point reads from the same policy instead of
//! re-deriving the answer from scattered config fields.
//!
//! Three kinds of asker (the server's `chat::policy::turn_policy` picks):
//! - **Owner**: no restrictions, full prompt, full control.
//! - **Person** of the household (another paired phone): their own session,
//!   held to the apps and models the owner gave them, and to none of this
//!   Mac's host ([`host_is_theirs`]).
//! - **Consumer** (a room's guest): room_config ceiling, locked session, restricted prompt.
//!
//! Session mode (admin/edit/read/chat) is a separate axis — it controls what
//! the agent can do, but for a person or a consumer it operates within the ceiling.

use std::collections::HashSet;

use crate::account::data::{DataAccount, AppReach};

/// What the owner lets a consumer use — the daemon reads it from its room
/// config; the engine only applies it.
#[derive(Debug, Clone, Default)]
pub struct ConsumerCeiling {
    pub tools: Vec<String>,
    pub skills: Vec<String>,
    /// The models the room shares (`shared_models`).
    pub models: Vec<String>,
}

/// Encapsulates all permission decisions for a session run.
///
/// Built by the server's `turn_policy`, carried to the engine by
/// its session spec (`session_spec::SessionSpec::apply`). Skill checks use `is_skill_allowed()`. Tool checks
/// go through `EngineConfig::is_tool_allowed()` (the engine enforcement layer).
#[derive(Debug, Clone, PartialEq)]
pub struct SessionPolicy {
    /// Tools the session is allowed to use. None = unrestricted (owner).
    pub allowed_tools: Option<HashSet<String>>,
    /// Skills the session is allowed to invoke. None = unrestricted (owner).
    pub allowed_skills: Option<HashSet<String>>,
    /// Models the session may run on, as the room lists them. None =
    /// unrestricted (owner). Read through [`Self::asker`].
    pub allowed_models: Option<Vec<String>>,
    /// When true, the agent never prompts the user for permissions.
    pub locked: bool,
    /// Prompt profile — which system prompt sections to include.
    pub prompt_profile: super::prompt::profile::PromptProfile,
    /// Whose data a run under this policy carries when it reaches an app.
    pub whose: Whose,
}

/// Whose data a run carries when it reaches an app (`doc/product-spec.md`
/// design principle 9): the account [`reach_app_under`] asks
/// `account::data::app_root` about.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Whose {
    /// This Mac's own use: the account it is signed in to when an app is
    /// reached (`account::data::this_mac`) — the owner's turns, the
    /// engine's own, a room guest's on the owner's apps.
    #[default]
    ThisMac,
    /// A person of the household: their own account
    /// (`server::person::Person::data_account`).
    Account(DataAccount),
    /// A person who named no account: they reach no app.
    NoAccount,
}

/// Whether a run under `policy` reaches app `app`'s data now, and the
/// [`AppReach`] that says so (`account::data::reach_app`). `None` for policy is a
/// run no person's policy claimed (a mission, an `agent_run` delegate):
/// this Mac's own use. The one question a turn asks before it takes an app
/// up, starts it, calls one of its actions or runs one of its commands;
/// what the owner gave a person (`allowed_skills`) is asked beside it.
pub fn reach_app_under(policy: Option<&SessionPolicy>, app: &str) -> Option<AppReach> {
    let who = account_under(policy)?;
    crate::account::data::reach_app(app, &who)
}

/// The account whose data a run under `policy` carries now (`None` for
/// policy: this Mac's own use); `None` for a person who named no account.
pub fn account_under(policy: Option<&SessionPolicy>) -> Option<DataAccount> {
    match policy.map_or(&Whose::ThisMac, |p| &p.whose) {
        Whose::ThisMac => Some(crate::account::data::this_mac()),
        Whose::Account(account) => Some(account.clone()),
        Whose::NoAccount => None,
    }
}

/// The person a run under `policy` speaks with, by their account; `None` for a
/// run no person claimed (a mission, a delegate), a room's guest, whose policy
/// stands on the owner's things, and a person who named no account. Whose
/// list of what to leave alone its prompt is told (`leave_alone`).
pub fn person_under(policy: Option<&SessionPolicy>) -> Option<DataAccount> {
    policy.filter(|p| !p.locked)?;
    account_under(policy)
}

/// Whether a run under `policy` may reach this Mac's host: its files, shell,
/// processes and network, its own readings (disk, connected devices, the page
/// in front) and the owner's memory. These are the account this Mac is signed
/// in to's (`doc/permission-spec.md` § The Mac's host is its account's), so
/// only a run that carries this Mac's own use does (`None` for policy: a run
/// no person claimed — a mission, a delegate). Another account's turn, one
/// that named no account, and a room's guest never do, at any level.
///
/// The one place this is decided; the toolset (`AgentEngine::is_withheld`),
/// the world (`perception::world::Look::host`) and the memory a turn carries
/// (`SessionSpec::typed`) ask it through `Tools::host_is_theirs` or here.
pub fn host_is_theirs(policy: Option<&SessionPolicy>) -> bool {
    let Some(policy) = policy else {
        return true;
    };
    // A room's guest is locked: the readings are the owner's.
    policy.whose == Whose::ThisMac && !policy.locked
}

/// Whose kept days a run under `policy` may read back: the person they are
/// kept under (`day_session::id_for`; the inner `None` is the home account's
/// own), or `None` for a run that reads none — a room's guest, whose policy
/// stands on the owner's things, and a person who named no account. The same
/// answer as `server::person::Person::day_key` for the person who asks.
pub fn days_under(policy: Option<&SessionPolicy>) -> Option<Option<String>> {
    match policy.map_or(&Whose::ThisMac, |p| &p.whose) {
        Whose::ThisMac if !host_is_theirs(policy) => None,
        Whose::ThisMac => {
            let home = crate::account::data::home();
            Some(crate::state_fs::day_session::owner_key(&crate::account::data::this_mac(), home.as_ref()))
        }
        Whose::Account(DataAccount::Account(id)) => Some(Some(id.clone())),
        Whose::Account(DataAccount::Local) | Whose::NoAccount => None,
    }
}

impl SessionPolicy {
    /// Owner policy — no restrictions, full prompt.
    pub fn owner() -> Self {
        Self {
            allowed_tools: None,
            allowed_skills: None,
            allowed_models: None,
            locked: false,
            prompt_profile: super::prompt::profile::PromptProfile::owner(),
            whose: Whose::ThisMac,
        }
    }

    /// Consumer policy — the owner's ceiling, locked session, restricted prompt.
    pub fn consumer(ceiling: ConsumerCeiling) -> Self {
        Self {
            allowed_tools: Some(ceiling.tools.into_iter().collect()),
            allowed_skills: Some(ceiling.skills.into_iter().collect()),
            allowed_models: Some(ceiling.models),
            locked: true,
            prompt_profile: super::prompt::profile::PromptProfile::consumer(),
            whose: Whose::ThisMac,
        }
    }

    /// A household person's policy — held to the apps and the models the
    /// owner gave them, with a prompt that tells nothing of this Mac's host.
    /// Their tools are the level's their turn stands at (`SessionSpec::typed`),
    /// less every tool that reaches this Mac's host ([`host_is_theirs`]).
    /// `account`: theirs (`None`: they named none, and reach no app).
    pub fn person(skills: Vec<String>, models: Vec<String>, account: Option<DataAccount>) -> Self {
        Self {
            allowed_tools: None,
            allowed_skills: Some(skills.into_iter().collect()),
            allowed_models: Some(models),
            locked: false,
            prompt_profile: super::prompt::profile::PromptProfile::person(),
            whose: account.map_or(Whose::NoAccount, Whose::Account),
        }
    }

    /// Who asks for a model under this policy (`model_choice`).
    pub fn asker(&self) -> crate::engine::model_choice::Asker<'_> {
        match &self.allowed_models {
            Some(shared) => crate::engine::model_choice::Asker::Guest(shared),
            None => crate::engine::model_choice::Asker::Owner,
        }
    }

    /// Whether this is the owner's own use of this Mac, held to nothing: no
    /// list of tools, apps or models, no lock, no other account.
    pub fn is_unlimited(&self) -> bool {
        let Self {
            allowed_tools,
            allowed_skills,
            allowed_models,
            locked,
            prompt_profile: _,
            whose,
        } = self;
        allowed_tools.is_none()
            && allowed_skills.is_none()
            && allowed_models.is_none()
            && !locked
            && *whose == Whose::ThisMac
    }

    /// Check if a skill is allowed by this policy.
    pub fn is_skill_allowed(&self, name: &str) -> bool {
        self.allowed_skills
            .as_ref()
            .is_none_or(|s| s.contains(name))
    }

    /// A person's turn under this policy, as a test sets an engine up: the
    /// engine's spec, typed by this policy (`SessionSpec::typed`).
    #[cfg(test)]
    pub fn apply(&self, engine: &mut super::AgentEngine) {
        let policy = self.clone();
        engine.respec(|spec| {
            let tools = spec.tools.clone();
            *spec = spec
                .clone()
                .typed(policy, super::session_spec::Memory::Full, None);
            spec.tools = tools;
        });
    }
}

impl Default for SessionPolicy {
    fn default() -> Self {
        Self::owner()
    }
}

/// Live authority snapshot re-evaluated before each tool dispatch (and after
/// any async permission prompt or Auto review). Can only tighten a turn's
/// initial authority — never elevate.
#[derive(Debug, Clone, PartialEq)]
pub struct LiveAuthority {
    /// Current permission ceiling (`None` = no new ceiling). Tightening takes
    /// the lower of the turn's existing ceiling and this value.
    pub ceiling: Option<super::permission::PermissionMode>,
    /// Current policy (apps/models/account). Tightening intersects allowed
    /// sets and fails closed if the account changed.
    pub policy: Option<SessionPolicy>,
    /// Current approval cap (`None` = no change; `Some(a)` caps `spec.approval`
    /// down to at most `a`, never elevating).
    pub approval: Option<super::session_spec::Approval>,
}

/// Engine-side callback supplied by the server to re-check a turn's live
/// authority without introducing any `engine -> server` dependency.
/// - `Ok(snapshot)` tightens the turn's spec monotonically.
/// - `Err(reason)` fails closed before any side effect runs.
pub type AuthorityCheck = std::sync::Arc<
    dyn Fn() -> std::pin::Pin<
            Box<dyn std::future::Future<Output = Result<LiveAuthority, String>> + Send>,
        > + Send
        + Sync,
>;

#[cfg(test)]
mod host_tests {
    use super::*;

    /// Only this Mac's own use reaches its host: the owner's turns and a run
    /// no person claimed. Another account's person, one who named none, and
    /// a room's guest never do — whatever account the person names.
    #[test]
    fn only_this_macs_own_use_reaches_its_host() {
        assert!(host_is_theirs(None), "a mission or a delegate");
        assert!(host_is_theirs(Some(&SessionPolicy::owner())));
        let friend = DataAccount::Account("u-friend".into());
        for person in [
            SessionPolicy::person(vec![], vec![], Some(friend)),
            SessionPolicy::person(vec![], vec![], None),
            // Even one naming this Mac's account: a person is never its use.
            SessionPolicy::person(vec![], vec![], Some(crate::account::data::this_mac())),
            SessionPolicy::consumer(ConsumerCeiling::default()),
        ] {
            assert!(!host_is_theirs(Some(&person)), "{person:?}");
        }
    }

    /// A person's prompt tells nothing of this Mac: no environment, no
    /// project files.
    #[test]
    fn a_persons_prompt_tells_nothing_of_the_host() {
        let profile = SessionPolicy::person(vec![], vec![], None).prompt_profile;
        assert!(!profile.include_environment && !profile.include_project_context);
        assert!(SessionPolicy::owner().prompt_profile.include_environment);
    }
}
