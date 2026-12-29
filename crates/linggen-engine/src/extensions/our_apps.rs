//! Linggen's own apps (dj, cfo, …), as files of the engine's own release.
//!
//! A release carries `skills.json` — every app's name, description, file and
//! sha256 — and one zip per app (`scripts/pack-skills.sh` writes both). An
//! engine reads the list of its OWN version and no other, so an app and the
//! engine that runs it always belong together. This is the one place that
//! knows where our apps come from; other people's skills are installed from
//! their GitHub repositories by `marketplace.rs`.

use super::marketplace::{install_zip, validate_slug};
use crate::release::ReleaseSource;
use anyhow::{Context, Result};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::path::Path;
use std::time::Duration;

const LIST: &str = "skills.json";
const THIS: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Clone, Deserialize)]
pub struct OurApp {
    pub name: String,
    pub description: String,
    file: String,
    sha256: String,
}

#[derive(Deserialize)]
struct List {
    version: String,
    skills: Vec<OurApp>,
}

/// Our apps as this engine's own release lists them.
pub struct OurApps {
    source: ReleaseSource,
    client: reqwest::Client,
    pub apps: Vec<OurApp>,
}

impl OurApps {
    pub async fn read() -> Result<Self> {
        Self::read_from(ReleaseSource::from_env()).await
    }

    async fn read_from(source: ReleaseSource) -> Result<Self> {
        // No limit on the whole download: 灵境 is tens of megabytes. A read
        // that stops for a minute is the failure.
        let client = reqwest::Client::builder()
            .user_agent("linggen")
            .connect_timeout(crate::mirror::CONNECT_TIMEOUT)
            .read_timeout(Duration::from_secs(60))
            .build()
            .context("Failed to build HTTP client")?;
        let body = source
            .get(&client, &source.file_of(THIS, LIST))
            .await
            .with_context(|| format!("Linggen {THIS} has no app list to read"))?;
        let list: List = serde_json::from_slice(&body).context("The app list cannot be read")?;
        anyhow::ensure!(
            list.version == THIS,
            "The app list is for Linggen {}, not {THIS}",
            list.version
        );
        for app in &list.skills {
            validate_slug(&app.name)?;
        }
        Ok(Self {
            source,
            client,
            apps: list.skills,
        })
    }

    pub fn get(&self, name: &str) -> Option<&OurApp> {
        self.apps.iter().find(|a| a.name == name)
    }

    /// Download `app`, check it, and put it in `target_dir` in one swap; what
    /// is the person's there is carried over.
    pub async fn install(&self, app: &OurApp, target_dir: &Path) -> Result<()> {
        let bytes = self
            .source
            .get(&self.client, &self.source.file_of(THIS, &app.file))
            .await
            .with_context(|| format!("Failed to download {}", app.name))?;
        let got = crate::util::hex(Sha256::digest(&bytes));
        anyhow::ensure!(
            got.eq_ignore_ascii_case(app.sha256.trim()),
            "{} failed its integrity check (sha256 {got}, expected {})",
            app.name,
            app.sha256
        );
        let zip = tempfile::NamedTempFile::new().context("Failed to create temp file")?;
        std::fs::write(zip.path(), &bytes).context("Failed to write temp file")?;
        install_zip(zip.path(), &app.name, target_dir)
    }

    /// Every app, each into `<skills_dir>/<name>`: the names put in. One that
    /// fails is logged and does not stop the others; none at all is an error.
    pub async fn install_all(&self, skills_dir: &Path) -> Result<Vec<String>> {
        let mut installed = Vec::new();
        let mut failed = None;
        for app in &self.apps {
            match self.install(app, &skills_dir.join(&app.name)).await {
                Ok(()) => installed.push(app.name.clone()),
                Err(e) => {
                    tracing::warn!(app = %app.name, err = %format!("{e:#}"), "app not installed");
                    failed = Some(e);
                }
            }
        }
        match failed {
            Some(e) if installed.is_empty() => Err(e),
            _ => Ok(installed),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    fn zip_of(files: &[(&str, &str)]) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for (name, text) in files {
            zip.start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(text.as_bytes()).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }

    fn sha(bytes: &[u8]) -> String {
        crate::util::hex(Sha256::digest(bytes))
    }

    /// A release folder over HTTP: what a gate's mirror serves.
    fn release(files: Vec<(&'static str, Vec<u8>)>) -> ReleaseSource {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut head = Vec::new();
                let mut byte = [0u8; 1];
                while !head.ends_with(b"\r\n\r\n") && stream.read(&mut byte).unwrap_or(0) == 1 {
                    head.push(byte[0]);
                }
                let line = String::from_utf8_lossy(&head).to_string();
                let path = line.split(' ').nth(1).unwrap_or("").to_string();
                let found = files
                    .iter()
                    .find(|(name, _)| path == format!("/linggen/linggen/{name}"));
                let (status, body) = match found {
                    Some((_, body)) => ("200 OK", body.clone()),
                    None => ("404 Not Found", Vec::new()),
                };
                let head = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(&body);
            }
        });
        ReleaseSource::from_value(Some(&base))
    }

    fn list(version: &str, apps: &[(&str, &str)]) -> Vec<u8> {
        let skills: Vec<_> = apps
            .iter()
            .map(|(name, sha)| {
                serde_json::json!({ "name": name, "description": "d",
                    "file": format!("skill-{name}.zip"), "sha256": sha })
            })
            .collect();
        serde_json::to_vec(&serde_json::json!({ "version": version, "skills": skills })).unwrap()
    }

    #[tokio::test]
    async fn an_app_is_put_in_place_and_the_persons_files_stay() {
        let zip = zip_of(&[
            ("dj/SKILL.md", "---\nname: dj\ndescription: d\n---\nnew"),
            ("dj/scripts/a.sh", "a"),
        ]);
        let files = vec![
            ("skills.json", list(THIS, &[("dj", &sha(&zip))])),
            ("skill-dj.zip", zip),
        ];
        let ours = OurApps::read_from(release(files)).await.unwrap();
        let dir = tempfile::tempdir().unwrap();
        let dj = dir.path().join("dj");
        std::fs::create_dir_all(dj.join("data")).unwrap();
        std::fs::write(dj.join("SKILL.md"), "old").unwrap();
        std::fs::write(dj.join("data/mine.json"), "mine").unwrap();
        std::fs::write(dj.join("gone.js"), "an old file").unwrap();

        assert_eq!(ours.install_all(dir.path()).await.unwrap(), ["dj"]);
        assert!(std::fs::read_to_string(dj.join("SKILL.md"))
            .unwrap()
            .ends_with("new"));
        assert!(dj.join("scripts/a.sh").exists());
        assert_eq!(
            std::fs::read_to_string(dj.join("data/mine.json")).unwrap(),
            "mine"
        );
        assert!(!dj.join("gone.js").exists());
        assert!(ours.get("someone-elses").is_none());
    }

    #[tokio::test]
    async fn a_wrong_hash_is_refused_and_the_installed_app_stays() {
        let zip = zip_of(&[("dj/SKILL.md", "---\nname: dj\ndescription: d\n---\n")]);
        let files = vec![
            ("skills.json", list(THIS, &[("dj", &"0".repeat(64))])),
            ("skill-dj.zip", zip),
        ];
        let ours = OurApps::read_from(release(files)).await.unwrap();
        let dir = tempfile::tempdir().unwrap();
        let dj = dir.path().join("dj");
        std::fs::create_dir_all(&dj).unwrap();
        std::fs::write(dj.join("SKILL.md"), "old").unwrap();
        let err = ours.install_all(dir.path()).await.unwrap_err();
        assert!(format!("{err:#}").contains("integrity check"), "{err:#}");
        assert_eq!(std::fs::read_to_string(dj.join("SKILL.md")).unwrap(), "old");
    }

    #[tokio::test]
    async fn one_app_that_fails_does_not_stop_the_others() {
        let zip = zip_of(&[("dj/SKILL.md", "---\nname: dj\ndescription: d\n---\n")]);
        let files = vec![
            (
                "skills.json",
                list(THIS, &[("cfo", &"0".repeat(64)), ("dj", &sha(&zip))]),
            ),
            ("skill-dj.zip", zip),
        ];
        let ours = OurApps::read_from(release(files)).await.unwrap();
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(ours.install_all(dir.path()).await.unwrap(), ["dj"]);
        assert!(!dir.path().join("cfo").exists());
    }

    #[tokio::test]
    async fn another_versions_list_is_not_used() {
        let files = vec![("skills.json", list("0.0.1", &[]))];
        assert!(OurApps::read_from(release(files)).await.is_err());
        assert!(OurApps::read_from(release(vec![])).await.is_err());
    }
}
