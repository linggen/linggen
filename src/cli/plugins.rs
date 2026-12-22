//! The plugin part of `ling update`, and of `ling status` / `ling doctor`.
//!
//! What hosts have, and how the installer is run, is decided by
//! `host_plugins`; this turns it into the lines a person reads. The
//! installer is passed in ([`PluginInstaller`]) so a test never downloads
//! anything, and the home folder is passed in so it never reads the real one.

use crate::host_plugins::{
    detect, install_command, names_of, needing_update, Found, Host, Newest, Plugin, Version,
};
use std::path::Path;
use std::time::Duration;

/// How long the installer may run before it is given up on.
const INSTALLER_TIMEOUT: Duration = Duration::from_secs(300);

/// Runs the installer for some hosts.
#[async_trait::async_trait]
pub trait PluginInstaller {
    async fn install(&self, hosts: &[Host]) -> Result<(), String>;
}

/// The real one: the installer's own command line, run by `bash`. The
/// engine's environment goes with it, so `LINGGEN_RELEASE_BASE` reaches the
/// installer as it reaches this binary's own downloads; the installer's
/// address itself is fixed.
pub struct Installer;

#[async_trait::async_trait]
impl PluginInstaller for Installer {
    async fn install(&self, hosts: &[Host]) -> Result<(), String> {
        // `pipefail`: without it a failed download feeds `bash` nothing, and
        // that exits 0.
        let script = format!("set -o pipefail; {}", install_command(hosts));
        let run = tokio::process::Command::new("bash")
            .arg("-c")
            .arg(script)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true)
            .status();
        match tokio::time::timeout(INSTALLER_TIMEOUT, run).await {
            Err(_) => Err("the installer did not finish in time".into()),
            Ok(Err(e)) => Err(e.to_string()),
            Ok(Ok(status)) if status.success() => Ok(()),
            Ok(Ok(status)) => Err(format!("the installer exited with {status}")),
        }
    }
}

/// What the plugins under `home` are compared with, beside an engine at
/// `engine`. With no plugin on the machine the network is not asked.
pub async fn newest_for(home: &Path, engine: Version) -> Newest {
    let any = detect(home)
        .iter()
        .any(|f| f.plugin != Plugin::None || f.retired.is_some());
    if any {
        super::published_plugin::newest(engine).await
    } else {
        Newest {
            engine,
            published: None,
        }
    }
}

/// What the plugin step of `ling update` says, one line each: nothing when
/// no host has an older plugin; otherwise one line per host updated (the
/// version it is now at, read again from the host's own record), a line
/// with the command for one that did not change, or one line with the
/// command when the installer failed — and one line to restart the hosts
/// that did change. Never an error: the binary is already updated.
pub async fn update_lines(
    home: &Path,
    newest: Newest,
    installer: &dyn PluginInstaller,
) -> Vec<String> {
    let before = detect(home);
    let hosts = needing_update(&before, newest);
    if hosts.is_empty() {
        return Vec::new();
    }
    if installer.install(&hosts).await.is_err() {
        return vec![format!(
            "[plugin] Update failed for {}; run: {}",
            names_of(&hosts, "and"),
            install_command(&hosts)
        )];
    }
    let after = detect(home);
    let mut lines = Vec::new();
    let mut changed = Vec::new();
    for host in hosts {
        let was = found_of(&before, host).map(was_text).unwrap_or_default();
        match found_of(&after, host).map(|f| f.plugin) {
            Some(Plugin::At(now)) if now >= newest.version() => {
                lines.push(format!("[plugin] {}: {was} -> v{now}", host.name()));
                changed.push(host);
            }
            _ => lines.push(format!(
                "[plugin] {}: not updated; run: {}",
                host.name(),
                install_command(&[host])
            )),
        }
    }
    if !changed.is_empty() {
        lines.push(format!(
            "[plugin] Restart {} to load the new plugin.",
            names_of(&changed, "and")
        ));
    }
    lines
}

fn found_of(all: &[Found], host: Host) -> Option<&Found> {
    all.iter().find(|f| f.host == host)
}

/// What a host had before the installer ran.
fn was_text(found: &Found) -> String {
    match (found.plugin, &found.retired) {
        (Plugin::At(v), _) => format!("v{v}"),
        (_, Some(old)) => format!("retired plugin v{old}"),
        _ => "no plugin".to_string(),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Ok,
    Warn,
    Info,
}

/// One line of `ling status`: `Plugin [Claude Code]: v3.0.0 …`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub tone: Tone,
    pub label: String,
    pub detail: String,
}

/// The plugins part of `ling status` / `ling doctor`: a line per host that
/// has a plugin, and none for a host that does not. A plugin the installer
/// would replace (`Found::needs_update`) is a warning that names the fix.
/// Inside Linggen.app `ling update` is not the fix (the app updates itself,
/// and `ling update` refuses there), so the installer's own command is named.
pub fn status_lines(found: &[Found], newest: Newest, in_app_bundle: bool) -> Vec<Line> {
    let mut lines = Vec::new();
    for f in found {
        let label = format!("Plugin [{}]", f.host.name());
        let fix = if in_app_bundle {
            install_command(&[f.host])
        } else {
            "ling update".to_string()
        };
        let mut line = |tone, detail: String| {
            lines.push(Line {
                tone,
                label: label.clone(),
                detail,
            });
        };
        match f.plugin {
            Plugin::None => {}
            Plugin::Unreadable => line(Tone::Info, "installed, version unreadable".into()),
            Plugin::At(v) if f.needs_update(newest) => {
                let to = newest.version();
                line(Tone::Warn, format!("v{v} is behind v{to}; run: {fix}"))
            }
            Plugin::At(v) => line(Tone::Ok, format!("v{v}, {}", standing(v, newest))),
        }
        if let Some(old) = &f.retired {
            line(
                Tone::Warn,
                format!("retired linggen-memory plugin v{old} is still there; run: {fix}"),
            );
        }
    }
    lines
}

/// How a plugin that needs nothing stands to what it was compared with.
fn standing(v: Version, newest: Newest) -> String {
    match newest.published {
        Some(p) if v == p => "the newest published".into(),
        Some(p) => format!("newer than the published v{p}"),
        None if v == newest.engine => "matches the engine".into(),
        None => "newer than the engine".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    const CLAUDE: &str = ".claude/plugins/installed_plugins.json";
    const ANTIGRAVITY: &str = ".gemini/config/plugins/linggen/plugin.json";

    fn v(text: &str) -> Version {
        Version::parse(text).unwrap()
    }

    /// An engine at this version, the published plugin not known.
    fn beside(engine: &str) -> Newest {
        Newest {
            engine: v(engine),
            published: None,
        }
    }

    /// The same, with this plugin version published.
    fn published(engine: &str, plugin: &str) -> Newest {
        Newest {
            engine: v(engine),
            published: Some(v(plugin)),
        }
    }

    fn claude_at(version: &str) -> String {
        format!(r#"{{"plugins":{{"linggen@linggen":[{{"version":"{version}"}}]}}}}"#)
    }

    fn antigravity_at(version: &str) -> String {
        format!(r#"{{"name":"linggen","version":"{version}"}}"#)
    }

    fn home(files: &[(&str, String)]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), files);
        dir
    }

    fn write(home: &Path, files: &[(&str, String)]) {
        for (path, text) in files {
            let at = home.join(path);
            std::fs::create_dir_all(at.parent().unwrap()).unwrap();
            std::fs::write(at, text).unwrap();
        }
    }

    /// Never downloads: records the hosts it was asked for, and — as the real
    /// installer would — puts `leaves` in their records, or fails.
    struct Fake {
        home: std::path::PathBuf,
        outcome: Result<Vec<(&'static str, String)>, String>,
        asked: Mutex<Vec<Vec<Host>>>,
    }

    impl Fake {
        fn new(home: &Path, outcome: Result<Vec<(&'static str, String)>, String>) -> Self {
            Fake {
                home: home.to_path_buf(),
                outcome,
                asked: Mutex::new(Vec::new()),
            }
        }
        fn asked(&self) -> Vec<Vec<Host>> {
            self.asked.lock().unwrap().clone()
        }
    }

    #[async_trait::async_trait]
    impl PluginInstaller for Fake {
        async fn install(&self, hosts: &[Host]) -> Result<(), String> {
            self.asked.lock().unwrap().push(hosts.to_vec());
            let files = self.outcome.clone()?;
            write(&self.home, &files);
            Ok(())
        }
    }

    #[tokio::test]
    async fn an_older_plugin_runs_the_installer_for_exactly_those_hosts() {
        let h = home(&[
            (CLAUDE, claude_at("2.7.0")),
            (ANTIGRAVITY, antigravity_at("3.0.0")),
        ]);
        let fake = Fake::new(h.path(), Ok(vec![(CLAUDE, claude_at("3.0.0"))]));
        let lines = update_lines(h.path(), beside("3.0.0"), &fake).await;
        assert_eq!(fake.asked(), vec![vec![Host::ClaudeCode]]);
        assert_eq!(
            lines,
            vec![
                "[plugin] Claude Code: v2.7.0 -> v3.0.0".to_string(),
                "[plugin] Restart Claude Code to load the new plugin.".to_string(),
            ]
        );
    }

    #[tokio::test]
    async fn equal_newer_or_no_plugin_says_nothing_and_runs_nothing() {
        let fake = |h: &tempfile::TempDir| Fake::new(h.path(), Err("must not run".into()));
        for files in [
            vec![(CLAUDE, claude_at("3.0.0"))],
            vec![
                (CLAUDE, claude_at("3.1.0")),
                (ANTIGRAVITY, antigravity_at("4.0.0")),
            ],
            vec![],
        ] {
            let h = home(&files);
            let f = fake(&h);
            assert!(update_lines(h.path(), beside("3.0.0"), &f).await.is_empty());
            assert!(f.asked().is_empty());
        }
    }

    #[tokio::test]
    async fn several_hosts_are_updated_in_one_run_and_the_retired_plugin_counts() {
        let h = home(&[
            (
                CLAUDE,
                r#"{"plugins":{"linggen@linggen-memory":[{"version":"1.7.26"}]}}"#.to_string(),
            ),
            (ANTIGRAVITY, antigravity_at("2.8.0")),
        ]);
        let fake = Fake::new(
            h.path(),
            Ok(vec![
                (CLAUDE, claude_at("3.0.0")),
                (ANTIGRAVITY, antigravity_at("3.0.0")),
            ]),
        );
        let lines = update_lines(h.path(), beside("3.0.0"), &fake).await;
        assert_eq!(
            fake.asked(),
            vec![vec![Host::ClaudeCode, Host::Antigravity]]
        );
        assert_eq!(
            lines[0],
            "[plugin] Claude Code: retired plugin v1.7.26 -> v3.0.0"
        );
        assert_eq!(lines[1], "[plugin] Antigravity: v2.8.0 -> v3.0.0");
        assert_eq!(
            lines[2],
            "[plugin] Restart Claude Code and Antigravity to load the new plugin."
        );
    }

    #[tokio::test]
    async fn a_failed_installer_is_one_line_with_the_command_to_run() {
        let h = home(&[
            (CLAUDE, claude_at("2.7.0")),
            (ANTIGRAVITY, antigravity_at("2.7.0")),
        ]);
        let fake = Fake::new(h.path(), Err("no network".into()));
        let lines = update_lines(h.path(), beside("3.0.0"), &fake).await;
        assert_eq!(
            lines,
            vec!["[plugin] Update failed for Claude Code and Antigravity; run: curl -fsSL https://linggen.dev/install-plugin.sh | bash -s -- --hosts claude,antigravity".to_string()]
        );
    }

    /// An installer that exits 0 yet leaves the record behind is not "updated".
    #[tokio::test]
    async fn a_host_that_did_not_change_is_not_called_updated() {
        let h = home(&[(CLAUDE, claude_at("2.7.0"))]);
        let fake = Fake::new(h.path(), Ok(vec![]));
        let lines = update_lines(h.path(), beside("3.0.0"), &fake).await;
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(
            lines[0].starts_with("[plugin] Claude Code: not updated; run: curl"),
            "{lines:?}"
        );
    }

    #[test]
    fn every_line_a_person_reads_is_twenty_words_or_fewer() {
        let all = [
            Host::ClaudeCode,
            Host::Codex,
            Host::Antigravity,
            Host::Cursor,
        ];
        let mut said = vec![
            format!(
                "[plugin] Update failed for {}; run: {}",
                names_of(&all, "and"),
                install_command(&all)
            ),
            format!("[plugin] Claude Code: retired plugin v1.7.26 -> v3.0.0"),
            format!(
                "[plugin] Restart {} to load the new plugin.",
                names_of(&all, "and")
            ),
            format!(
                "[plugin] Antigravity: not updated; run: {}",
                install_command(&[Host::Antigravity])
            ),
        ];
        let found = Found {
            host: Host::Antigravity,
            plugin: Plugin::At(v("2.0.0")),
            retired: Some("1.7.26".into()),
        };
        for in_bundle in [false, true] {
            said.extend(
                status_lines(&[found.clone()], beside("3.0.0"), in_bundle)
                    .into_iter()
                    .map(|l| format!("{}: {}", l.label, l.detail)),
            );
        }
        for line in said {
            assert!(line.split_whitespace().count() <= 20, "{line}");
        }
    }

    fn found(host: Host, plugin: Plugin, retired: Option<&str>) -> Found {
        Found {
            host,
            plugin,
            retired: retired.map(str::to_string),
        }
    }

    #[test]
    fn status_lists_hosts_with_a_plugin_and_not_the_rest() {
        let engine = beside("3.0.0");
        let all = [
            found(Host::ClaudeCode, Plugin::At(v("3.0.0")), None),
            found(Host::Codex, Plugin::None, None),
            found(Host::Antigravity, Plugin::At(v("2.8.0")), None),
        ];
        let lines = status_lines(&all, engine, false);
        assert_eq!(
            lines,
            vec![
                Line {
                    tone: Tone::Ok,
                    label: "Plugin [Claude Code]".into(),
                    detail: "v3.0.0, matches the engine".into()
                },
                Line {
                    tone: Tone::Warn,
                    label: "Plugin [Antigravity]".into(),
                    detail: "v2.8.0 is behind v3.0.0; run: ling update".into()
                },
            ]
        );
        let none: Vec<Found> = Host::ALL
            .iter()
            .map(|h| found(*h, Plugin::None, None))
            .collect();
        assert!(
            status_lines(&none, engine, false).is_empty(),
            "no host: no part at all"
        );
    }

    #[test]
    fn status_names_the_installer_inside_the_app_and_flags_the_retired_plugin() {
        let engine = beside("3.0.0");
        let lines = status_lines(
            &[found(Host::Codex, Plugin::None, Some("1.7.26"))],
            engine,
            true,
        );
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].tone, Tone::Warn);
        assert!(
            lines[0].detail.contains("retired") && lines[0].detail.contains("--hosts codex"),
            "{lines:?}"
        );
        assert!(!lines[0].detail.contains("ling update"));
        let unreadable = status_lines(
            &[found(Host::Codex, Plugin::Unreadable, None)],
            engine,
            false,
        );
        assert_eq!(unreadable[0].tone, Tone::Info);
        let newer = status_lines(
            &[found(Host::Codex, Plugin::At(v("3.2.0")), None)],
            engine,
            false,
        );
        assert_eq!(newer[0].tone, Tone::Ok);
    }

    /// Hanli 2026-12-22: a person on 3.2.0 was never told of 3.2.1.
    #[tokio::test]
    async fn a_newer_published_plugin_is_named_by_status_and_brought_by_update() {
        for engine in ["3.1.0", "3.2.0"] {
            let newest = published(engine, "3.2.1");
            let h = home(&[(CLAUDE, claude_at("3.2.0"))]);
            let lines = status_lines(&detect(h.path()), newest, false);
            assert_eq!(lines.len(), 1, "{lines:?}");
            assert_eq!(lines[0].tone, Tone::Warn);
            assert_eq!(lines[0].detail, "v3.2.0 is behind v3.2.1; run: ling update");

            let fake = Fake::new(h.path(), Ok(vec![(CLAUDE, claude_at("3.2.1"))]));
            let said = update_lines(h.path(), newest, &fake).await;
            assert_eq!(fake.asked(), vec![vec![Host::ClaudeCode]]);
            assert_eq!(said[0], "[plugin] Claude Code: v3.2.0 -> v3.2.1");

            let after = status_lines(&detect(h.path()), newest, false);
            assert_eq!(after[0].tone, Tone::Ok);
            assert_eq!(after[0].detail, "v3.2.1, the newest published");
        }
    }

    /// The installer brings the published plugin, so one that is not older
    /// than it is never replaced — a development engine beside it or not.
    #[tokio::test]
    async fn a_plugin_ahead_of_the_published_one_is_never_replaced() {
        for engine in ["3.2.0", "3.4.0"] {
            for (plugin, says) in [
                ("3.3.0", "v3.3.0, newer than the published v3.2.1"),
                ("3.2.1", "v3.2.1, the newest published"),
            ] {
                let newest = published(engine, "3.2.1");
                let h = home(&[(CLAUDE, claude_at(plugin))]);
                let fake = Fake::new(h.path(), Err("must not run".into()));
                assert!(update_lines(h.path(), newest, &fake).await.is_empty());
                assert!(fake.asked().is_empty());
                let lines = status_lines(&detect(h.path()), newest, false);
                assert_eq!((lines[0].tone, lines[0].detail.as_str()), (Tone::Ok, says));
            }
        }
    }
}
