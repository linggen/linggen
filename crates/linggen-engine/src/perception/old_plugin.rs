//! A host still running an older Linggen plugin: it calls the retired
//! memory door (`/mcp/memory`, answered 410) or a retired tool name
//! (answered "update the plugin"), and its hooks swallow the answer, so the
//! person hears nothing. A retired door disables that connection; a retired
//! call alone does not disable the other tools.
//!
//! The engine remembers each such call — which host, when — once per host
//! per day, and the person is told the way problems reach them: `ling
//! status` lists it, and it is a condition Yinyue raises
//! ([`super::conditions`]), said once, with the update commands for that
//! host. Nothing here can update a host's plugin, so the remedy is the
//! reason and where the person can act.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use crate::host_plugins::{install_command, names_of, Host};

/// The problem's key: what a skill could declare offers under.
pub const OLD_PLUGIN: &str = "old-plugin";

/// How long a sighting stands for a host still on the old plugin: a host
/// that stopped calling for this long was updated (or closed).
const STANDS_FOR_SECS: i64 = 2 * 24 * 3600;

/// The kind of retired entry a host called.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SightingKind {
    Door,
    Call,
}

/// One host's last noted call by an old plugin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sighting {
    /// The local day it was noted on: at most one note per host per day.
    pub day: String,
    /// When, in seconds since the epoch.
    pub at: i64,
    /// What it called: the retired door or a retired tool name.
    pub called: String,
    /// Absent in older records; those are discarded on load rather than guessed.
    pub kind: SightingKind,
}

/// The hosts, by the name [`host_of`] gives them.
pub type Sightings = BTreeMap<String, Sighting>;

/// Which host a request came from, by its client's own name (the MCP
/// `clientInfo.name` or the User-Agent): the host's sighting key
/// ([`Host::sighting_key`]), or `unknown` (an old hook calls with curl,
/// which names no host).
pub fn host_of(client: Option<&str>) -> &'static str {
    Host::from_client(client.unwrap_or_default()).map_or("unknown", Host::sighting_key)
}

/// The host's name as the person knows it; `unknown` is every host there is.
pub fn host_name(host: &str) -> String {
    match Host::from_sighting_key(host) {
        Some(host) => host.name().to_string(),
        None => format!("A host on this Mac ({})", names_of(&Host::ALL, "or")),
    }
}

/// What the person runs to update the plugin in `host`, then restarts it —
/// said where they can act, since `ling update` is not there when this is
/// read (Linggen.app updates itself, and the engine cannot run it).
pub fn update_commands(host: &str) -> &'static str {
    static FIXES: LazyLock<Vec<(Option<Host>, String)>> = LazyLock::new(|| {
        let say = |hosts: &[Host]| {
            format!(
                "nothing updates a host's plugin by itself; in a terminal: {}, then restart {}",
                install_command(&[]),
                names_of(hosts, "and")
            )
        };
        let mut all: Vec<(Option<Host>, String)> =
            Host::ALL.iter().map(|h| (Some(*h), say(&[*h]))).collect();
        all.push((None, say(&Host::ALL)));
        all
    });
    let host = Host::from_sighting_key(host);
    FIXES
        .iter()
        .find(|(h, _)| *h == host)
        .map_or("", |(_, text)| text.as_str())
}

/// A host called `called` with an old plugin: noted, unless it was noted
/// for this host today already.
pub fn note(host: &str, called: &str, kind: SightingKind) {
    let path = path();
    let mut seen = load(&path);
    let now = crate::util::now_ts_secs() as i64;
    let day = chrono::Local::now().format("%Y-%m-%d").to_string();
    if noted(&mut seen, host, called, kind, now, &day) {
        store(&path, &seen);
    }
}

/// The hosts seen on an old plugin lately, oldest first.
pub fn recent() -> Vec<(String, Sighting)> {
    standing(&load(&path()), crate::util::now_ts_secs() as i64)
}

/// The note, without the disk: `false` when `host` was noted on `day`.
fn noted(
    seen: &mut Sightings,
    host: &str,
    called: &str,
    kind: SightingKind,
    now: i64,
    day: &str,
) -> bool {
    if let Some(existing) = seen.get(host).filter(|s| s.day == day) {
        if existing.kind == SightingKind::Door || kind == SightingKind::Call {
            return false;
        }
    }
    let sighting = Sighting {
        day: day.to_string(),
        at: now,
        called: called.to_string(),
        kind,
    };
    seen.insert(host.to_string(), sighting);
    true
}

/// The sightings that still stand at `now`, oldest first.
fn standing(seen: &Sightings, now: i64) -> Vec<(String, Sighting)> {
    let mut hosts: Vec<(String, Sighting)> = seen
        .iter()
        .filter(|(_, s)| now - s.at < STANDS_FOR_SECS)
        .map(|(h, s)| (h.clone(), s.clone()))
        .collect();
    hosts.sort_by_key(|(_, s)| s.at);
    hosts
}

/// What Yinyue is told, and the person's way to fix it, when a host stands
/// on an old plugin; `None` when none does.
pub fn situation(hosts: &[(String, Sighting)]) -> Option<(String, &'static str)> {
    let (host, last) = hosts.last()?;
    // Every host on an old plugin is named; the worst sighting (the door) decides what is said.
    let names: Vec<String> = hosts.iter().map(|(h, _)| host_name(h)).collect();
    let names = names.join(" and ");
    let door = hosts.iter().map(|(_, s)| s).find(|s| s.kind == SightingKind::Door);
    let situation = match door {
        Some(door) => format!(
            "{names} on this Mac still runs an old Linggen plugin — it called the retired {} — so Linggen's memory and tools are off there until the plugin is updated",
            door.called
        ),
        None => format!(
            "{names} on this Mac still runs an old Linggen plugin — it called {}, which this Linggen no longer has; the rest works, and updating the plugin fixes that call",
            last.called
        ),
    };
    Some((situation, update_commands(host)))
}

fn path() -> PathBuf {
    super::activity::activity_dir().join("old-plugin.json")
}

fn load(path: &Path) -> Sightings {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

fn store(path: &Path, seen: &Sightings) {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(body) = serde_json::to_vec_pretty(seen) {
        let _ = std::fs::write(path, body);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Once per host per day: a second call the same day changes nothing;
    /// the next day it is noted again, and another host on its own.
    #[test]
    fn a_host_is_noted_once_a_day() {
        let mut seen = Sightings::new();
        assert!(noted(
            &mut seen,
            "claude-code",
            "/mcp/memory",
            SightingKind::Door,
            100,
            "2026-11-18"
        ));
        assert!(!noted(
            &mut seen,
            "claude-code",
            "memory_list",
            SightingKind::Call,
            200,
            "2026-11-18"
        ));
        assert_eq!(seen["claude-code"].at, 100);
        assert!(noted(
            &mut seen,
            "codex",
            "memory_list",
            SightingKind::Call,
            300,
            "2026-11-18"
        ));
        assert!(noted(
            &mut seen,
            "claude-code",
            "memory_list",
            SightingKind::Call,
            90_000,
            "2026-11-19"
        ));
        assert_eq!(seen["claude-code"].called, "memory_list");
    }

    /// A host that stopped calling two days ago no longer stands.
    #[test]
    fn a_sighting_stands_for_two_days() {
        let mut seen = Sightings::new();
        noted(
            &mut seen,
            "codex",
            "/mcp/memory",
            SightingKind::Door,
            0,
            "2026-11-16",
        );
        noted(
            &mut seen,
            "claude-code",
            "/mcp/memory",
            SightingKind::Door,
            100_000,
            "2026-11-17",
        );
        let hosts = standing(&seen, STANDS_FOR_SECS + 10);
        assert_eq!(hosts.len(), 1);
        assert_eq!(hosts[0].0, "claude-code");
    }

    #[test]
    fn retired_call_does_not_claim_everything_is_off() {
        let mut seen = Sightings::new();
        noted(
            &mut seen,
            "claude-code",
            "memory_upkeep op=issues",
            SightingKind::Call,
            1,
            "2026-11-18",
        );
        let (said, _) = situation(&standing(&seen, 1)).unwrap();
        assert!(said.contains("memory_upkeep op=issues"), "{said}");
        assert!(!said.contains("memory and tools are off"), "{said}");
    }

    #[test]
    fn retired_door_reports_connection_is_off() {
        let mut seen = Sightings::new();
        noted(
            &mut seen,
            "codex",
            "/mcp/memory",
            SightingKind::Door,
            1,
            "2026-11-18",
        );
        let (said, _) = situation(&standing(&seen, 1)).unwrap();
        assert!(said.contains("memory and tools are off"), "{said}");
    }

    /// Two hosts: both are named, and a door on either one decides the words.
    #[test]
    fn every_host_is_named_and_a_door_decides() {
        let mut seen = Sightings::new();
        noted(&mut seen, "codex", "/mcp/memory", SightingKind::Door, 1, "2026-11-18");
        noted(&mut seen, "claude-code", "memory_list", SightingKind::Call, 2, "2026-11-18");
        let (said, fix) = situation(&standing(&seen, 2)).unwrap();
        assert!(said.starts_with("Codex and Claude Code on this Mac"), "{said}");
        assert!(said.contains("memory and tools are off"), "{said}");
        assert!(fix.ends_with("restart Claude Code"), "{fix}");
    }

    #[test]
    fn door_wins_on_the_same_day_in_either_order() {
        for door_first in [true, false] {
            let mut seen = Sightings::new();
            let calls = if door_first {
                [
                    ("/mcp/memory", SightingKind::Door),
                    ("memory_list", SightingKind::Call),
                ]
            } else {
                [
                    ("memory_list", SightingKind::Call),
                    ("/mcp/memory", SightingKind::Door),
                ]
            };
            for (called, kind) in calls {
                noted(&mut seen, "codex", called, kind, 1, "2026-11-18");
            }
            assert_eq!(seen["codex"].kind, SightingKind::Door);
            assert!(situation(&standing(&seen, 1))
                .unwrap()
                .0
                .contains("memory and tools are off"));
        }
    }

    /// The host is told apart by its client's name, and its update is the
    /// one for that host.
    #[test]
    fn each_host_gets_its_own_update() {
        assert_eq!(host_of(Some("claude-code/2.1.4 (cli)")), "claude-code");
        assert_eq!(host_of(Some("codex_cli_rs/0.167.0")), "codex");
        assert_eq!(host_of(Some("curl/8.7.1")), "unknown");
        let hosts = vec![(
            "codex".to_string(),
            Sighting {
                day: "2026-11-18".into(),
                at: 1,
                called: "memory_list".into(),
                kind: SightingKind::Call,
            },
        )];
        let (said, fix) = situation(&hosts).unwrap();
        assert!(said.starts_with("Codex on this Mac"), "{said}");
        assert!(
            fix.contains("install-plugin.sh") && fix.ends_with("restart Codex"),
            "{fix}"
        );
        assert_eq!(
            update_commands("claude-code").split("restart ").last(),
            Some("Claude Code")
        );
        assert!(update_commands("unknown")
            .ends_with("restart Claude Code, Codex, Antigravity and Cursor"));
        assert_eq!(
            host_name("unknown"),
            "A host on this Mac (Claude Code, Codex, Antigravity or Cursor)"
        );
        assert!(situation(&[]).is_none());
    }
}
