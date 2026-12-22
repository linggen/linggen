//! Telemetry implementation — feature-gated. See `mod.rs` for the field list
//! and opt-out paths.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;

const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

/// The receiver, on the site this engine talks to: a test world pointed at a
/// local site (`LINGGEN_SITE_URL`) reports there, never to linggen.dev.
fn track_url() -> String {
    format!("{}/api/track", crate::account::site_url())
}

/// Public telemetry handle. Cheap to clone — the inner state is shared
/// behind an Arc so the server can stash one in app state and clone it
/// into per-request middleware.
#[derive(Clone)]
pub struct Telemetry {
    inner: Arc<Inner>,
}

struct Inner {
    enabled: bool,
    installation_id: String,
    product: &'static str,
    data_dir: PathBuf,
    client: reqwest::Client,
    digest: crate::telemetry::digest::Digest,
}

impl Telemetry {
    /// Construct a telemetry handle for `product`. Idempotent — safe to call
    /// every daemon start. Reads (or creates) the installation_id and the
    /// opt-out flag once. Returns a disabled handle when opt-out is in
    /// effect; all subsequent calls become no-ops.
    pub fn new(product: &'static str, data_dir: &Path) -> Self {
        let enabled = !is_opted_out(data_dir) && super::own_machine::ours(data_dir).is_none();
        let installation_id = if enabled {
            load_or_create_installation_id(data_dir).unwrap_or_default()
        } else {
            String::new()
        };
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(3))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());

        Self {
            inner: Arc::new(Inner {
                enabled,
                installation_id,
                product,
                data_dir: data_dir.to_path_buf(),
                client,
                digest: crate::telemetry::digest::Digest::load(data_dir, product),
            }),
        }
    }

    /// Fire the `install` event when appropriate: first launch ever on this
    /// machine, or a version change since the previous launch. Non-blocking;
    /// persists `last_version` synchronously so a crash before the POST
    /// returns doesn't cause double-fires next start.
    pub fn launch(&self) {
        if !self.inner.enabled || self.inner.installation_id.is_empty() {
            return;
        }
        let state_path = state_path(&self.inner.data_dir, self.inner.product);
        let mut state = load_state(&state_path).unwrap_or_default();

        let install_payload = if state.last_version.is_empty() {
            // installation_id was either just created OR existed but this
            // product never wrote a state file before. Either way, treat
            // as install. `via` comes from the install-source marker
            // file written by the installer; missing → "unknown".
            let mut p = read_install_source(&self.inner.data_dir, self.inner.product);
            p.insert(
                "via".into(),
                p.get("via").cloned().unwrap_or_else(|| "unknown".into()),
            );
            Some(p)
        } else if state.last_version != APP_VERSION {
            let mut p = std::collections::BTreeMap::new();
            p.insert("via".into(), "upgrade".into());
            p.insert("from_version".into(), state.last_version.clone());
            p.insert("to_version".into(), APP_VERSION.into());
            Some(p)
        } else {
            None
        };

        if let Some(payload) = install_payload {
            self.spawn_post(
                "install",
                Some(serde_json::to_value(payload).unwrap_or(serde_json::Value::Null)),
            );
        }

        // Read-modify-write: preserve last_command_day across launch.
        state.last_version = APP_VERSION.into();
        let _ = save_state(&state_path, &state);

        self.ship_digests();
    }

    /// Count one occurrence of `key` in today's local digest. Nothing is sent
    /// now; completed days ship as one `digest` event each. `key` is a dotted
    /// enum identifier (`chat.turn_ok`, `memory.search`) — never free text.
    pub fn bump(&self, key: &str) {
        if !self.inner.enabled || self.inner.installation_id.is_empty() {
            return;
        }
        self.inner.digest.bump(key);
        self.ship_digests();
    }

    /// Count an error bucket: `error.<stage>.<code>`. `code` is normalized to
    /// the enum charset defensively so a dynamically built code can never
    /// smuggle content into a count key.
    pub fn error(&self, stage: &str, code: &str) {
        self.bump(&format!("error.{stage}.{}", slug(code)));
    }

    /// Count a use: `use.<app>.<verb>.<surface>`. `app` is normalized like an
    /// error code; `verb` and `surface` are ours (a closed word, an enum).
    pub fn used(&self, app: &str, verb: &str, surface: crate::telemetry::Surface) {
        self.bump(&use_key(app, verb, surface));
    }

    /// Add `seconds` to the time `app` was in front today. Kept on this machine;
    /// the day's digest carries a bucket (`time.<app>.<bucket>.<surface>`).
    pub fn spent(&self, app: &str, seconds: u64, surface: crate::telemetry::Surface) {
        if !self.inner.enabled || self.inner.installation_id.is_empty() {
            return;
        }
        self.inner
            .digest
            .spend(&slug(app), surface.as_str(), seconds);
        self.ship_digests();
    }

    /// Send a one-time milestone, the first time only on this machine: the
    /// latch is saved before the POST, so a crash never sends it twice.
    pub fn step(&self, step: crate::telemetry::Step) {
        if !self.inner.enabled || self.inner.installation_id.is_empty() {
            return;
        }
        let state_path = state_path(&self.inner.data_dir, self.inner.product);
        let mut state = load_state(&state_path).unwrap_or_default();
        let name = step.as_str();
        if state.steps.iter().any(|s| s == name) {
            return;
        }
        state.steps.push(name.to_string());
        let _ = save_state(&state_path, &state);
        self.spawn_post("step", Some(serde_json::json!({ "step": name })));
    }

    /// Send the one-question onboarding survey answer, anonymously: under a
    /// fresh throwaway id that is never stored or reused, and with no field
    /// but the step and purpose. Nothing is sent while usage sharing is off
    /// (`enabled` — the Mac's one consent boundary: the env var or the
    /// `no-telemetry` file, as for every other event). It does not touch the
    /// installation's milestone latch.
    pub fn survey(&self, purpose: crate::telemetry::Purpose) {
        if !self.inner.enabled || self.inner.installation_id.is_empty() {
            return;
        }
        let body = serde_json::json!({
            "installation_id": uuid::Uuid::new_v4().to_string(),
            "event_type": "step",
            "app_version": APP_VERSION,
            "platform": platform_name(),
            "product": self.inner.product,
            "payload": { "step": "onboarding_use", "purpose": purpose.as_str() },
        });
        let client = self.inner.client.clone();
        tokio::spawn(async move {
            let _ = client.post(track_url()).json(&body).send().await;
        });
    }

    /// Ship every completed day as one `digest` event. A day is held in
    /// flight during the POST (the double-send guard), leaves the local file
    /// once it was received, and stays there for the next trigger otherwise.
    fn ship_digests(&self) {
        // A CLI invocation (e.g. `ling update`) may have no async runtime;
        // counts stay in the local file and the daemon ships them later.
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            return;
        };
        for (day, counts) in self.inner.digest.take_completed() {
            let payload = serde_json::json!({ "day": &day, "counts": &counts });
            let body = serde_json::json!({
                "installation_id": self.inner.installation_id,
                "event_type": "digest",
                "app_version": APP_VERSION,
                "platform": platform_name(),
                "product": self.inner.product,
                "payload": payload,
            });
            let client = self.inner.client.clone();
            let this = self.clone();
            handle.spawn(async move {
                let ok = matches!(
                    client.post(track_url()).json(&body).send().await,
                    Ok(resp) if resp.status().is_success()
                );
                if ok {
                    this.inner.digest.sent(&day);
                } else {
                    this.inner.digest.restore(&day, counts);
                }
            });
        }
    }

    /// Daily-dedup helper: returns true if we should fire a command event
    /// now and updates state, false if today's slot is already filled.
    fn should_fire_command_today(&self) -> bool {
        let state_path = state_path(&self.inner.data_dir, self.inner.product);
        let mut state = load_state(&state_path).unwrap_or_default();
        let today = today_utc_day();
        if state.last_command_day == today {
            return false;
        }
        state.last_command_day = today;
        let _ = save_state(&state_path, &state);
        true
    }

    /// Record a meaningful action. `verb` is a dotted, stable identifier
    /// stored verbatim in payload.verb (e.g. "skill.ling-mem.open",
    /// "session.start", "tool.bash"). Non-blocking.
    ///
    /// Daily-deduped: fires at most once per UTC day per installation. DAU
    /// is the only thing the server cares about right now, so we don't
    /// flood D1 with one row per call.
    #[allow(dead_code)] // wired in by follow-up commits (skill.open, session.start, …)
    pub fn command(&self, verb: &str) {
        if !self.inner.enabled || self.inner.installation_id.is_empty() {
            return;
        }
        if !self.should_fire_command_today() {
            return;
        }
        let payload = serde_json::json!({ "verb": verb });
        self.spawn_post("command", Some(payload));
    }

    /// Like `command`, but merges `extra` into the payload alongside `verb`.
    /// Use for engine.start where the payload also carries `system_state`.
    /// Same daily-dedup contract as `command`.
    pub fn command_with_payload(&self, verb: &str, extra: serde_json::Value) {
        if !self.inner.enabled || self.inner.installation_id.is_empty() {
            return;
        }
        if !self.should_fire_command_today() {
            return;
        }
        let mut payload = serde_json::json!({ "verb": verb });
        if let (Some(obj), serde_json::Value::Object(extra_obj)) = (payload.as_object_mut(), extra)
        {
            for (k, v) in extra_obj {
                obj.insert(k, v);
            }
        }
        self.spawn_post("command", Some(payload));
    }

    fn spawn_post(&self, event_type: &'static str, payload: Option<serde_json::Value>) {
        let body = serde_json::json!({
            "installation_id": self.inner.installation_id,
            "event_type": event_type,
            "app_version": APP_VERSION,
            "platform": platform_name(),
            "product": self.inner.product,
            "payload": payload,
        });
        let client = self.inner.client.clone();
        tokio::spawn(async move {
            let _ = client.post(track_url()).json(&body).send().await;
            // Errors are intentionally swallowed — we never want telemetry
            // to surface to the user. Rely on server-side observability.
        });
    }
}

// ── installation_id ─────────────────────────────────────────────────────────

fn installation_id_path(data_dir: &Path) -> PathBuf {
    data_dir.join("installation_id")
}

fn load_or_create_installation_id(data_dir: &Path) -> std::io::Result<String> {
    let path = installation_id_path(data_dir);
    if let Ok(s) = std::fs::read_to_string(&path) {
        let trimmed = s.trim();
        if !trimmed.is_empty() {
            return Ok(trimmed.to_string());
        }
    }
    let id = uuid::Uuid::new_v4().to_string();
    std::fs::create_dir_all(data_dir).ok();
    std::fs::write(&path, &id)?;
    Ok(id)
}

// ── opt-out ─────────────────────────────────────────────────────────────────

fn is_opted_out(data_dir: &Path) -> bool {
    // Both env names are honored: LINGGEN_NO_TELEMETRY (canonical) and
    // LING_MEM_NO_TELEMETRY (so users who already set it for ling-mem
    // also disable engine telemetry without surprise).
    for name in ["LINGGEN_NO_TELEMETRY", "LING_MEM_NO_TELEMETRY"] {
        if matches!(
            std::env::var(name).as_deref(),
            Ok("1") | Ok("true") | Ok("yes")
        ) {
            return true;
        }
    }
    if data_dir.join("no-telemetry").exists() {
        return true;
    }
    false
}

// ── per-product state ──────────────────────────────────────────────────────

#[derive(Default, Serialize, Deserialize)]
struct State {
    #[serde(default)]
    last_version: String,
    /// UTC day-since-epoch of the most recent `command` event. Zero = never
    /// fired. Compared against `today_utc_day()` to gate per-day dedup.
    #[serde(default)]
    last_command_day: i64,
    /// `step` milestones already sent from this machine (one send each).
    #[serde(default)]
    steps: Vec<String>,
}

/// `use.<app>.<verb>.<surface>`: the shape the receiver's `isUseKey` accepts.
fn use_key(app: &str, verb: &str, surface: crate::telemetry::Surface) -> String {
    format!("use.{}.{verb}.{}", slug(app), surface.as_str())
}

/// A count-key segment from free input: lower case `[a-z0-9_-]`, 32 chars,
/// `other` when nothing is left — a dynamically built word can never smuggle
/// content into a count key.
fn slug(word: &str) -> String {
    let slug: String = word
        .to_ascii_lowercase()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .take(32)
        .collect();
    if slug.is_empty() {
        "other".to_string()
    } else {
        slug
    }
}

/// Days since 1970-01-01 UTC. Used as the daily-dedup key for the
/// `command` event — avoids pulling in chrono just for date comparison.
fn today_utc_day() -> i64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| (d.as_secs() / 86_400) as i64)
        .unwrap_or(0)
}

fn state_path(data_dir: &Path, product: &str) -> PathBuf {
    data_dir.join(format!(".{product}-telemetry"))
}

fn load_state(path: &Path) -> std::io::Result<State> {
    let bytes = std::fs::read(path)?;
    Ok(serde_json::from_slice(&bytes).unwrap_or_default())
}

fn save_state(path: &Path, state: &State) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).ok();
    }
    let bytes = serde_json::to_vec(state).unwrap_or_default();
    std::fs::write(path, bytes)
}

// ── install-source marker ──────────────────────────────────────────────────

/// Read the install-source marker file written by the installer (linggen.dev
/// wrapper, Apple Shifu's "Set up Linggen" flow, brew, etc.) into a payload
/// map. Missing file → empty map; caller fills in `via=unknown`.
fn read_install_source(
    data_dir: &Path,
    product: &str,
) -> std::collections::BTreeMap<String, String> {
    let path = data_dir.join(format!(".{product}-install-source"));
    let mut map = std::collections::BTreeMap::new();
    if let Ok(text) = std::fs::read_to_string(&path) {
        for line in text.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            if let Some((k, v)) = trimmed.split_once('=') {
                map.insert(k.trim().to_string(), v.trim().to_string());
            }
        }
    }
    map
}

// ── system_state probe ─────────────────────────────────────────────────────

/// Snapshot of which sibling Linggen products are present on this machine.
/// Used as a payload field in `engine.start` so the server can attribute
/// adoption of Apple Shifu (and any other product without its own telemetry)
/// without each needing a phone-home path of its own. Probe re-uses the
/// install-source marker that installers already write — file existence is
/// the install signal, `installer_version` is the version field.
pub fn read_system_state(data_dir: &Path) -> serde_json::Value {
    let mut state = serde_json::Map::new();
    for (key, markers) in SIBLING_PRODUCTS {
        let found = markers
            .iter()
            .find_map(|m| read_install_source_full(data_dir, m));
        let version = found
            .as_ref()
            .and_then(|m| m.get("installer_version").cloned());
        state.insert(format!("{key}_installed"), found.is_some().into());
        state.insert(format!("{key}_version"), version.into());
    }
    serde_json::Value::Object(state)
}

/// Sibling products reported in `engine.start`: payload key prefix, then the
/// install-source marker names to try, newest first — a product renamed
/// twice (sys-doctor → mac-shifu → apple-shifu) may still carry an old
/// marker until it migrates. Data, so a rename or a new product is a row here.
const SIBLING_PRODUCTS: &[(&str, &[&str])] =
    &[("sys_doctor", &["apple-shifu", "mac-shifu", "sys-doctor"])];

/// Like `read_install_source` but returns `None` when the file is absent
/// (vs an empty map). Use this when file presence itself is the signal.
fn read_install_source_full(
    data_dir: &Path,
    product: &str,
) -> Option<std::collections::BTreeMap<String, String>> {
    let path = data_dir.join(format!(".{product}-install-source"));
    if !path.exists() {
        return None;
    }
    Some(read_install_source(data_dir, product))
}

// ── platform detection ─────────────────────────────────────────────────────

fn platform_name() -> &'static str {
    if cfg!(target_os = "macos") {
        "macos"
    } else if cfg!(target_os = "linux") {
        "linux"
    } else if cfg!(target_os = "windows") {
        "windows"
    } else {
        "unknown"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::telemetry::Surface;

    #[test]
    fn a_use_key_is_app_verb_surface_and_never_free_text() {
        assert_eq!(use_key("dj", "open", Surface::MacUi), "use.dj.open.mac_ui");
        assert_eq!(
            use_key("My Skill/../x", "open", Surface::MacUi),
            "use.myskillx.open.mac_ui"
        );
        assert_eq!(use_key("", "turn", Surface::Phone), "use.other.turn.phone");
        let long = use_key(&"a".repeat(80), "open", Surface::Other);
        assert_eq!(long, format!("use.{}.open.other", "a".repeat(32)));
    }

    #[test]
    fn a_survey_answer_is_the_receivers_closed_purpose() {
        // linggensite analyticsSchema.ts STEP_ENUMS.purpose.
        let purposes = [
            crate::telemetry::Purpose::Everyday,
            crate::telemetry::Purpose::Work,
            crate::telemetry::Purpose::Learning,
            crate::telemetry::Purpose::Health,
            crate::telemetry::Purpose::Money,
            crate::telemetry::Purpose::Music,
            crate::telemetry::Purpose::Story,
            crate::telemetry::Purpose::Explore,
            crate::telemetry::Purpose::Other,
        ];
        assert_eq!(
            purposes.map(|p| p.as_str()),
            [
                "everyday", "work", "learning", "health", "money", "music", "story", "explore",
                "other"
            ]
        );
    }

    #[test]
    fn a_milestone_is_a_closed_name() {
        assert_eq!(crate::telemetry::Step::PhonePaired.as_str(), "phone_paired");
    }

    #[test]
    fn surfaces_are_the_receivers_words() {
        // linggensite analyticsSchema.ts SURFACES: phone | mac_ui | other, among others.
        let names = [Surface::MacUi, Surface::Phone, Surface::Other].map(Surface::as_str);
        assert_eq!(names, ["mac_ui", "phone", "other"]);
    }
}
