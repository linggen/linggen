//! Anonymous usage telemetry for the Linggen engine.
//!
//! ## What we send
//!
//! POST https://linggen.dev/api/track  (Pages Function — see linggensite repo)
//!
//! On daemon start:
//! - `install` event the first time the engine runs on this machine
//!   (installation_id newly created; payload.via from the install marker).
//! - `install` event whenever the version changes from the last recorded one
//!   (payload.via = "upgrade", payload.from_version, payload.to_version).
//! - `command` event with payload.verb = "engine.start" and payload.system_state
//!   reflecting which sibling products (Apple Shifu) are detected
//!   on this machine. Counts as the daily activity row for DAU.
//!
//! `payload.via` names the distribution channel this machine came through,
//! and nothing more — it is read from `~/.linggen/.linggen-install-source`,
//! a plain `key=value` file written by whichever installer ran. A label is
//! only ever set by a caller that genuinely IS that channel; nothing guesses.
//! Known values: `website` (install.sh ran with no channel label — the
//! linggen.dev one-liner and anywhere it is pasted), `plugin` (the Claude
//! Code / Codex session-start hook), `app` (a .app bundle, which runs no
//! installer and writes the marker itself, plus `app_id`), `upgrade` (not a
//! channel — a version change on an existing install), and `unknown` (no
//! marker present; pre-marker installs stay here forever). Marketplace
//! installs (`clawhub`, `skills-sh`) are labeled by the skill's
//! `scripts/bootstrap.sh`, which derives the channel from its own on-disk
//! path at run time — measured, never asserted; an unrecognized path labels
//! nothing and falls into `website`. `agent` (optional) names the host that
//! ran the install (`cc`, `codex`, `openclaw`, `linggen`, `vscode`), same
//! rule: observed from the environment or omitted. Every other key in the
//! marker file is forwarded verbatim (`installer_version`, `installed_at`,
//! `app_id`). Full design: linggensite/doc/analytics-spec.md.
//!
//! Once per machine, when it happens (`step` event, payload `{step}` from the
//! closed list [`Step`]; latched in `~/.linggen/.linggen-telemetry`):
//! - `phone_paired` — a phone was paired to this Mac.
//!
//! Daily digest (one `digest` event per completed UTC day, sent on the first
//! activity of a later day; up to 14 days of offline backlog):
//! - payload.day = "YYYY-MM-DD", payload.counts = {key: n}. High-frequency
//!   signal accumulates in a local counter file
//!   (`~/.linggen/telemetry/linggen-digest.json`) and never leaves the
//!   machine row-by-row. Every count key is from this closed list:
//!   - `engine.start` — daemon starts that day
//!   - `chat.turn_ok` — model turns that completed successfully
//!   - `update.ok` — self-update applied
//!   - `use.<app>.open.mac_ui` — a skill app's page was opened on this Mac.
//!     `<app>` is a skill Linggen ships (`OFFICIAL_APPS`); any other skill
//!     counts as `custom`, never under its own name.
//!   - `use.chat.turn.<surface>` — a person's chat message, by where it came
//!     from: `mac_ui` (this Mac's own page), `phone` (a paired phone), `other`.
//!     Never who, what, or how long.
//!   - `time.<app>.<bucket>.mac_ui` — how long an app's page was in front that
//!     day, as a bucket (`lt5m lt15m lt30m lt1h lt2h more`), its count always 1.
//!     `<app>` as in `use.*`; Linggen's main page is `chat`. The seconds stay in
//!     the local counter file; no start or end time is sent. Read from the
//!     engine's own stretches of use (`perception/stretch.rs`).
//!   - `error.<stage>.<code>` — failure buckets; stage ∈ {start, model,
//!     search, update}, code is a coarse cause (`auth_required`, `model_not_found`,
//!     `provider_http`, `network`, `quota`, `config`, `other`). Never an
//!     error message, model name the user typed, URL, or any free text —
//!     codes are normalized to `[a-z0-9_-]` and capped at 32 chars.
//!
//! No dedicated heartbeat — DAU is derived server-side from any event row
//! (`COUNT(DISTINCT installation_id) WHERE date(created_at) = today`). The
//! engine.start event guarantees at least one row per active day.
//!
//! ## What we never send
//!
//! Chat content, file paths, prompts, model outputs, embeddings, IPs (CF
//! strips and we don't store), or any user-identifying string. The
//! installation_id is a random v4 UUID stored at `~/.linggen/installation_id`,
//! shared across all Linggen products on this machine.
//!
//! ## Disabling telemetry
//!
//! Runtime:
//!   - env: `LINGGEN_NO_TELEMETRY=1`
//!   - file: `touch ~/.linggen/no-telemetry`
//!
//! Our own runs are never counted (`own_machine.rs`): a binary run from cargo's
//! target folder, a home in a cache or temporary folder, a CI runner, macOS in
//! a virtual machine.
//!
//! Compile time:
//!   - `cargo build --no-default-features`
//!
//! ## OSS audit
//!
//! Every field sent is listed above. Receiver source lives in
//! `linggensite/functions/api/_lib/analytics.ts`. No third-party analytics.

/// Where a counted action happened. Closed: the receiver refuses any other
/// surface in a `use.*` key (linggensite `analyticsSchema.ts`, `SURFACES`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Surface {
    /// This Mac's own page or window.
    MacUi,
    /// A paired phone.
    Phone,
    /// Any other door (a room guest, a plugin, a script).
    Other,
}

impl Surface {
    pub fn as_str(self) -> &'static str {
        match self {
            Surface::MacUi => "mac_ui",
            Surface::Phone => "phone",
            Surface::Other => "other",
        }
    }
}

/// The app skills Linggen ships (the linggen/skills repo's apps). The only
/// app names a usage count may carry: any other skill — one a person wrote
/// or installed — is counted as `custom`, because its name may be personal.
/// Adding a shipped app is one line here.
pub const OFFICIAL_APPS: &[&str] = &["apple-shifu", "cfo", "dj", "health", "lingjing", "lingyu", "pulse"];

/// The name an app is counted under: its own when Linggen ships it, else
/// `custom`. The one place that decides; `structure_lock_tests::
/// an_app_opening_is_counted_in_one_place` holds that an open is counted
/// through it.
pub fn app_label(skill: &str) -> &'static str {
    OFFICIAL_APPS
        .iter()
        .find(|name| **name == skill)
        .copied()
        .unwrap_or("custom")
}

/// The name a page's time is counted under: Linggen's own main page is `chat`,
/// an app is what [`app_label`] says.
pub fn page_label(page: &str) -> &'static str {
    if page == crate::perception::stretch::MAIN_PAGE {
        "chat"
    } else {
        app_label(page)
    }
}

/// A one-time milestone on this machine: the closed list of `step` events the
/// engine sends (the receiver's list is `STEP_NAMES`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    PhonePaired,
}

/// A purpose answer for the one-question onboarding survey (`onboarding_use`).
/// The wire values are the receiver's closed vocabulary (linggensite
/// `analyticsSchema.ts`, `STEP_ENUMS.purpose`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Purpose {
    Everyday,
    Work,
    Learning,
    Health,
    Money,
    Music,
    Story,
    Explore,
    Other,
}

impl Purpose {
    pub fn as_str(self) -> &'static str {
        match self {
            Purpose::Everyday => "everyday",
            Purpose::Work => "work",
            Purpose::Learning => "learning",
            Purpose::Health => "health",
            Purpose::Money => "money",
            Purpose::Music => "music",
            Purpose::Story => "story",
            Purpose::Explore => "explore",
            Purpose::Other => "other",
        }
    }
}

impl Step {
    pub fn as_str(self) -> &'static str {
        match self {
            Step::PhonePaired => "phone_paired",
        }
    }
}

#[cfg(feature = "telemetry")]
mod digest;
#[cfg(feature = "telemetry")]
mod imp;
#[cfg(feature = "telemetry")]
mod own_machine;

#[cfg(feature = "telemetry")]
pub use imp::{read_system_state, Telemetry};

/// Process-wide telemetry handle. One installation_id read, one HTTP client,
/// one digest file — shared by the server, the engine loop, and the CLI.
pub fn global() -> &'static Telemetry {
    static GLOBAL: std::sync::OnceLock<Telemetry> = std::sync::OnceLock::new();
    GLOBAL.get_or_init(|| Telemetry::new("linggen", crate::paths::linggen_home()))
}

#[cfg(not(feature = "telemetry"))]
pub fn read_system_state(_data_dir: &std::path::Path) -> serde_json::Value {
    serde_json::Value::Null
}

/// No-op stub used when the `telemetry` feature is disabled at compile time.
/// Keeps call sites unchanged.
#[cfg(not(feature = "telemetry"))]
#[derive(Clone)]
pub struct Telemetry;

#[cfg(not(feature = "telemetry"))]
impl Telemetry {
    pub fn new(_product: &'static str, _data_dir: &std::path::Path) -> Self {
        Self
    }
    pub fn launch(&self) {}
    pub fn command(&self, _verb: &str) {}
    pub fn command_with_payload(&self, _verb: &str, _extra: serde_json::Value) {}
    pub fn bump(&self, _key: &str) {}
    pub fn error(&self, _stage: &str, _code: &str) {}
    pub fn used(&self, _app: &str, _verb: &str, _surface: Surface) {}
    pub fn spent(&self, _app: &str, _seconds: u64, _surface: Surface) {}
    pub fn step(&self, _step: Step) {}
    pub fn survey(&self, _purpose: Purpose) {}
}
