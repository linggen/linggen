//! Which kind of session a kept one is, read from what its meta holds
//! today — creator, runtime, id shape, bound values, withheld tools. No
//! field is stored for it.

use crate::state_fs::sessions::SessionMeta;

/// The occasions a session is made for: one row each in the spec's table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Preset {
    /// A person's own chat (New chat, a first message).
    Chat,
    /// An app's chat (`skill` sessions).
    App,
    /// Linggen's daily session (`sess-day-…`).
    Daily,
    /// The companion's own rolling thread (the daily session off).
    Companion,
    /// A thread an agent hands a message into (`sess-handoff-…`).
    Handoff,
    /// A mission's run, and the session it leaves until a person types there
    /// (`hands`).
    Mission,
    /// An `agent_run` delegate, made by an external host, while no person
    /// holds its session (`hands`).
    Delegate,
    /// An app's one-off job: bound to its own values or with tools withheld.
    OneOff,
    /// A Claude session from 2.5.1, which the Claude Agent SDK hosted: a
    /// read-only record now (`SessionMeta::is_old_claude`).
    OldClaude,
}

impl Preset {
    /// Whether a session of this kind may be a coding session ([`codes`]):
    /// the ones a person or a caller makes for a job of their own. An app's,
    /// the day's, a companion's and a mission's never are.
    pub fn takes_work(self) -> bool {
        matches!(self, Self::Chat | Self::Delegate | Self::Handoff)
    }

    /// Whether a session of this kind, made by `creator`, takes an approval
    /// mode (Ask, Auto, Full Access): the owner's own chats — a plain chat
    /// they made, and their day (made by the engine, but where they talk
    /// most). Every other kind — an app's, a mission's, a delegated run's, a
    /// hand-off — runs on its grants alone (`permission-spec.md` § Approval
    /// mode). Who may pick still narrows it: the owner, at home, at this Mac
    /// (`server::chat::handler`); the page is told it for each session
    /// (`page_state::session_row`).
    pub fn takes_approval(self, creator: &str) -> bool {
        match self {
            Self::Chat => creator == "user",
            Self::Daily => true,
            _ => false,
        }
    }

    /// Whether the agent that leads a session of this kind talks in it with
    /// its whole set of tools in reach — the directory beside the ones in
    /// hand (`catalogue`), and at an app's place the app's beside hers
    /// (`turn_place::toolset`). Every other kind holds the set it is made
    /// with. A new kind does not compile until it says.
    pub fn is_open_talk(self) -> bool {
        match self {
            Self::Chat | Self::App | Self::Daily | Self::Handoff => true,
            Self::Companion | Self::Mission | Self::Delegate | Self::OneOff | Self::OldClaude => {
                false
            }
        }
    }
}

/// Whether a live voice may be talked with in the session `meta` keeps: a
/// person's open talk with Ling, or an app's session bound to its own values
/// (a save) that withholds nothing. There she has what a typed turn has: the
/// app's set.
pub fn takes_a_live_talk(meta: &SessionMeta) -> bool {
    let preset = preset_of(meta);
    preset.is_open_talk() || (preset == Preset::OneOff && meta.withheld_tools.is_empty())
}

/// Whether the session `meta` keeps is a coding session: a kind that takes
/// work ([`Preset::takes_work`]) working in a project folder
/// ([`is_project_folder`]). The one rule — its spec's `work` reads it at each
/// turn, and the page is told it (`doc/session.md` § Coding follows the
/// folder). Nothing is stored: a session moved to another folder follows it.
pub fn codes(meta: &SessionMeta) -> bool {
    preset_of(meta).takes_work() && is_project_folder(&meta.cwd)
}

/// Whether `folder` is one a person picked for a job: not none, not the home
/// folder or a folder above it, not the default workspace (where a chat
/// with no folder of its own works).
pub fn is_project_folder(folder: &str) -> bool {
    let folder = folder.trim();
    if folder.is_empty() {
        return false;
    }
    let path = crate::util::resolve_path(std::path::Path::new(folder));
    if path == crate::util::resolve_path(&crate::paths::default_workspace()) {
        return false;
    }
    match dirs::home_dir() {
        Some(home) => !crate::util::resolve_path(&home).starts_with(&path),
        None => path.parent().is_some(),
    }
}

/// The id prefix of a hand-off's session.
pub const HANDOFF_PREFIX: &str = "sess-handoff-";

/// The first rule that matches names the preset; none is a person's chat.
const RULES: &[(fn(&SessionMeta) -> bool, Preset)] = &[
    (old_claude, Preset::OldClaude),
    (mission_run, Preset::Mission),
    (delegated, Preset::Delegate),
    (day, Preset::Daily),
    (handed_off, Preset::Handoff),
    (companion_thread, Preset::Companion),
    (one_off, Preset::OneOff),
    (app, Preset::App),
];

/// The preset of a session kept on disk.
pub fn preset_of(meta: &SessionMeta) -> Preset {
    RULES
        .iter()
        .find(|(rule, _)| rule(meta))
        .map_or(Preset::Chat, |(_, preset)| *preset)
}

fn old_claude(meta: &SessionMeta) -> bool {
    meta.is_old_claude()
}

fn mission_run(meta: &SessionMeta) -> bool {
    !super::hands::is_held(meta) && (meta.creator == "mission" || meta.mission_id.is_some())
}

fn delegated(meta: &SessionMeta) -> bool {
    !super::hands::is_held(meta) && meta.creator == "external"
}

fn day(meta: &SessionMeta) -> bool {
    crate::state_fs::day_session::is_day_session(&meta.id)
}

fn handed_off(meta: &SessionMeta) -> bool {
    meta.id.starts_with(HANDOFF_PREFIX)
}

/// The companion's own thread: `sess-<companion>` and its rolled segments.
pub fn is_companion_thread(session_id: &str) -> bool {
    let prefix = format!("sess-{}", crate::engine::agent::COMPANION_AGENT_ID);
    session_id
        .strip_prefix(&prefix)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('-'))
}

fn companion_thread(meta: &SessionMeta) -> bool {
    is_companion_thread(&meta.id)
}

/// Bound to its own values, or made with tools withheld.
pub fn is_kept_apart(meta: &SessionMeta) -> bool {
    !meta.params.is_empty() || !meta.withheld_tools.is_empty()
}

fn one_off(meta: &SessionMeta) -> bool {
    meta.skill.is_some() && is_kept_apart(meta)
}

fn app(meta: &SessionMeta) -> bool {
    meta.skill.is_some()
}
