//! Which plugin version is published: what the plugin installer would bring
//! to this machine now. Asked of the network at most once in 24 hours (and
//! once more after the engine itself changes version, since a release carries
//! a plugin); the answer is kept in `~/.linggen/cache/plugin-latest.json`.
//!
//! Offline, or with GitHub and its mirror not answering, nothing is said and
//! nothing is recorded: the caller compares with the engine's own version.
//! The request names nothing about the machine or the person.
//!
//! What a plugin is compared with is decided by `host_plugins::Newest`, not
//! here.

use super::self_update::ReleaseSource;
use crate::host_plugins::{Newest, Version};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// How long an answer is used before asking again.
const FRESH: Duration = Duration::from_secs(24 * 3600);
/// The whole lookup, mirror included. A person is waiting for `ling status`.
const LOOKUP_TIMEOUT: Duration = Duration::from_secs(4);
/// Short enough that a blocked GitHub leaves time for the mirror.
const CONNECT_TIMEOUT: Duration = Duration::from_millis(1500);

/// The hosts' marketplace is this repo's main branch (release-install.md § 1).
const MARKETPLACE_VERSION_URL: &str =
    "https://raw.githubusercontent.com/linggen/linggen/main/plugins/linggen/VERSION";

/// Where the installer takes the plugin from. It decides this itself
/// (`install-plugin.sh`, `has_git` and `BUNDLE`); the two must agree, or a
/// person is told of a version the installer cannot bring.
#[derive(Clone, Debug, PartialEq)]
enum Source {
    /// With git: the marketplace.
    Marketplace(String),
    /// Without git, or with a release override: the bundle on the release
    /// this manifest describes, which carries at least its version.
    Release(String),
}

impl Source {
    fn here() -> Source {
        let release = ReleaseSource::from_env();
        if release == ReleaseSource::GitHub && has_git() {
            Source::Marketplace(MARKETPLACE_VERSION_URL.to_string())
        } else {
            Source::Release(release.manifest_url())
        }
    }

    fn url(&self) -> &str {
        match self {
            Source::Marketplace(url) | Source::Release(url) => url,
        }
    }

    fn read(&self, body: &[u8]) -> Option<Version> {
        match self {
            Source::Marketplace(_) => Version::parse(std::str::from_utf8(body).ok()?),
            Source::Release(_) => {
                let manifest: serde_json::Value = serde_json::from_slice(body).ok()?;
                Version::parse(manifest["version"].as_str()?)
            }
        }
    }
}

/// A working git, never the macOS stub: `/usr/bin/git` without developer
/// tools opens an install dialog when run, so it is looked for, not run.
fn has_git() -> bool {
    let home = dirs::home_dir().unwrap_or_default();
    let mut dirs = vec![
        home.join(".local/bin"),
        home.join(".claude/local"),
        PathBuf::from("/usr/local/bin"),
        PathBuf::from("/opt/homebrew/bin"),
    ];
    dirs.extend(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    ));
    let Some(git) = dirs.iter().map(|d| d.join("git")).find(|g| g.is_file()) else {
        return false;
    };
    if !cfg!(target_os = "macos") || git != Path::new("/usr/bin/git") {
        return true;
    }
    std::process::Command::new("xcode-select")
        .arg("-p")
        .output()
        .ok()
        .filter(|out| out.status.success())
        .is_some_and(|out| {
            let tools = String::from_utf8_lossy(&out.stdout).trim().to_string();
            Path::new(&tools).join("usr/bin/git").is_file()
        })
}

/// The last answer, and what it was an answer to.
#[derive(Debug, Serialize, Deserialize)]
struct Kept {
    url: String,
    version: String,
    /// The engine it was asked for: a new engine asks again.
    engine: String,
    /// Unix seconds.
    checked_at: u64,
}

/// What an installed plugin is compared with on this machine, for an engine
/// at `engine`.
pub async fn newest(engine: Version) -> Newest {
    let cache = crate::paths::linggen_home().join("cache/plugin-latest.json");
    newest_from(&Source::here(), &cache, engine, SystemTime::now()).await
}

async fn newest_from(source: &Source, cache: &Path, engine: Version, now: SystemTime) -> Newest {
    Newest {
        engine,
        published: published(source, cache, engine, now).await,
    }
}

async fn published(
    source: &Source,
    cache: &Path,
    engine: Version,
    now: SystemTime,
) -> Option<Version> {
    let now = now.duration_since(UNIX_EPOCH).ok()?.as_secs();
    let kept = std::fs::read(cache)
        .ok()
        .and_then(|text| serde_json::from_slice::<Kept>(&text).ok())
        .filter(|k| k.url == source.url());
    let known = kept.as_ref().and_then(|k| Version::parse(&k.version));
    let fresh = kept.as_ref().is_some_and(|k| {
        // A time ahead of the clock (it was set back) is not fresh forever.
        let age = now.checked_sub(k.checked_at);
        k.engine == engine.to_string() && age.is_some_and(|age| age < FRESH.as_secs())
    });
    if let (true, Some(known)) = (fresh, known) {
        return Some(known);
    }
    let Some(version) = look_up(source).await else {
        // Published versions only go up, so an old answer still tells of a
        // newer plugin; one behind the engine tells nothing.
        return known.filter(|v| *v >= engine);
    };
    let kept = Kept {
        url: source.url().to_string(),
        version: version.to_string(),
        engine: engine.to_string(),
        checked_at: now,
    };
    keep(cache, &kept);
    Some(version)
}

/// Not kept is only asked again: never an error.
fn keep(cache: &Path, kept: &Kept) {
    if let (Some(dir), Ok(text)) = (cache.parent(), serde_json::to_vec(kept)) {
        let _ = std::fs::create_dir_all(dir);
        let _ = crate::state_fs::devices::write_atomic(cache, &text);
    }
}

async fn look_up(source: &Source) -> Option<Version> {
    let client = reqwest::Client::builder()
        .user_agent("linggen")
        .connect_timeout(CONNECT_TIMEOUT)
        .build()
        .ok()?;
    let get = crate::mirror::get_bytes(&client, source.url());
    let body = tokio::time::timeout(LOOKUP_TIMEOUT, get).await.ok()?.ok()?;
    source.read(&body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::sync::{Arc, Mutex};

    fn v(text: &str) -> Version {
        Version::parse(text).unwrap()
    }

    fn at(secs: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(1_800_000_000 + secs)
    }

    /// Answers every request with the current body, and keeps the requests.
    struct Published {
        url: String,
        body: Arc<Mutex<String>>,
        asked: Arc<Mutex<Vec<String>>>,
    }

    impl Published {
        fn at(version: &str) -> Published {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}/VERSION", listener.local_addr().unwrap());
            let body = Arc::new(Mutex::new(version.to_string()));
            let asked = Arc::new(Mutex::new(Vec::new()));
            let (says, log) = (body.clone(), asked.clone());
            std::thread::spawn(move || {
                for stream in listener.incoming() {
                    let Ok(mut s) = stream else { continue };
                    let mut buf = [0u8; 4096];
                    let n = s.read(&mut buf).unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]).to_string();
                    log.lock().unwrap().push(req);
                    let body = says.lock().unwrap().clone();
                    let _ = write!(
                        s,
                        "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                        body.len()
                    );
                }
            });
            Published { url, body, asked }
        }
        fn source(&self) -> Source {
            Source::Marketplace(self.url.clone())
        }
        fn says(&self, version: &str) {
            *self.body.lock().unwrap() = version.to_string();
        }
        fn asked(&self) -> usize {
            self.asked.lock().unwrap().len()
        }
    }

    /// An address nothing listens at.
    fn offline() -> Source {
        let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = free.local_addr().unwrap().port();
        Source::Marketplace(format!("http://127.0.0.1:{port}/VERSION"))
    }

    #[tokio::test]
    async fn the_network_is_asked_once_a_day_and_after_an_engine_update() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("cache/plugin-latest.json");
        let web = Published::at("v3.2.1\n");
        let ask = |engine, secs| published_at(&web, &cache, engine, secs);

        assert_eq!(ask("3.2.0", 0).await, Some(v("3.2.1")));
        web.says("v3.2.2\n");
        assert_eq!(
            ask("3.2.0", 86_399).await,
            Some(v("3.2.1")),
            "from the cache"
        );
        assert_eq!(web.asked(), 1);
        assert_eq!(ask("3.2.0", 86_400).await, Some(v("3.2.2")), "a day later");
        assert_eq!(web.asked(), 2);
        web.says("v3.3.0\n");
        assert_eq!(ask("3.3.0", 86_401).await, Some(v("3.3.0")), "a new engine");
        assert_eq!(web.asked(), 3);
        // The clock set back: not fresh forever.
        assert_eq!(ask("3.3.0", 0).await, Some(v("3.3.0")));
        assert_eq!(web.asked(), 4);
    }

    async fn published_at(
        web: &Published,
        cache: &Path,
        engine: &str,
        secs: u64,
    ) -> Option<Version> {
        published(&web.source(), cache, v(engine), at(secs)).await
    }

    #[tokio::test]
    async fn the_request_says_nothing_about_the_machine() {
        let dir = tempfile::tempdir().unwrap();
        let web = Published::at("v3.2.1");
        published_at(&web, &dir.path().join("c.json"), "3.2.0", 0).await;
        let req = web.asked.lock().unwrap()[0].to_ascii_lowercase();
        let mut lines: Vec<&str> = req.lines().filter(|l| !l.is_empty()).collect();
        lines.retain(|l| !l.starts_with("host: "));
        lines.sort();
        assert_eq!(
            lines,
            [
                "accept-encoding: gzip",
                "accept: */*",
                "get /version http/1.1",
                "user-agent: linggen"
            ]
        );
    }

    #[tokio::test]
    async fn offline_is_quick_silent_and_recorded_nowhere() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("plugin-latest.json");
        let started = std::time::Instant::now();
        let newest = newest_from(&offline(), &cache, v("3.2.0"), at(0)).await;
        assert_eq!(newest.published, None);
        assert!(started.elapsed() < LOOKUP_TIMEOUT + Duration::from_secs(1));
        assert!(!cache.exists(), "asked again next time");
    }

    /// Offline, an old answer still tells of a newer plugin; one behind the
    /// engine tells nothing.
    #[tokio::test]
    async fn offline_an_old_answer_is_used_only_when_it_is_not_behind_the_engine() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("plugin-latest.json");
        let gone = offline();
        keep(
            &cache,
            &Kept {
                url: gone.url().to_string(),
                version: "3.2.1".into(),
                engine: "3.2.0".into(),
                checked_at: 1_800_000_000,
            },
        );
        let later = at(3 * 86_400);
        assert_eq!(
            published(&gone, &cache, v("3.2.0"), later).await,
            Some(v("3.2.1"))
        );
        assert_eq!(published(&gone, &cache, v("3.3.0"), later).await, None);
        // Kept for another address (a release override): not this one's.
        assert_eq!(published(&offline(), &cache, v("3.2.0"), at(1)).await, None);
    }

    #[tokio::test]
    async fn an_answer_that_is_no_version_or_never_comes_is_no_answer() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("plugin-latest.json");
        let web = Published::at("<html>sign in to the Wi-Fi</html>");
        assert_eq!(published_at(&web, &cache, "3.2.0", 0).await, None);
        assert!(!cache.exists());

        // Accepts and says nothing.
        let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/VERSION", silent.local_addr().unwrap());
        let started = std::time::Instant::now();
        assert_eq!(
            published(&Source::Marketplace(url), &cache, v("3.2.0"), at(0)).await,
            None
        );
        assert!(started.elapsed() < LOOKUP_TIMEOUT + Duration::from_secs(1));
    }

    #[test]
    fn a_release_manifest_and_a_version_file_are_both_read() {
        let release = Source::Release(String::new());
        assert_eq!(
            release.read(br#"{"version":"3.2.0","assets":[]}"#),
            Some(v("3.2.0"))
        );
        assert_eq!(release.read(b"v3.2.0"), None);
        let marketplace = Source::Marketplace(String::new());
        assert_eq!(marketplace.read(b"v3.2.1\n"), Some(v("3.2.1")));
        // The file asked for is the one this repo publishes.
        let ours = include_str!("../../plugins/linggen/VERSION");
        assert!(marketplace.read(ours.as_bytes()).is_some(), "{ours}");
        assert!(MARKETPLACE_VERSION_URL.ends_with("/main/plugins/linggen/VERSION"));
        assert!(crate::mirror::mirror_url(MARKETPLACE_VERSION_URL).is_some());
    }
}
