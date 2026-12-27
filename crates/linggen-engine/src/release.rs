//! Where the files of a Linggen release come from: GitHub, with linggen.dev's
//! `/dl` mirror as fallback, or — when `LINGGEN_RELEASE_BASE` is set — one
//! override base laid out as `<base>/<owner>/<repo>/<asset>` (the release
//! gate's local mirror of a draft). `ling update` and Linggen's own apps
//! (`extensions/our_apps.rs`) both ask here.

use anyhow::Result;

/// Env var naming a release mirror that replaces GitHub for every
/// installer and updater (see doc/cli.md § Release override).
pub const RELEASE_BASE_ENV: &str = "LINGGEN_RELEASE_BASE";

const REPO: &str = "linggen/linggen";

/// Where release files come from.
#[derive(Clone, Debug, PartialEq)]
pub enum ReleaseSource {
    /// GitHub, linggen.dev `/dl` when GitHub is unreachable.
    GitHub,
    /// `LINGGEN_RELEASE_BASE`: `<base>/<owner>/<repo>/<asset>`, nothing else.
    Override(String),
}

impl ReleaseSource {
    pub fn from_env() -> Self {
        Self::from_value(std::env::var(RELEASE_BASE_ENV).ok().as_deref())
    }

    pub fn from_value(value: Option<&str>) -> Self {
        match value.map(|v| v.trim().trim_end_matches('/')) {
            Some(base) if !base.is_empty() => Self::Override(base.to_string()),
            _ => Self::GitHub,
        }
    }

    /// The latest release's manifest.
    pub fn manifest_url(&self) -> String {
        match self {
            Self::GitHub => {
                format!("https://github.com/{REPO}/releases/latest/download/manifest.json")
            }
            Self::Override(base) => format!("{base}/{REPO}/manifest.json"),
        }
    }

    /// The manifest's asset URL points at GitHub; an override serves the
    /// same file name from its own directory.
    pub fn asset_url(&self, url: &str) -> String {
        match self {
            Self::GitHub => url.to_string(),
            Self::Override(base) => {
                let name = url.rsplit('/').next().unwrap_or(url);
                format!("{base}/{REPO}/{name}")
            }
        }
    }

    /// One file of the release `version`. An override holds one release.
    pub fn file_of(&self, version: &str, file: &str) -> String {
        self.asset_url(&format!(
            "https://github.com/{REPO}/releases/download/{version}/{file}"
        ))
    }

    pub fn is_override(&self) -> bool {
        matches!(self, Self::Override(_))
    }

    pub async fn get(&self, client: &reqwest::Client, url: &str) -> Result<Vec<u8>> {
        if !self.is_override() {
            return crate::mirror::get_bytes(client, url).await;
        }
        let resp = client.get(url).send().await?;
        if !resp.status().is_success() {
            anyhow::bail!("{url}: HTTP {}", resp.status());
        }
        Ok(resp.bytes().await?.to_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_of_a_version_is_asked_by_that_version() {
        let url = ReleaseSource::GitHub.file_of("3.3.0", "skills.json");
        assert_eq!(
            url,
            "https://github.com/linggen/linggen/releases/download/3.3.0/skills.json"
        );
        // Reachable where GitHub is not.
        assert_eq!(
            crate::mirror::mirror_url(&url).as_deref(),
            Some("https://linggen.dev/dl/release/linggen/linggen/3.3.0/skills.json")
        );
        let gate = ReleaseSource::from_value(Some("http://10.0.0.2:8765/"));
        assert_eq!(
            gate.file_of("3.3.0", "skills.json"),
            "http://10.0.0.2:8765/linggen/linggen/skills.json"
        );
    }
}
