//! The hosts Linggen has a plugin for, and what each one has on this machine.
//!
//! A person who installed Linggen from the command line has the plugin in
//! one or more coding hosts: Claude Code, Codex, Google Antigravity, Cursor.
//! This is
//! the one place that names those hosts, finds out whether each has the
//! Linggen plugin and at which version — by reading what the host itself
//! records — and says how the installer is run for them. `ling update`,
//! `ling status` / `ling doctor` and the old-plugin notice all ask here;
//! `structure_lock_tests.rs` fails if a second copy of a record path, the
//! installer's address or a host's wire word appears elsewhere.
//!
//! How a plugin is installed or updated is decided by the installer at
//! [`INSTALLER_URL`], not here: the engine only runs it, for the hosts it
//! found. A host that is not on the machine, or has no Linggen plugin, is
//! [`Plugin::None`] — never an error.

use std::fmt;
use std::path::{Path, PathBuf};

/// The installer, one script for every host (`--hosts <list>` picks them).
pub const INSTALLER_URL: &str = "https://linggen.dev/install-plugin.sh";

/// The Linggen plugin's id in a host's records: `<plugin>@<marketplace>`.
const PLUGIN_ID: &str = "linggen@linggen";
/// The retired plugin's id (the memory-only plugin before Linggen was one
/// program). Not the Linggen plugin: reported as old.
const RETIRED_ID: &str = "linggen@linggen-memory";

/// The hosts, a closed set: a new host is a new variant, and the compiler
/// finds every `match` that has to learn it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Host {
    ClaudeCode,
    Codex,
    Antigravity,
    Cursor,
}

impl Host {
    pub const ALL: [Host; 4] = [
        Host::ClaudeCode,
        Host::Codex,
        Host::Antigravity,
        Host::Cursor,
    ];

    /// As the person knows it.
    pub fn name(self) -> &'static str {
        match self {
            Host::ClaudeCode => "Claude Code",
            Host::Codex => "Codex",
            Host::Antigravity => "Antigravity",
            Host::Cursor => "Cursor",
        }
    }

    /// The word the installer's `--hosts` takes.
    pub fn installer_word(self) -> &'static str {
        match self {
            Host::ClaudeCode => "claude",
            Host::Codex => "codex",
            Host::Antigravity => "antigravity",
            Host::Cursor => "cursor",
        }
    }

    /// The key the old-plugin sightings are stored under. Kept as written
    /// by earlier builds, so a stored sighting still finds its host.
    pub fn sighting_key(self) -> &'static str {
        match self {
            Host::ClaudeCode => "claude-code",
            Host::Codex => "codex",
            Host::Antigravity => "antigravity",
            Host::Cursor => "cursor",
        }
    }

    pub fn from_sighting_key(key: &str) -> Option<Host> {
        Host::ALL.into_iter().find(|h| h.sighting_key() == key)
    }

    /// Which host a client's own name (an MCP `clientInfo.name`, a
    /// User-Agent) says it is.
    pub fn from_client(client: &str) -> Option<Host> {
        let said = client.to_ascii_lowercase();
        if said.contains("claude") {
            Some(Host::ClaudeCode)
        } else if said.contains("codex") {
            Some(Host::Codex)
        } else if said.contains("antigravity") {
            Some(Host::Antigravity)
        } else if said.contains("cursor") {
            Some(Host::Cursor)
        } else {
            None
        }
    }
}

/// `Claude Code`, `Claude Code and Codex`, `Claude Code, Codex and
/// Antigravity` — `last` is the word before the final name (`and`, `or`).
pub fn names_of(hosts: &[Host], last: &str) -> String {
    let names: Vec<&str> = hosts.iter().map(|h| h.name()).collect();
    match names.split_last() {
        None => String::new(),
        Some((only, [])) => only.to_string(),
        Some((tail, head)) => format!("{} {last} {tail}", head.join(", ")),
    }
}

/// What a person runs to install or update the plugin: the installer, for
/// `hosts` (or, with none named, whatever it finds).
pub fn install_command(hosts: &[Host]) -> String {
    let base = format!("curl -fsSL {INSTALLER_URL} | bash");
    if hosts.is_empty() {
        return base;
    }
    let words: Vec<&str> = hosts.iter().map(|h| h.installer_word()).collect();
    format!("{base} -s -- --hosts {}", words.join(","))
}

/// A released version: three numbers (`3.0.0`, or `v3.0.0` as the plugin's
/// VERSION file writes it).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version([u64; 3]);

impl Version {
    pub fn parse(text: &str) -> Option<Version> {
        let plain = text.trim().trim_start_matches('v');
        crate::provider::models::chatgpt_catalog::parse_version(plain).map(Version)
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.0[0], self.0[1], self.0[2])
    }
}

/// The Linggen plugin in one host.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Plugin {
    /// Not on this host (or the host is not on this machine).
    None,
    At(Version),
    /// The host's record names the plugin but its version cannot be read.
    Unreadable,
}

/// What an installed plugin is compared with: the engine beside it, and the
/// version published now when that is known (`cli::published_plugin`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Newest {
    pub engine: Version,
    /// `None`: not known (offline, and nothing remembered).
    pub published: Option<Version>,
}

impl Newest {
    /// The version the installer would bring: the published one; not known,
    /// the engine's own, which was released with a plugin of its version. A
    /// development engine is ahead of anything published, so it does not
    /// raise this — the installer would put an older plugin in.
    pub fn version(self) -> Version {
        self.published.unwrap_or(self.engine)
    }
}

/// What one host has of Linggen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub host: Host,
    pub plugin: Plugin,
    /// The retired `linggen@linggen-memory` plugin is also there: its
    /// version as the host wrote it (`?` when it wrote none).
    pub retired: Option<String>,
}

impl Found {
    /// Whether the installer should run for this host: the plugin is older
    /// than what the installer would bring ([`Newest::version`]), or only the
    /// retired plugin is there. A plugin of that version or newer (a
    /// development checkout), no plugin, or one whose version cannot be
    /// read, is left alone.
    pub fn needs_update(&self, newest: Newest) -> bool {
        match self.plugin {
            Plugin::At(v) => v < newest.version(),
            Plugin::None => self.retired.is_some(),
            Plugin::Unreadable => false,
        }
    }
}

/// The hosts whose plugin needs the installer, in `Host::ALL` order.
pub fn needing_update(found: &[Found], newest: Newest) -> Vec<Host> {
    found
        .iter()
        .filter(|f| f.needs_update(newest))
        .map(|f| f.host)
        .collect()
}

/// The person's home folder, where the hosts keep their records.
pub fn home() -> Option<PathBuf> {
    dirs::home_dir()
}

/// What each host has, under this person's home folder.
pub fn detect_here() -> Vec<Found> {
    home().map_or_else(Vec::new, |home| detect(&home))
}

/// What each host has, read from the files each host keeps under `home`.
/// One entry per host, in `Host::ALL` order, whether or not it has the
/// plugin.
pub fn detect(home: &Path) -> Vec<Found> {
    Host::ALL
        .into_iter()
        .map(|host| detect_host(host, home))
        .collect()
}

fn detect_host(host: Host, home: &Path) -> Found {
    match host {
        Host::ClaudeCode => claude_code(home),
        Host::Codex => codex(home),
        Host::Antigravity => antigravity(home),
        Host::Cursor => cursor(home),
    }
}

fn none(host: Host) -> Found {
    Found {
        host,
        plugin: Plugin::None,
        retired: None,
    }
}

/// Claude Code: `~/.claude/plugins/installed_plugins.json`, plugin id →
/// one entry per scope, each with its `version`.
fn claude_code(home: &Path) -> Found {
    let record = home.join(".claude/plugins/installed_plugins.json");
    let Some(doc) = std::fs::read_to_string(record)
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
    else {
        return none(Host::ClaudeCode);
    };
    let entries = |id: &str| -> Vec<Option<String>> {
        doc["plugins"][id]
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|e| e["version"].as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default()
    };
    let installed = entries(PLUGIN_ID);
    let plugin = if installed.is_empty() {
        Plugin::None
    } else {
        // The newest entry: a stale copy in another scope does not hold the
        // person back, and does not make every update look unfinished.
        let newest = installed
            .iter()
            .flatten()
            .filter_map(|v| Version::parse(v))
            .max();
        newest.map_or(Plugin::Unreadable, Plugin::At)
    };
    let retired = entries(RETIRED_ID)
        .first()
        .map(|v| v.clone().unwrap_or_else(|| "?".into()));
    Found {
        host: Host::ClaudeCode,
        plugin,
        retired,
    }
}

/// Codex: the plugin is recorded as a `[plugins."linggen@linggen"]` table in
/// `~/.codex/config.toml`; its files are cached under
/// `~/.codex/plugins/cache/<marketplace>/<plugin>/<version>/`, and the
/// version is the folder's name. (Parsed, not searched for: `hooks.state`
/// keys name the retired plugin long after it was removed.)
fn codex(home: &Path) -> Found {
    let codex = home.join(".codex");
    let Some(config) = std::fs::read_to_string(codex.join("config.toml"))
        .ok()
        .and_then(|t| t.parse::<toml::Table>().ok())
    else {
        return none(Host::Codex);
    };
    let recorded = |id: &str| config.get("plugins").and_then(|p| p.get(id)).is_some();
    let cached = |id: &str| -> Option<Version> {
        let (plugin, marketplace) = id.split_once('@')?;
        let dir = codex.join("plugins/cache").join(marketplace).join(plugin);
        let names = std::fs::read_dir(dir).ok()?;
        names
            .flatten()
            .filter_map(|e| Version::parse(&e.file_name().to_string_lossy()))
            .max()
    };
    let plugin = match (recorded(PLUGIN_ID), cached(PLUGIN_ID)) {
        (false, _) => Plugin::None,
        (true, Some(v)) => Plugin::At(v),
        (true, None) => Plugin::Unreadable,
    };
    let retired = recorded(RETIRED_ID)
        .then(|| cached(RETIRED_ID).map_or_else(|| "?".to_string(), |v| v.to_string()));
    Found {
        host: Host::Codex,
        plugin,
        retired,
    }
}

/// Cursor: the hook is staged as a folder, with its `plugin.json`, under
/// `~/.cursor/linggen/`. `hooks.json` beside it points at the hook.
fn cursor(home: &Path) -> Found {
    let manifest: PathBuf = home.join(".cursor/linggen/plugin.json");
    let Some(doc) = std::fs::read_to_string(manifest)
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
    else {
        return none(Host::Cursor);
    };
    let plugin = match doc["version"].as_str().and_then(Version::parse) {
        Some(v) => Plugin::At(v),
        None => Plugin::Unreadable,
    };
    Found {
        host: Host::Cursor,
        plugin,
        retired: None,
    }
}

/// Antigravity: the plugin is staged as a folder, with its `plugin.json`,
/// under `~/.gemini/config/plugins/linggen/`.
fn antigravity(home: &Path) -> Found {
    let manifest: PathBuf = home.join(".gemini/config/plugins/linggen/plugin.json");
    let Some(doc) = std::fs::read_to_string(manifest)
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
    else {
        return none(Host::Antigravity);
    };
    let plugin = match doc["version"].as_str().and_then(Version::parse) {
        Some(v) => Plugin::At(v),
        None => Plugin::Unreadable,
    };
    Found {
        host: Host::Antigravity,
        plugin,
        retired: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A home folder holding `files` (path under home → text).
    fn home(files: &[(&str, &str)]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for (path, text) in files {
            let at = dir.path().join(path);
            std::fs::create_dir_all(at.parent().unwrap()).unwrap();
            std::fs::write(at, text).unwrap();
        }
        dir
    }

    fn of(home: &tempfile::TempDir, host: Host) -> Found {
        detect(home.path())
            .into_iter()
            .find(|f| f.host == host)
            .unwrap()
    }

    fn v(text: &str) -> Version {
        Version::parse(text).unwrap()
    }

    const CLAUDE_FILE: &str = ".claude/plugins/installed_plugins.json";

    #[test]
    fn a_machine_with_no_host_has_no_plugin_anywhere() {
        let empty = home(&[]);
        let all = detect(empty.path());
        assert_eq!(all.iter().map(|f| f.host).collect::<Vec<_>>(), Host::ALL);
        assert!(all
            .iter()
            .all(|f| f.plugin == Plugin::None && f.retired.is_none()));
    }

    #[test]
    fn claude_code_with_the_plugin_at_a_version() {
        let h = home(&[(
            CLAUDE_FILE,
            r#"{"version":2,"plugins":{
                "stripe@claude-plugins-official":[{"scope":"user","version":"0.11.17"}],
                "linggen@linggen":[{"scope":"user","version":"2.7.0"}]}}"#,
        )]);
        let f = of(&h, Host::ClaudeCode);
        assert_eq!(f.plugin, Plugin::At(v("2.7.0")));
        assert_eq!(f.retired, None);
    }

    #[test]
    fn claude_code_without_the_plugin_or_without_the_record() {
        let others = home(&[(CLAUDE_FILE, r#"{"plugins":{"x@y":[{"version":"1.0.0"}]}}"#)]);
        assert_eq!(of(&others, Host::ClaudeCode).plugin, Plugin::None);
        let emptied = home(&[(CLAUDE_FILE, r#"{"plugins":{"linggen@linggen":[]}}"#)]);
        assert_eq!(of(&emptied, Host::ClaudeCode).plugin, Plugin::None);
    }

    /// This machine's own shape: the plugin and the retired one together.
    #[test]
    fn the_retired_plugin_is_old_not_the_linggen_plugin() {
        let only_retired = home(&[(
            CLAUDE_FILE,
            r#"{"plugins":{"linggen@linggen-memory":[{"version":"1.7.26"}]}}"#,
        )]);
        let f = of(&only_retired, Host::ClaudeCode);
        assert_eq!(
            (f.plugin, f.retired.as_deref()),
            (Plugin::None, Some("1.7.26"))
        );

        let both = home(&[(
            CLAUDE_FILE,
            r#"{"plugins":{"linggen@linggen":[{"version":"3.0.0"}],
                "linggen@linggen-memory":[{"version":"1.7.26"}]}}"#,
        )]);
        let f = of(&both, Host::ClaudeCode);
        assert_eq!(
            (f.plugin, f.retired.as_deref()),
            (Plugin::At(v("3.0.0")), Some("1.7.26"))
        );
    }

    #[test]
    fn a_malformed_record_is_never_an_error() {
        let broken = home(&[(CLAUDE_FILE, "{not json")]);
        assert_eq!(of(&broken, Host::ClaudeCode).plugin, Plugin::None);
        let no_version = home(&[(
            CLAUDE_FILE,
            r#"{"plugins":{"linggen@linggen":[{"scope":"user"}]}}"#,
        )]);
        assert_eq!(of(&no_version, Host::ClaudeCode).plugin, Plugin::Unreadable);
        let odd_version = home(&[(
            CLAUDE_FILE,
            r#"{"plugins":{"linggen@linggen":[{"version":"main"}]}}"#,
        )]);
        assert_eq!(
            of(&odd_version, Host::ClaudeCode).plugin,
            Plugin::Unreadable
        );
        let bad_toml = home(&[(
            ".codex/config.toml",
            "[plugins.\"linggen@linggen\"\nenabled",
        )]);
        assert_eq!(of(&bad_toml, Host::Codex).plugin, Plugin::None);
        let bad_manifest = home(&[(".gemini/config/plugins/linggen/plugin.json", "oops")]);
        assert_eq!(of(&bad_manifest, Host::Antigravity).plugin, Plugin::None);
    }

    #[test]
    fn the_newest_scope_is_the_plugins_version() {
        let h = home(&[(
            CLAUDE_FILE,
            r#"{"plugins":{"linggen@linggen":[{"version":"2.7.0"},{"version":"3.0.0"}]}}"#,
        )]);
        assert_eq!(of(&h, Host::ClaudeCode).plugin, Plugin::At(v("3.0.0")));
    }

    #[test]
    fn codex_reads_its_config_and_its_cache() {
        let h = home(&[
            (
                ".codex/config.toml",
                "[plugins.\"linggen@linggen\"]\nenabled = true\n",
            ),
            (
                ".codex/plugins/cache/linggen/linggen/2.8.0/.codex-plugin/plugin.json",
                "{}",
            ),
            (
                ".codex/plugins/cache/linggen/linggen/2.9.0/.codex-plugin/plugin.json",
                "{}",
            ),
        ]);
        assert_eq!(of(&h, Host::Codex).plugin, Plugin::At(v("2.9.0")));
    }

    /// The trap on this machine: `hooks.state` keys name the retired plugin
    /// though it is gone, and the cache folder is empty.
    #[test]
    fn codex_hook_state_is_not_a_plugin() {
        let h = home(&[(
            ".codex/config.toml",
            "[hooks.state.\"linggen@linggen-memory:hooks/codex.hooks.json:session_start:0:0\"]\ntrusted_hash = \"x\"\n",
        )]);
        let f = of(&h, Host::Codex);
        assert_eq!((f.plugin, f.retired), (Plugin::None, None));
    }

    #[test]
    fn codex_retired_and_unreadable() {
        let retired = home(&[
            (
                ".codex/config.toml",
                "[plugins.\"linggen@linggen-memory\"]\nenabled = true\n",
            ),
            (".codex/plugins/cache/linggen-memory/linggen/1.7.26/x", ""),
        ]);
        let f = of(&retired, Host::Codex);
        assert_eq!(
            (f.plugin, f.retired.as_deref()),
            (Plugin::None, Some("1.7.26"))
        );
        let uncached = home(&[(
            ".codex/config.toml",
            "[plugins.\"linggen@linggen\"]\nenabled = true\n",
        )]);
        assert_eq!(of(&uncached, Host::Codex).plugin, Plugin::Unreadable);
    }

    #[test]
    fn cursor_reads_the_staged_manifest() {
        let h = home(&[(
            ".cursor/linggen/plugin.json",
            r#"{"name":"linggen","version":"3.2.0"}"#,
        )]);
        assert_eq!(of(&h, Host::Cursor).plugin, Plugin::At(v("3.2.0")));
        let unversioned = home(&[(".cursor/linggen/plugin.json", r#"{"name":"linggen"}"#)]);
        assert_eq!(of(&unversioned, Host::Cursor).plugin, Plugin::Unreadable);
    }

    #[test]
    fn antigravity_reads_the_staged_manifest() {
        let h = home(&[(
            ".gemini/config/plugins/linggen/plugin.json",
            r#"{"name":"linggen","version":"2.8.0"}"#,
        )]);
        assert_eq!(of(&h, Host::Antigravity).plugin, Plugin::At(v("2.8.0")));
        let unversioned = home(&[(
            ".gemini/config/plugins/linggen/plugin.json",
            r#"{"name":"linggen"}"#,
        )]);
        assert_eq!(
            of(&unversioned, Host::Antigravity).plugin,
            Plugin::Unreadable
        );
    }

    #[test]
    fn only_an_older_plugin_or_the_retired_one_needs_the_installer() {
        let engine = Newest {
            engine: v("3.0.0"),
            published: None,
        };
        let found = |plugin, retired: Option<&str>| Found {
            host: Host::Codex,
            plugin,
            retired: retired.map(str::to_string),
        };
        assert!(found(Plugin::At(v("2.7.0")), None).needs_update(engine));
        assert!(!found(Plugin::At(v("3.0.0")), None).needs_update(engine));
        assert!(!found(Plugin::At(v("3.1.0")), None).needs_update(engine));
        assert!(!found(Plugin::None, None).needs_update(engine));
        assert!(found(Plugin::None, Some("1.7.26")).needs_update(engine));
        assert!(!found(Plugin::Unreadable, None).needs_update(engine));
        // The published version decides when it is known, either way.
        let published = |p| Newest {
            engine: v("3.2.0"),
            published: Some(v(p)),
        };
        let at = |p| found(Plugin::At(v(p)), None);
        assert!(at("3.2.0").needs_update(published("3.2.1")));
        assert!(!at("3.2.1").needs_update(published("3.2.1")));
        assert!(!at("3.1.9").needs_update(published("3.1.0")), "never down");
        assert!(v("2.10.0") > v("2.9.0"), "versions compare as numbers");
    }

    #[test]
    fn the_hosts_have_one_set_of_words() {
        assert_eq!(
            Host::from_client("claude-code/2.1.4 (cli)"),
            Some(Host::ClaudeCode)
        );
        assert_eq!(Host::from_client("codex_cli_rs/0.167.0"), Some(Host::Codex));
        assert_eq!(Host::from_client("curl/8.7.1"), None);
        for host in Host::ALL {
            assert_eq!(Host::from_sighting_key(host.sighting_key()), Some(host));
        }
        assert_eq!(
            names_of(&Host::ALL, "and"),
            "Claude Code, Codex, Antigravity and Cursor"
        );
        assert_eq!(names_of(&[Host::Codex], "or"), "Codex");
        assert_eq!(
            install_command(&[Host::ClaudeCode, Host::Codex]),
            "curl -fsSL https://linggen.dev/install-plugin.sh | bash -s -- --hosts claude,codex"
        );
        assert_eq!(
            install_command(&[]),
            "curl -fsSL https://linggen.dev/install-plugin.sh | bash"
        );
    }
}
