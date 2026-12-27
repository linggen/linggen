use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashSet};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;
use zip::ZipArchive;

const SKILLS_SH_API: &str = "https://skills.sh/api/search";
const CLAWHUB_API: &str = "https://clawhub.ai/api/v1";
/// Where our apps were public until 3.2. Asked for by name today, they come
/// from the engine's own release (`our_apps.rs`).
const OUR_REPO: &str = "linggen/skills";

// ---------------------------------------------------------------------------
// Types
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MarketplaceSkill {
    #[serde(default)]
    pub skill_id: String,
    #[serde(alias = "skill")]
    pub name: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub install_count: u64,
    #[serde(default, alias = "ref")]
    pub git_ref: Option<String>,
    #[serde(default)]
    pub content: Option<String>,
    #[serde(default)]
    pub updated_at: Option<String>,
    #[serde(default)]
    pub source_registry: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
#[derive(Default)]
pub enum SkillScope {
    Project,
    #[default]
    Global,
}

// ---------------------------------------------------------------------------
// ClawHub types
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClawHubSearchResponse {
    pub results: Vec<ClawHubSearchResult>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClawHubSearchResult {
    #[serde(default)]
    pub slug: Option<String>,
    #[serde(default, alias = "displayName")]
    pub display_name: Option<String>,
    #[serde(default)]
    pub summary: Option<String>,
    #[serde(default)]
    pub score: Option<f64>,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default, alias = "updatedAt")]
    pub updated_at: Option<f64>,
}

// ---------------------------------------------------------------------------
// HTTP client / community search
// ---------------------------------------------------------------------------

pub fn http_client() -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .user_agent("linggen")
        .connect_timeout(crate::mirror::CONNECT_TIMEOUT)
        .timeout(Duration::from_secs(30))
        .build()
        .context("Failed to build HTTP client")
}

/// Search community skills across all registries (skills.sh + ClawHub).
/// Results are interleaved from both sources (each pre-sorted by relevance),
/// so neither source dominates the top of the list.
pub async fn search_community(query: &str) -> Result<Vec<MarketplaceSkill>> {
    let (sh_result, ch_result) =
        tokio::join!(search_skills_sh_community(query), search_clawhub(query),);
    merge_sources(sh_result, ch_result)
}

/// Both sources' answers as one list. A source that could not be reached is
/// not an empty answer: with both down the search fails and names them; with
/// one down the other's results stand and the outage is logged.
fn merge_sources(
    sh_result: Result<Vec<MarketplaceSkill>>,
    ch_result: Result<Vec<MarketplaceSkill>>,
) -> Result<Vec<MarketplaceSkill>> {
    let (sh_skills, ch_skills) = match (sh_result, ch_result) {
        (Err(sh), Err(ch)) => {
            anyhow::bail!("No skill source could be reached — skills.sh: {sh:#}; ClawHub: {ch:#}")
        }
        (sh, ch) => (
            sh.unwrap_or_else(|e| {
                tracing::warn!("skills.sh could not be reached: {e:#}");
                Vec::new()
            }),
            ch.unwrap_or_else(|e| {
                tracing::warn!("ClawHub could not be reached: {e:#}");
                Vec::new()
            }),
        ),
    };

    // Interleave results from both sources, deduplicating by skill_id.
    let mut results = Vec::with_capacity(sh_skills.len() + ch_skills.len());
    let mut seen = HashSet::new();
    let mut sh_iter = sh_skills.into_iter();
    let mut ch_iter = ch_skills.into_iter();
    loop {
        let sh_next = sh_iter.next();
        let ch_next = ch_iter.next();
        if sh_next.is_none() && ch_next.is_none() {
            break;
        }
        for skill in [sh_next, ch_next].into_iter().flatten() {
            let key = skill.skill_id.to_lowercase();
            if seen.insert(key) {
                results.push(skill);
            }
        }
    }

    Ok(results)
}

/// Search skills.sh only.
async fn search_skills_sh_community(query: &str) -> Result<Vec<MarketplaceSkill>> {
    let client = http_client()?;
    let encoded = url::form_urlencoded::byte_serialize(query.as_bytes()).collect::<String>();
    let url = format!("{}?q={}&limit=50", SKILLS_SH_API, encoded);

    let resp = client.get(&url).send().await?;
    if !resp.status().is_success() {
        anyhow::bail!("skills.sh answered HTTP {}", resp.status());
    }

    let payload: SkillsShResponse = resp.json().await?;
    let results = payload
        .skills
        .into_iter()
        .map(|s| {
            let skill_name = s
                .skill_id
                .clone()
                .or(s.name.clone())
                .unwrap_or_else(|| s.id.clone());
            let source = s.source.as_deref().unwrap_or("");
            MarketplaceSkill {
                skill_id: s.id.clone(),
                name: skill_name,
                url: if source.is_empty() {
                    String::new()
                } else {
                    format!("https://github.com/{}", source)
                },
                description: None,
                install_count: s.installs.unwrap_or(0),
                git_ref: Some("main".to_string()),
                content: None,
                updated_at: None,
                source_registry: Some("skills.sh".into()),
            }
        })
        .collect();

    Ok(results)
}

/// Search skills on ClawHub.
pub async fn search_clawhub(query: &str) -> Result<Vec<MarketplaceSkill>> {
    let client = http_client()?;
    let encoded = url::form_urlencoded::byte_serialize(query.as_bytes()).collect::<String>();
    let url = format!(
        "{}/search?q={}&limit=30&nonSuspiciousOnly=true",
        CLAWHUB_API, encoded
    );

    let resp = client.get(&url).send().await?;
    if !resp.status().is_success() {
        anyhow::bail!("ClawHub answered HTTP {}", resp.status());
    }

    let payload: ClawHubSearchResponse = resp.json().await?;
    let results = payload
        .results
        .into_iter()
        .filter_map(|r| {
            let slug = r.slug?;
            Some(MarketplaceSkill {
                skill_id: slug.clone(),
                name: r.display_name.unwrap_or_else(|| slug.clone()),
                url: format!("https://clawhub.ai/skills/{}", slug),
                description: r.summary,
                install_count: 0,
                git_ref: None,
                content: None,
                updated_at: r.updated_at.and_then(|ts| {
                    chrono::DateTime::from_timestamp_millis(ts.round() as i64)
                        .map(|dt| dt.to_rfc3339())
                }),
                source_registry: Some("clawhub".into()),
            })
        })
        .collect();

    Ok(results)
}

/// Validate that a slug contains only safe characters (alphanumeric, hyphens, underscores).
pub(super) fn validate_slug(slug: &str) -> Result<()> {
    if slug.is_empty() {
        anyhow::bail!("Slug cannot be empty");
    }
    if !slug
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        anyhow::bail!(
            "Invalid slug '{}': only alphanumeric, hyphens, and underscores allowed",
            slug
        );
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Install / delete
// ---------------------------------------------------------------------------

pub async fn install_skill(
    name: &str,
    repo_url: Option<&str>,
    git_ref: Option<&str>,
    target_dir: &Path,
    force: bool,
    source_registry: Option<&str>,
) -> Result<String> {
    // Route to ClawHub if source is clawhub
    if source_registry == Some("clawhub") {
        return install_from_clawhub(name, None, target_dir, force).await;
    }

    refuse_unforced(name, target_dir, force)?;
    match repo_url.map(normalize_github_url).transpose()? {
        Some(repo) if !is_our_repo(&repo) => {
            install_from_github(name, &repo, git_ref.unwrap_or("main"), target_dir).await
        }
        _ => install_ours_or_found(name, target_dir).await,
    }
}

/// One of Linggen's own apps, from this engine's release; a name that is not
/// ours is looked up on skills.sh.
async fn install_ours_or_found(name: &str, target_dir: &Path) -> Result<String> {
    let ours = super::our_apps::OurApps::read().await?;
    if let Some(app) = ours.get(name) {
        ours.install(app, target_dir).await?;
        return Ok(installed_to(name, target_dir));
    }
    let found = search_skills_sh(name).await?;
    let found = found.and_then(|f| Some((f.source.clone()?, f.id)));
    let Some((source, id)) = found.filter(|(source, _)| source != OUR_REPO) else {
        anyhow::bail!("Could not find skill '{name}'");
    };
    // The folder takes the id it was found under.
    let target = match id == name {
        true => target_dir.to_path_buf(),
        false => target_dir.parent().unwrap_or(target_dir).join(&id),
    };
    install_from_github(
        &id,
        &format!("https://github.com/{source}"),
        "main",
        &target,
    )
    .await
}

async fn install_from_github(
    name: &str,
    repo_url: &str,
    git_ref: &str,
    target_dir: &Path,
) -> Result<String> {
    let (owner, repo) = parse_github_url(&normalize_github_url(repo_url)?)?;
    let zip_url = build_github_zip_url(&owner, &repo, git_ref);
    let client = http_client()?;
    let temp_zip = download_to_temp(&client, &zip_url).await?;

    let result = install_named_from_zip(&temp_zip, name, &repo, target_dir);
    let _ = fs::remove_file(&temp_zip);
    result?;
    Ok(installed_to(name, target_dir))
}

fn installed_to(name: &str, target_dir: &Path) -> String {
    format!("Skill '{name}' installed to {}", target_dir.display())
}

/// Install a skill directly from ClawHub.
pub async fn install_from_clawhub(
    slug: &str,
    version: Option<&str>,
    target_dir: &Path,
    force: bool,
) -> Result<String> {
    refuse_unforced(slug, target_dir, force)?;

    // Build download URL (encode params to prevent injection)
    validate_slug(slug)?;
    let encoded_slug = url::form_urlencoded::byte_serialize(slug.as_bytes()).collect::<String>();
    let mut download_url = format!("{}/download?slug={}", CLAWHUB_API, encoded_slug);
    if let Some(v) = version {
        let encoded_v = url::form_urlencoded::byte_serialize(v.as_bytes()).collect::<String>();
        download_url.push_str(&format!("&version={}", encoded_v));
    }

    let client = http_client()?;
    let temp_zip = download_to_temp(&client, &download_url).await?;
    let result = install_first_from_zip(&temp_zip, slug, target_dir);
    let _ = fs::remove_file(&temp_zip);
    result?;

    Ok(format!(
        "Skill '{}' installed from ClawHub to {}",
        slug,
        target_dir.display()
    ))
}

/// An installed skill is replaced only when asked — refused before anything
/// is fetched.
fn refuse_unforced(name: &str, target_dir: &Path, force: bool) -> Result<()> {
    if target_dir.exists() && !force {
        anyhow::bail!(
            "Skill '{}' already installed at {}. Use force to overwrite.",
            name,
            target_dir.display()
        );
    }
    Ok(())
}

/// Install the skill `name` from a downloaded repo ZIP into `target_dir`.
fn install_named_from_zip(zip: &Path, name: &str, repo: &str, target_dir: &Path) -> Result<()> {
    let staging = staging_beside(target_dir)?;
    let new = staging.path().join("new");
    extract_skills_from_zip(zip, &new, SkillPick::Named { skill: name, repo })?;
    swap_in(staging, &new, target_dir)
}

/// Install the skill `name` from a ZIP that holds it as `<name>/`.
pub(super) fn install_zip(zip: &Path, name: &str, target_dir: &Path) -> Result<()> {
    install_named_from_zip(zip, name, name, target_dir)
}

/// Install the first skill of a ClawHub ZIP (they hold one) into `target_dir`.
fn install_first_from_zip(zip: &Path, slug: &str, target_dir: &Path) -> Result<()> {
    let staging = staging_beside(target_dir)?;
    let all = staging.path().join("all");
    let installed = extract_skills_from_zip(zip, &all, SkillPick::All)?;
    let Some(first) = installed.first() else {
        anyhow::bail!("No skill found in ClawHub ZIP for '{}'", slug);
    };
    swap_in(staging, &all.join(first), target_dir)
}

/// A folder beside `target_dir` for the new copy: on the same disk, so the
/// swap is a rename. Its dot-name, and the copy sitting one level down in
/// it, keep the skill loader from reading it as a skill.
fn staging_beside(target_dir: &Path) -> Result<tempfile::TempDir> {
    let parent = target_dir
        .parent()
        .context("The skill folder has no parent")?;
    fs::create_dir_all(parent)?;
    tempfile::Builder::new()
        .prefix(".installing-")
        .tempdir_in(parent)
        .context("Failed to create the install folder")
}

/// Put the whole new copy `new` in place of `target_dir`, carrying the
/// installed skill's state over ([`state_paths`]). A failure leaves the
/// installed skill as it was; if even putting it back fails, the staging
/// folder holding it is kept and named in the error.
///
/// The skill's install script (`install:` in its manifest) runs in place,
/// as the last step of the swap: a script that fails fails the install, and
/// the new copy goes back out — nothing half-installed is left.
fn swap_in(staging: tempfile::TempDir, new: &Path, target_dir: &Path) -> Result<()> {
    if !target_dir.exists() {
        fs::rename(new, target_dir).context("Failed to put the skill in place")?;
        let Err(error) = install_script(target_dir) else {
            return Ok(());
        };
        let _ = fs::remove_dir_all(target_dir);
        return Err(error);
    }
    let old = staging.path().join("old");
    let mut carried = Vec::new();
    let swapped = carry_state(target_dir, new, &mut carried)
        .and_then(|()| {
            fs::rename(target_dir, &old)?;
            fs::rename(new, target_dir)
        })
        .map_err(|e| anyhow::Error::from(e).context("Failed to replace the skill"));
    let Err(error) = swapped.and_then(|()| install_script(target_dir)) else {
        return Ok(());
    };
    // The new copy, if it went in, goes back where it came from first.
    let new_out = if old.exists() && target_dir.exists() && !new.exists() {
        fs::rename(target_dir, new)
    } else {
        Ok(())
    };
    if let Err(back) = new_out.and_then(|()| put_back(target_dir, new, &old, &carried)) {
        let kept = staging.keep();
        anyhow::bail!(
            "Failed to replace the skill ({error:#}), and putting it back failed too ({back}): it is kept at {}",
            kept.display()
        );
    }
    Err(error)
}

/// The skill's install script, if its manifest names one.
fn install_script(skill_dir: &Path) -> Result<()> {
    super::skills::run_install_script(skill_dir).map(|_| ())
}

/// Root-level names that are a skill's own state, in every skill. The same
/// list is written in `skills/scripts/install-skill.mjs`,
/// `skills/pulse/install.sh` and the Mac app's `skill_sync.rs`;
/// `user_state_cases.json` is run by all four.
const STATE_ROOTS: &[&str] = &["data", "state", "sessions", "config.json", ".installed"];

/// A file anywhere in a skill named `*.local.*` is the person's.
fn is_local_file(name: &std::ffi::OsStr) -> bool {
    name.to_string_lossy().contains(".local.")
}

/// [`declared_by`] the manifest in `skill_dir`.
fn declared_paths(skill_dir: &Path) -> Vec<PathBuf> {
    super::skills::load_skill_from_path(skill_dir, super::skills::SkillSource::Global)
        .ok()
        .flatten()
        .map(|skill| declared_by(&skill))
        .unwrap_or_default()
}

/// What a skill's manifest declares as the person's own: `cloud.save`,
/// `cloud.skip` and `keep`, written `./x` or `x/` as well as `x`.
fn declared_by(skill: &super::skills::Skill) -> Vec<PathBuf> {
    let cloud = skill.cloud.iter();
    cloud
        .flat_map(|c| {
            let save = c.save.iter().flat_map(|save| save.paths());
            save.chain(c.skip.iter().map(String::as_str))
        })
        .chain(skill.keep.iter().map(String::as_str))
        .map(|p| PathBuf::from(p.trim_start_matches("./").trim_end_matches('/')))
        .collect()
}

/// Whether `file`, a path relative to the installed `skill`'s folder, is the
/// person's by the rule an update keeps it by ([`state_paths`]): what lies
/// in the skill's folder and is the home account's, never another's. Letter
/// case does not tell two files apart (as on a Mac's disk).
pub fn is_the_persons(skill: &super::skills::Skill, file: &Path) -> bool {
    let words = |p: &Path| -> Vec<String> {
        let parts = p.components().filter(|c| !matches!(c, Component::CurDir));
        parts
            .map(|c| c.as_os_str().to_string_lossy().to_lowercase())
            .collect()
    };
    let file = words(file);
    let is_local = file.last().is_some_and(|name| is_local_file(name.as_ref()));
    let kept = STATE_ROOTS
        .iter()
        .map(PathBuf::from)
        .chain(declared_by(skill));
    is_local
        || kept
            .map(|p| words(&p))
            .any(|p| !p.is_empty() && file.starts_with(&p))
}

/// THE rule for what of an installed skill is the person's, kept across an
/// update: the root names above, every path its manifest declares
/// ([`declared_paths`]) that stays inside the skill folder, and every
/// `*.local.*` file. The manifest read is the installed copy's and the new
/// copy's both, so a path the new release starts declaring is kept at the
/// update that brings the declaration. Outermost first; a path inside
/// another is carried with it.
fn state_paths(old: &Path, new: &Path) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = STATE_ROOTS
        .iter()
        .map(PathBuf::from)
        .chain(declared_paths(old))
        .chain(declared_paths(new))
        .chain(local_files(old))
        .filter(|p| {
            p.components().count() > 0 && p.components().all(|c| matches!(c, Component::Normal(_)))
        })
        .collect();
    paths.sort_by_key(|p| p.components().count());
    let mut outermost: Vec<PathBuf> = Vec::new();
    for path in paths {
        if !outermost.iter().any(|kept| path.starts_with(kept)) {
            outermost.push(path);
        }
    }
    outermost
}

/// Every `*.local.*` file under the skill folder, relative to it. Does not
/// look inside the root state folders (`data/` can be large, and is carried
/// whole).
fn local_files(skill_dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut pending = vec![PathBuf::new()];
    while let Some(rel) = pending.pop() {
        let Ok(entries) = fs::read_dir(skill_dir.join(&rel)) else {
            continue;
        };
        for entry in entries.flatten() {
            let (name, child) = (entry.file_name(), rel.join(entry.file_name()));
            let is_dir = entry.file_type().is_ok_and(|t| t.is_dir());
            if is_dir && !(rel.as_os_str().is_empty() && STATE_ROOTS.iter().any(|r| name == *r)) {
                pending.push(child);
            } else if !is_dir && is_local_file(&name) {
                found.push(child);
            }
        }
    }
    found
}

/// Move the installed skill's state into the new copy, over the archive's
/// own; `carried` lists what has moved, so it can be put back.
fn carry_state(old: &Path, new: &Path, carried: &mut Vec<PathBuf>) -> std::io::Result<()> {
    for rel in state_paths(old, new) {
        let (from, to) = (old.join(&rel), new.join(&rel));
        if !from.exists() {
            continue;
        }
        if to.is_dir() {
            fs::remove_dir_all(&to)?;
        } else if to.exists() {
            fs::remove_file(&to)?;
        }
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::rename(&from, &to)?;
        carried.push(rel);
    }
    Ok(())
}

/// Undo a swap that did not finish: the installed skill back at
/// `target_dir`, and its state back in it.
fn put_back(target_dir: &Path, new: &Path, old: &Path, carried: &[PathBuf]) -> std::io::Result<()> {
    if old.exists() && !target_dir.exists() {
        fs::rename(old, target_dir)?;
    }
    for rel in carried.iter().rev() {
        fs::rename(new.join(rel), target_dir.join(rel))?;
    }
    Ok(())
}

pub fn delete_skill(name: &str, target_dir: &Path) -> Result<String> {
    if !target_dir.exists() {
        anyhow::bail!("Skill '{}' not found at {}", name, target_dir.display());
    }
    fs::remove_dir_all(target_dir)?;
    Ok(format!(
        "Skill '{}' deleted from {}",
        name,
        target_dir.display()
    ))
}

pub fn skill_target_dir(
    name: &str,
    scope: SkillScope,
    project_root: Option<&Path>,
) -> Result<PathBuf> {
    match scope {
        SkillScope::Project => {
            let root = project_root.ok_or_else(|| {
                anyhow::anyhow!("Project root required for project-scoped install")
            })?;
            Ok(root.join(".linggen/skills").join(name))
        }
        SkillScope::Global => Ok(crate::paths::global_skills_dir().join(name)),
    }
}

/// Resolve the actual filesystem directory for a skill based on its loaded source.
/// Unlike `skill_target_dir` (which only knows Project/Global), this handles
/// Compat sources (Claude, Codex) correctly.
pub fn skill_dir_for_source(
    name: &str,
    source: &super::skills::SkillSource,
    project_root: Option<&Path>,
) -> Result<PathBuf> {
    match source {
        super::skills::SkillSource::Global => Ok(crate::paths::global_skills_dir().join(name)),
        super::skills::SkillSource::Project => {
            let root = project_root
                .ok_or_else(|| anyhow::anyhow!("Project root required for project-scoped skill"))?;
            // Check all project skill dirs to find which one actually contains this skill.
            for dir_name in &[".linggen/skills", ".claude/skills", ".codex/skills"] {
                let candidate = root.join(dir_name).join(name);
                if candidate.exists() {
                    return Ok(candidate);
                }
            }
            // Fallback to the canonical location.
            Ok(root.join(".linggen/skills").join(name))
        }
        super::skills::SkillSource::Compat { label } => {
            // Find the matching compat dir by label.
            for (dir, compat_label) in crate::paths::compat_skills_dirs() {
                if compat_label == label.as_str() {
                    return Ok(dir.join(name));
                }
            }
            anyhow::bail!("Unknown compat source '{}'", label)
        }
    }
}

/// Move a project skill to the global `~/.linggen/skills/` directory.
pub fn move_skill_to_global(
    name: &str,
    source: &super::skills::SkillSource,
    project_root: Option<&Path>,
) -> Result<String> {
    let src_dir = skill_dir_for_source(name, source, project_root)?;
    if !src_dir.exists() {
        anyhow::bail!("Skill '{}' not found at {}", name, src_dir.display());
    }
    let dest_dir = crate::paths::global_skills_dir().join(name);
    if dest_dir.exists() {
        anyhow::bail!(
            "Skill '{}' already exists in global at {}",
            name,
            dest_dir.display()
        );
    }
    copy_dir_all(&src_dir, &dest_dir)?;
    fs::remove_dir_all(&src_dir)?;
    Ok(format!("Moved '{}' to {}", name, dest_dir.display()))
}

fn copy_dir_all(src: &Path, dst: &Path) -> Result<()> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let src_path = entry.path();
        let dst_path = dst.join(entry.file_name());
        if src_path.is_dir() {
            copy_dir_all(&src_path, &dst_path)?;
        } else {
            fs::copy(&src_path, &dst_path)?;
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// GitHub URL helpers
// ---------------------------------------------------------------------------

pub fn normalize_github_url(url: &str) -> Result<String> {
    let url = url.trim().trim_end_matches(".git").trim_end_matches('/');

    if url.starts_with("https://github.com/") {
        Ok(url.to_string())
    } else if url.starts_with("git@github.com:") {
        let repo = url.trim_start_matches("git@github.com:");
        Ok(format!("https://github.com/{}", repo))
    } else if !url.contains("://") && url.contains('/') {
        Ok(format!("https://github.com/{}", url))
    } else if url.contains("github.com") {
        Ok(url.to_string())
    } else {
        anyhow::bail!("Only GitHub repositories are supported: {}", url)
    }
}

pub fn parse_github_url(url: &str) -> Result<(String, String)> {
    let stripped = url.trim_start_matches("https://github.com/");
    let parts: Vec<&str> = stripped.split('/').collect();
    if parts.len() >= 2 {
        return Ok((parts[0].to_string(), parts[1].to_string()));
    }
    anyhow::bail!("Could not parse GitHub repository from '{}'", url)
}

pub fn build_github_zip_url(owner: &str, repo: &str, git_ref: &str) -> String {
    if git_ref.starts_with("refs/") {
        format!(
            "https://github.com/{}/{}/archive/{}.zip",
            owner, repo, git_ref
        )
    } else if git_ref.starts_with("heads/") || git_ref.starts_with("tags/") {
        format!(
            "https://github.com/{}/{}/archive/refs/{}.zip",
            owner, repo, git_ref
        )
    } else {
        format!(
            "https://github.com/{}/{}/archive/refs/heads/{}.zip",
            owner, repo, git_ref
        )
    }
}

fn is_our_repo(normalized_url: &str) -> bool {
    normalized_url.strip_prefix("https://github.com/") == Some(OUR_REPO)
}

// ---------------------------------------------------------------------------
// Download
// ---------------------------------------------------------------------------

pub async fn download_to_temp(client: &reqwest::Client, url: &str) -> Result<PathBuf> {
    let tmp = tempfile::NamedTempFile::new().context("Failed to create temp file")?;
    // Persist immediately so the path is stable; caller is responsible for cleanup.
    let tmp_path = tmp.into_temp_path();

    // GitHub first, then linggen.dev's mirror (crate::mirror) — the same
    // download from anywhere GitHub can't be reached. A definitive answer (a
    // 404) is final; an unreachable round is tried again with a backoff.
    let max_attempts = 3;
    let mut last_error = String::new();
    for attempt in 0..max_attempts {
        match crate::mirror::get_bytes(client, url).await {
            Ok(bytes) => {
                fs::write(&tmp_path, &bytes).context("Failed to write temp file")?;
                let kept = tmp_path
                    .keep()
                    .map_err(|e| anyhow::anyhow!("tempfile keep error: {}", e))?;
                return Ok(kept);
            }
            Err(e) => {
                let definitive = e
                    .downcast_ref::<crate::mirror::HttpStatus>()
                    .is_some_and(|h| !is_retryable_status(h.status));
                last_error = e.to_string();
                if definitive || attempt == max_attempts - 1 {
                    break;
                }
                let delay = Duration::from_secs(1 << attempt);
                tracing::warn!(err = %e, attempt = attempt + 1, "Download failed, retrying...");
                tokio::time::sleep(delay).await;
            }
        }
    }

    anyhow::bail!("Download failed: {} - {}", url, last_error)
}

fn is_retryable_status(status: reqwest::StatusCode) -> bool {
    status == reqwest::StatusCode::SERVICE_UNAVAILABLE
        || status == reqwest::StatusCode::GATEWAY_TIMEOUT
        || status == reqwest::StatusCode::TOO_MANY_REQUESTS
}

// ---------------------------------------------------------------------------
// ZIP extraction
// ---------------------------------------------------------------------------

/// Which skills to take out of a ZIP.
pub enum SkillPick<'a> {
    /// Every skill, each into `<target>/<dir name>/`. A lone SKILL.md at
    /// the archive root makes the whole archive one skill, in `<target>/_root/`.
    All,
    /// One named skill, straight into `target`. `repo` lets a repo-root
    /// SKILL.md stand for a skill named after the repo.
    Named { skill: &'a str, repo: &'a str },
}

/// A `<dir>/SKILL.md` entry: the skill's directory name, its root inside
/// the archive, the entry's full name, and how deep the entry sits.
struct SkillMd {
    dir_name: String,
    root: PathBuf,
    entry: String,
    depth: usize,
}

/// Extract skills from a ZIP archive. Returns the extracted skill directory
/// names (for `Named`, the one matched).
pub fn extract_skills_from_zip(
    zip_path: &Path,
    target: &Path,
    pick: SkillPick,
) -> Result<Vec<String>> {
    let file = fs::File::open(zip_path)?;
    let mut archive = ZipArchive::new(file)?;
    let (found, bare_root) = scan_skill_mds(&mut archive)?;

    match pick {
        SkillPick::Named { skill, repo } => {
            let md = resolve_named_skill(&found, skill, repo)?;
            fs::create_dir_all(target)?;
            copy_zip_dir(&mut archive, md.root.to_str().unwrap_or(""), target)?;
            Ok(vec![md.dir_name.clone()])
        }
        SkillPick::All => {
            let nested: Vec<&SkillMd> = found.iter().filter(|m| !m.dir_name.is_empty()).collect();
            // Root-level SKILL.md — all ZIP contents belong to one skill.
            // Extract into a "_root" subdirectory; the caller renames as needed.
            if bare_root && nested.is_empty() {
                let dir_name = "_root".to_string();
                let target_dir = target.join(&dir_name);
                fs::create_dir_all(&target_dir)?;
                copy_zip_dir(&mut archive, "", &target_dir)?;
                return Ok(vec![dir_name]);
            }
            // Deduplicate by dir name (first occurrence wins).
            let mut seen = BTreeSet::new();
            let mut installed = Vec::new();
            for md in nested {
                if !seen.insert(md.dir_name.clone()) {
                    continue;
                }
                let target_dir = target.join(&md.dir_name);
                fs::create_dir_all(&target_dir)?;
                copy_zip_dir(&mut archive, md.root.to_str().unwrap_or(""), &target_dir)?;
                installed.push(md.dir_name.clone());
            }
            Ok(installed)
        }
    }
}

/// Every `<dir>/SKILL.md` (or `skill.md`) in the archive, in archive order,
/// plus whether a bare `SKILL.md` sits at the archive root.
fn scan_skill_mds(archive: &mut ZipArchive<fs::File>) -> Result<(Vec<SkillMd>, bool)> {
    let mut found = Vec::new();
    let mut bare_root = false;
    for i in 0..archive.len() {
        let name = archive.by_index(i)?.name().to_string();
        if name == "SKILL.md" || name == "skill.md" {
            bare_root = true;
            continue;
        }
        if !(name.ends_with("/SKILL.md") || name.ends_with("/skill.md")) {
            continue;
        }
        let path = Path::new(&name);
        let Some(parent) = path.parent() else {
            continue;
        };
        let dir_name = parent
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_string();
        let depth = path
            .components()
            .filter(|c| matches!(c, Component::Normal(_)))
            .count();
        found.push(SkillMd {
            dir_name,
            root: parent.to_path_buf(),
            entry: name.clone(),
            depth,
        });
    }
    Ok((found, bare_root))
}

/// Find the one skill named `skill`: by directory name (hyphens and
/// underscores alike) or path segment, then a unique `<prefix>-<dir>` match,
/// then a repo-root SKILL.md when nothing else can be meant.
fn resolve_named_skill<'a>(found: &'a [SkillMd], skill: &str, repo: &str) -> Result<&'a SkillMd> {
    let norm_skill = skill.replace('-', "_");
    let segment = format!("/{}/", skill);
    if let Some(md) = found
        .iter()
        .find(|m| m.dir_name.replace('-', "_") == norm_skill || m.entry.contains(&segment))
    {
        return Ok(md);
    }

    // Fallback: prefixed skill names
    let prefixed: Vec<&SkillMd> = found
        .iter()
        .filter(|m| !m.dir_name.is_empty() && skill.ends_with(&format!("-{}", m.dir_name)))
        .collect();
    if prefixed.len() == 1 {
        return Ok(prefixed[0]);
    }

    // Fallback: root SKILL.md
    if let Some(root) = found.iter().rev().find(|m| m.depth == 2) {
        let has_only_root = found.iter().all(|m| m.dir_name == root.dir_name);
        if skill == repo || found.len() == 1 || has_only_root {
            return Ok(root);
        }
    }

    let available: BTreeSet<String> = found
        .iter()
        .map(|m| m.dir_name.clone())
        .filter(|s| !s.is_empty())
        .collect();
    let shown: Vec<String> = available.iter().take(10).cloned().collect();
    let mut msg = format!(
        "Could not find skill '{}' in the repository. Make sure it contains a SKILL.md file.",
        skill
    );
    if !shown.is_empty() {
        msg.push_str(&format!(
            " Available skills: {}{}",
            shown.join(", "),
            if available.len() > shown.len() {
                ", ..."
            } else {
                ""
            }
        ));
    }
    Err(anyhow::anyhow!(msg))
}

/// Copy every file under `root/` in the archive into `target_dir`, keeping
/// the relative layout. An empty `root` copies the whole archive.
fn copy_zip_dir(archive: &mut ZipArchive<fs::File>, root: &str, target_dir: &Path) -> Result<()> {
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i)?;
        if entry.is_dir() {
            continue;
        }
        let name = entry.name().to_string();
        let rel_path = if root.is_empty() {
            name.as_str()
        } else {
            // `root/` — a sibling like `root-extra/` is another skill.
            match name.strip_prefix(root) {
                Some(rest) if rest.starts_with('/') => rest.trim_start_matches('/'),
                _ => continue,
            }
        };
        if !is_safe_zip_path(rel_path, target_dir) {
            continue;
        }
        let dest = target_dir.join(rel_path);
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut outfile = fs::File::create(&dest)?;
        std::io::copy(&mut entry, &mut outfile)?;
    }
    Ok(())
}

/// Validate a relative path from a ZIP entry is safe to extract under `base_dir`.
fn is_safe_zip_path(rel_path: &str, base_dir: &Path) -> bool {
    if rel_path.is_empty() || rel_path.starts_with('/') {
        return false;
    }
    // Reject any path component that is ".." to prevent traversal.
    // Using a string check is conservative but safe regardless of whether
    // base_dir is absolute or relative.
    if Path::new(rel_path)
        .components()
        .any(|c| matches!(c, Component::ParentDir))
    {
        return false;
    }
    // Double-check: the joined path must still start with the base.
    let dest = base_dir.join(rel_path);
    let canonical: PathBuf = dest.components().collect();
    let base_canonical: PathBuf = base_dir.components().collect();
    canonical.starts_with(&base_canonical)
}

// ---------------------------------------------------------------------------
// skills.sh fallback
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct SkillsShResponse {
    skills: Vec<SkillsShSkill>,
}

#[derive(Clone, Deserialize)]
struct SkillsShSkill {
    id: String,
    #[serde(default, alias = "skillId")]
    skill_id: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default, alias = "topSource")]
    source: Option<String>,
    #[serde(default)]
    installs: Option<u64>,
}

async fn search_skills_sh(query: &str) -> Result<Option<SkillsShSkill>> {
    let client = http_client()?;
    let encoded = url::form_urlencoded::byte_serialize(query.as_bytes()).collect::<String>();
    let url = format!("{}?q={}&limit=50", SKILLS_SH_API, encoded);

    let resp = client.get(&url).send().await?;
    if !resp.status().is_success() {
        return Ok(None);
    }

    let payload: SkillsShResponse = resp.json().await?;
    if payload.skills.is_empty() {
        return Ok(None);
    }

    if let Some(found) = payload.skills.iter().find(|s| s.id == query) {
        return Ok(Some(found.clone()));
    }

    Ok(payload.skills.into_iter().next())
}

#[cfg(test)]
mod tests {
    use super::*;

    // ---- extract_skills_from_zip ----

    fn write_zip(dir: &Path, files: &[&str]) -> PathBuf {
        use std::io::Write;
        let path = dir.join("skills.zip");
        let mut zip = zip::ZipWriter::new(fs::File::create(&path).unwrap());
        for name in files {
            zip.start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(name.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
        path
    }

    const REPO: &[&str] = &[
        "skills-main/README.md",
        "skills-main/foo/SKILL.md",
        "skills-main/foo/scripts/a.js",
        "skills-main/foo-extra/SKILL.md",
        "skills-main/foo-extra/b.js",
    ];

    #[test]
    fn a_named_pick_takes_only_that_skill() {
        let tmp = tempfile::tempdir().unwrap();
        let zip = write_zip(tmp.path(), REPO);
        let out = tmp.path().join("foo");
        let got = extract_skills_from_zip(
            &zip,
            &out,
            SkillPick::Named {
                skill: "foo",
                repo: "skills",
            },
        )
        .unwrap();
        assert_eq!(got, vec!["foo".to_string()]);
        assert!(out.join("SKILL.md").is_file());
        assert!(out.join("scripts/a.js").is_file());
        // A sibling whose name only starts the same is another skill.
        assert!(!out.join("-extra").exists() && !out.join("b.js").exists());
    }

    #[test]
    fn a_named_pick_that_matches_nothing_lists_what_is_there() {
        let tmp = tempfile::tempdir().unwrap();
        let zip = write_zip(tmp.path(), REPO);
        let err = extract_skills_from_zip(
            &zip,
            &tmp.path().join("x"),
            SkillPick::Named {
                skill: "nope",
                repo: "skills",
            },
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("Available skills: foo, foo-extra"), "{err}");
    }

    #[test]
    fn a_repo_root_skill_answers_to_the_repo_name() {
        let tmp = tempfile::tempdir().unwrap();
        let zip = write_zip(tmp.path(), &["tool-main/SKILL.md", "tool-main/run.sh"]);
        let out = tmp.path().join("tool");
        extract_skills_from_zip(
            &zip,
            &out,
            SkillPick::Named {
                skill: "tool",
                repo: "tool",
            },
        )
        .unwrap();
        assert!(out.join("run.sh").is_file());
    }

    #[test]
    fn pick_all_takes_every_skill_into_its_own_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let zip = write_zip(tmp.path(), REPO);
        let out = tmp.path().join("all");
        let got = extract_skills_from_zip(&zip, &out, SkillPick::All).unwrap();
        assert_eq!(got, vec!["foo".to_string(), "foo-extra".to_string()]);
        assert!(out.join("foo/scripts/a.js").is_file());
        assert!(out.join("foo-extra/b.js").is_file());
        assert!(!out.join("foo/-extra").exists());
    }

    #[test]
    fn pick_all_with_a_bare_root_skill_lands_in_root_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let zip = write_zip(tmp.path(), &["SKILL.md", "lib/x.py"]);
        let out = tmp.path().join("all");
        let got = extract_skills_from_zip(&zip, &out, SkillPick::All).unwrap();
        assert_eq!(got, vec!["_root".to_string()]);
        assert!(out.join("_root/lib/x.py").is_file());
    }

    // ---- searching ----

    fn found(id: &str) -> MarketplaceSkill {
        MarketplaceSkill {
            skill_id: id.into(),
            name: id.into(),
            url: String::new(),
            description: None,
            install_count: 0,
            git_ref: None,
            content: None,
            updated_at: None,
            source_registry: None,
        }
    }

    #[test]
    fn sources_that_could_not_be_reached_are_not_an_empty_answer() {
        let down = || Err(anyhow::anyhow!("connection refused"));
        let err = merge_sources(down(), down()).unwrap_err().to_string();
        assert!(
            err.contains("skills.sh") && err.contains("ClawHub"),
            "{err}"
        );
        let one = merge_sources(down(), Ok(vec![found("a")])).unwrap();
        assert_eq!(one.len(), 1, "the other source's results stand");
        assert!(
            merge_sources(Ok(vec![]), Ok(vec![])).unwrap().is_empty(),
            "no match is empty"
        );
    }

    // ---- install scripts ----

    fn write_zip_with(dir: &Path, files: &[(&str, &str)]) -> PathBuf {
        use std::io::Write;
        let path = dir.join("scripted.zip");
        let mut zip = zip::ZipWriter::new(fs::File::create(&path).unwrap());
        for (name, body) in files {
            zip.start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(body.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
        path
    }

    const FAILING_SCRIPT: &[(&str, &str)] = &[
        (
            "skills-main/foo/SKILL.md",
            "---\nname: foo\ndescription: d\ninstall: install.sh\n---\nBody",
        ),
        (
            "skills-main/foo/install.sh",
            "echo half >> \"$SKILL_DIR/half.txt\"\nexit 3\n",
        ),
    ];

    #[test]
    fn a_failed_install_script_fails_a_first_install_and_leaves_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let zip = write_zip_with(tmp.path(), FAILING_SCRIPT);
        let skills = tmp.path().join("skills");
        let dir = skills.join("foo");
        let err = install_named_from_zip(&zip, "foo", "skills", &dir).unwrap_err();
        assert!(
            format!("{err:#}").contains("Install script failed"),
            "{err:#}"
        );
        assert!(!dir.exists(), "no half-installed skill");
        assert_eq!(
            fs::read_dir(&skills).unwrap().count(),
            0,
            "nothing left beside it"
        );
    }

    #[test]
    fn a_failed_install_script_leaves_an_update_as_it_was() {
        let tmp = tempfile::tempdir().unwrap();
        let zip = write_zip_with(tmp.path(), FAILING_SCRIPT);
        let skills = tmp.path().join("skills");
        let dir = installed_foo(&skills);
        assert!(install_named_from_zip(&zip, "foo", "skills", &dir).is_err());
        assert_eq!(fs::read_to_string(dir.join("SKILL.md")).unwrap(), "old");
        assert_eq!(
            fs::read_to_string(dir.join("data/state.json")).unwrap(),
            "{\"mine\":1}"
        );
        assert!(!dir.join("half.txt").exists());
        let names: Vec<_> = fs::read_dir(&skills)
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert_eq!(names, vec![std::ffi::OsString::from("foo")]);
    }

    #[test]
    fn a_passing_install_script_runs_in_the_installed_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let zip = write_zip_with(
            tmp.path(),
            &[
                (
                    "skills-main/foo/SKILL.md",
                    "---\nname: foo\ndescription: d\ninstall: install.sh\n---\nBody",
                ),
                (
                    "skills-main/foo/install.sh",
                    "echo ok > \"$SKILL_DIR/ran.txt\"\n",
                ),
            ],
        );
        let dir = tmp.path().join("skills/foo");
        install_named_from_zip(&zip, "foo", "skills", &dir).unwrap();
        assert!(dir.join("ran.txt").is_file());
    }

    // ---- replacing an installed skill ----

    /// An installed `foo` with the person's state in `data/`.
    fn installed_foo(skills: &Path) -> PathBuf {
        let dir = skills.join("foo");
        fs::create_dir_all(dir.join("data")).unwrap();
        fs::write(dir.join("SKILL.md"), "old").unwrap();
        fs::write(dir.join("data/state.json"), "{\"mine\":1}").unwrap();
        dir
    }

    #[test]
    fn an_update_replaces_the_skill_and_keeps_its_data() {
        let tmp = tempfile::tempdir().unwrap();
        let zip = write_zip(tmp.path(), REPO);
        let skills = tmp.path().join("skills");
        let dir = installed_foo(&skills);
        install_named_from_zip(&zip, "foo", "skills", &dir).unwrap();
        assert_eq!(
            fs::read_to_string(dir.join("SKILL.md")).unwrap(),
            "skills-main/foo/SKILL.md"
        );
        assert!(dir.join("scripts/a.js").is_file());
        assert_eq!(
            fs::read_to_string(dir.join("data/state.json")).unwrap(),
            "{\"mine\":1}"
        );
        // Nothing of the install is left beside the skill.
        let names: Vec<_> = fs::read_dir(&skills)
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert_eq!(names, vec![std::ffi::OsString::from("foo")]);
    }

    #[test]
    fn a_failed_update_leaves_the_installed_skill_as_it_was() {
        let tmp = tempfile::tempdir().unwrap();
        let zip = write_zip(tmp.path(), REPO);
        let skills = tmp.path().join("skills");
        let dir = installed_foo(&skills);
        assert!(install_named_from_zip(&zip, "nope", "skills", &dir).is_err());
        assert_eq!(fs::read_to_string(dir.join("SKILL.md")).unwrap(), "old");
        assert_eq!(
            fs::read_to_string(dir.join("data/state.json")).unwrap(),
            "{\"mine\":1}"
        );
        let names: Vec<_> = fs::read_dir(&skills)
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert_eq!(names, vec![std::ffi::OsString::from("foo")]);
    }

    #[test]
    fn a_clawhub_update_keeps_the_data_and_a_failed_one_keeps_everything() {
        let tmp = tempfile::tempdir().unwrap();
        let zip = write_zip(tmp.path(), &["SKILL.md", "lib/x.py"]);
        let skills = tmp.path().join("skills");
        let dir = installed_foo(&skills);
        install_first_from_zip(&zip, "foo", &dir).unwrap();
        assert!(dir.join("lib/x.py").is_file());
        assert_eq!(
            fs::read_to_string(dir.join("SKILL.md")).unwrap(),
            "SKILL.md"
        );
        assert!(dir.join("data/state.json").is_file());

        let empty = tmp.path().join("empty.zip");
        zip::ZipWriter::new(fs::File::create(&empty).unwrap())
            .finish()
            .unwrap();
        assert!(install_first_from_zip(&empty, "foo", &dir).is_err());
        assert!(dir.join("lib/x.py").is_file());
        assert!(dir.join("data/state.json").is_file());
    }

    /// State the manifest marks as kept (`cloud.save`) outside `data/` is
    /// carried over too.
    #[test]
    fn an_update_keeps_what_the_manifest_marks_as_state() {
        let tmp = tempfile::tempdir().unwrap();
        let zip = write_zip(tmp.path(), REPO);
        let skills = tmp.path().join("skills");
        let dir = installed_foo(&skills);
        fs::write(
            dir.join("SKILL.md"),
            "---\nname: foo\ndescription: d\ncloud:\n  save: [config.json, ../outside.json]\n---\nBody",
        )
        .unwrap();
        fs::write(dir.join("config.json"), "mine").unwrap();
        fs::write(dir.join("scratch.txt"), "not state").unwrap();
        install_named_from_zip(&zip, "foo", "skills", &dir).unwrap();
        assert_eq!(fs::read_to_string(dir.join("config.json")).unwrap(), "mine");
        assert!(dir.join("data/state.json").is_file());
        assert!(!dir.join("scratch.txt").exists(), "only state is carried");
    }

    /// A release that starts declaring `keep` keeps the person's file at the
    /// update that brings the declaration (the installed manifest has none
    /// yet), and a `keep` path outside the skill folder is ignored.
    #[test]
    fn an_update_keeps_a_path_the_new_release_starts_declaring() {
        let tmp = tempfile::tempdir().unwrap();
        let zip = write_zip_with(tmp.path(), &[
            ("skills-main/foo/SKILL.md", "---\nname: foo\ndescription: d\nkeep: [references/brief.md, ./notes/, ../outside.txt, /abs.txt]\n---\nBody"),
            ("skills-main/foo/references/brief.md", "shipped seed"),
            ("skills-main/foo/notes/a.md", "shipped seed"),
            ("skills-main/foo/scratch.txt", "shipped"),
        ]);
        let skills = tmp.path().join("skills");
        let dir = installed_foo(&skills);
        fs::create_dir_all(dir.join("references")).unwrap();
        fs::create_dir_all(dir.join("notes")).unwrap();
        fs::write(dir.join("references/brief.md"), "mine").unwrap();
        fs::write(dir.join("notes/a.md"), "mine").unwrap();
        fs::write(tmp.path().join("skills/outside.txt"), "not the skill's").unwrap();
        install_named_from_zip(&zip, "foo", "skills", &dir).unwrap();
        assert_eq!(
            fs::read_to_string(dir.join("references/brief.md")).unwrap(),
            "mine"
        );
        assert_eq!(fs::read_to_string(dir.join("notes/a.md")).unwrap(), "mine");
        assert_eq!(
            fs::read_to_string(dir.join("scratch.txt")).unwrap(),
            "shipped"
        );
        assert_eq!(
            fs::read_to_string(tmp.path().join("skills/outside.txt")).unwrap(),
            "not the skill's"
        );
    }

    // ---- what is the person's own: the cases every installer runs ----

    /// The cases every installer of a skill runs (the skills repo runs the same
    /// file against `install-skill.mjs` and `pulse/install.sh`, the Mac app
    /// against its bundled-skill sync). Held byte-identical there by this pin:
    /// change the file in all three repos, then all three pins.
    const USER_STATE_CASES: &str = include_str!("user_state_cases.json");
    const USER_STATE_CASES_SHA256: &str =
        "a2f1b710490015124510fa5679b8e0a8b6f384e42e6e57b71f6f17f5a5b8049a";

    #[test]
    fn the_user_state_cases_are_the_file_the_skills_repo_runs() {
        use sha2::{Digest, Sha256};
        let sha: String = Sha256::digest(USER_STATE_CASES.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        assert_eq!(
            sha, USER_STATE_CASES_SHA256,
            "user_state_cases.json changed: copy it to skills/tests/user-state-cases.json and linggen-app/shell/src/skill_sync/user_state_cases.json, and set the sha256 in all three tests"
        );
    }

    fn case_list(cases: &serde_json::Value, key: &str) -> Vec<String> {
        cases[key]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().to_string())
            .collect()
    }

    /// What an update keeps is what [`is_the_persons`] says of a file, in any
    /// letter case; what it ships is not.
    #[test]
    fn a_persons_file_is_one_an_update_keeps() {
        let cases: serde_json::Value = serde_json::from_str(USER_STATE_CASES).unwrap();
        let skill = crate::extensions::skills::parse_skill_text(
            &format!("{}body", cases["skill_md"].as_str().unwrap()),
            crate::extensions::skills::SkillSource::Global,
        )
        .unwrap();
        for rel in case_list(&cases, "kept") {
            assert!(is_the_persons(&skill, Path::new(&rel)), "{rel}");
            assert!(
                is_the_persons(&skill, Path::new(&rel.to_uppercase())),
                "{rel}"
            );
        }
        for rel in case_list(&cases, "shipped") {
            assert!(!is_the_persons(&skill, Path::new(&rel)), "{rel}");
        }
    }

    /// v2 is longer than v1 (same as the skills repo's test).
    fn shipped_text(rel: &str, version: &str) -> String {
        let label = if version == "v1" {
            "v1"
        } else {
            "v2, a later release"
        };
        if rel.ends_with(".json") {
            format!("{{\"shipped\": \"{rel} {label}\"}}\n")
        } else {
            format!("// {rel} {label}\n")
        }
    }

    fn mine_text(rel: &str) -> String {
        format!("{{\n  \"mine\": \"{rel}\"\n}}\n")
    }

    /// A release as a repo zip: SKILL.md with the declaration, the shipped
    /// files, every kept path shipped too (a seed: the person's copy still
    /// wins), and the dropped files only in v1.
    fn release_zip(dir: &Path, cases: &serde_json::Value, version: &str) -> PathBuf {
        let mut files: Vec<(String, String)> = vec![(
            "SKILL.md".into(),
            format!("{}body {version}\n", cases["skill_md"].as_str().unwrap()),
        )];
        let mut rels = case_list(cases, "shipped");
        rels.extend(case_list(cases, "kept"));
        rels.push(cases["marker"].as_str().unwrap().to_string());
        if version == "v1" {
            rels.extend(case_list(cases, "dropped"));
        }
        files.extend(rels.into_iter().map(|rel| {
            let text = shipped_text(&rel, version);
            (rel, text)
        }));
        let named: Vec<(String, String)> = files
            .into_iter()
            .map(|(rel, text)| (format!("skills-main/demo/{rel}"), text))
            .collect();
        let borrowed: Vec<(&str, &str)> = named
            .iter()
            .map(|(n, t)| (n.as_str(), t.as_str()))
            .collect();
        write_zip_with(dir, &borrowed)
    }

    /// The same installed folder, with the same person's files in it, comes
    /// through an update with those files unchanged.
    #[test]
    fn an_update_keeps_every_file_of_the_persons() {
        let cases: serde_json::Value = serde_json::from_str(USER_STATE_CASES).unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("skills/demo");
        let (zips1, zips2) = (tmp.path().join("one"), tmp.path().join("two"));
        fs::create_dir_all(&zips1).unwrap();
        fs::create_dir_all(&zips2).unwrap();

        install_named_from_zip(&release_zip(&zips1, &cases, "v1"), "demo", "skills", &dir).unwrap();
        let (kept, shipped, dropped) = (
            case_list(&cases, "kept"),
            case_list(&cases, "shipped"),
            case_list(&cases, "dropped"),
        );
        let marker = cases["marker"].as_str().unwrap();
        for rel in &shipped {
            assert_eq!(
                fs::read_to_string(dir.join(rel)).unwrap(),
                shipped_text(rel, "v1"),
                "first install: {rel}"
            );
        }
        for rel in &kept {
            let path = dir.join(rel);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, mine_text(rel)).unwrap();
        }
        fs::write(dir.join(marker), "the person's marker").unwrap();

        install_named_from_zip(&release_zip(&zips2, &cases, "v2"), "demo", "skills", &dir).unwrap();

        let mut wrong = Vec::new();
        for rel in &kept {
            match fs::read_to_string(dir.join(rel)) {
                Ok(now) if now == mine_text(rel) => {}
                Ok(_) => wrong.push(format!("kept {rel}: OVERWRITTEN")),
                Err(_) => wrong.push(format!("kept {rel}: LOST")),
            }
        }
        if fs::read_to_string(dir.join(marker)).ok().as_deref() != Some("the person's marker") {
            wrong.push(format!("marker {marker}: changed"));
        }
        for rel in &shipped {
            if fs::read_to_string(dir.join(rel)).ok().as_deref()
                != Some(shipped_text(rel, "v2").as_str())
            {
                wrong.push(format!("shipped {rel}: not updated"));
            }
        }
        for rel in &dropped {
            if dir.join(rel).exists() {
                wrong.push(format!("dropped {rel}: left in place"));
            }
        }
        assert!(
            wrong.is_empty(),
            "an update changed what it must not, or missed what it must: {wrong:#?}"
        );
    }

    #[test]
    fn a_first_install_creates_the_skills_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let zip = write_zip(tmp.path(), REPO);
        let dir = tmp.path().join("new/skills/foo");
        install_named_from_zip(&zip, "foo", "skills", &dir).unwrap();
        assert!(dir.join("SKILL.md").is_file());
    }

    // ---- normalize_github_url ----

    #[test]
    fn test_normalize_https_url() {
        let result = normalize_github_url("https://github.com/linggen/skills").unwrap();
        assert_eq!(result, "https://github.com/linggen/skills");
    }

    #[test]
    fn test_normalize_https_url_with_git_suffix() {
        let result = normalize_github_url("https://github.com/linggen/skills.git").unwrap();
        assert_eq!(result, "https://github.com/linggen/skills");
    }

    #[test]
    fn test_normalize_https_url_with_trailing_slash() {
        let result = normalize_github_url("https://github.com/linggen/skills/").unwrap();
        assert_eq!(result, "https://github.com/linggen/skills");
    }

    #[test]
    fn test_normalize_shorthand() {
        let result = normalize_github_url("linggen/skills").unwrap();
        assert_eq!(result, "https://github.com/linggen/skills");
    }

    #[test]
    fn test_normalize_git_ssh() {
        let result = normalize_github_url("git@github.com:linggen/skills").unwrap();
        assert_eq!(result, "https://github.com/linggen/skills");
    }

    #[test]
    fn test_normalize_git_ssh_with_git_suffix() {
        let result = normalize_github_url("git@github.com:linggen/skills.git").unwrap();
        assert_eq!(result, "https://github.com/linggen/skills");
    }

    #[test]
    fn test_normalize_unsupported_url() {
        let err = normalize_github_url("https://gitlab.com/foo/bar").unwrap_err();
        assert!(err.to_string().contains("Only GitHub"));
    }

    // ---- parse_github_url ----

    #[test]
    fn test_parse_github_url_basic() {
        let (owner, repo) = parse_github_url("https://github.com/linggen/skills").unwrap();
        assert_eq!(owner, "linggen");
        assert_eq!(repo, "skills");
    }

    #[test]
    fn test_parse_github_url_with_extra_path() {
        let (owner, repo) =
            parse_github_url("https://github.com/linggen/skills/tree/main/foo").unwrap();
        assert_eq!(owner, "linggen");
        assert_eq!(repo, "skills");
    }

    #[test]
    fn test_parse_github_url_invalid() {
        let err = parse_github_url("https://github.com/onlyowner").unwrap_err();
        assert!(err.to_string().contains("Could not parse"));
    }

    // ---- build_github_zip_url ----

    #[test]
    fn test_build_zip_url_branch_name() {
        let url = build_github_zip_url("linggen", "skills", "main");
        assert_eq!(
            url,
            "https://github.com/linggen/skills/archive/refs/heads/main.zip"
        );
    }

    #[test]
    fn test_build_zip_url_full_ref() {
        let url = build_github_zip_url("linggen", "skills", "refs/heads/develop");
        assert_eq!(
            url,
            "https://github.com/linggen/skills/archive/refs/heads/develop.zip"
        );
    }

    #[test]
    fn test_build_zip_url_heads_prefix() {
        let url = build_github_zip_url("linggen", "skills", "heads/main");
        assert_eq!(
            url,
            "https://github.com/linggen/skills/archive/refs/heads/main.zip"
        );
    }

    #[test]
    fn test_build_zip_url_tags_prefix() {
        let url = build_github_zip_url("linggen", "skills", "tags/v1.0");
        assert_eq!(
            url,
            "https://github.com/linggen/skills/archive/refs/tags/v1.0.zip"
        );
    }

    // ---- skill_target_dir ----

    #[test]
    fn test_skill_target_dir_project() {
        let root = Path::new("/tmp/my-project");
        let result = skill_target_dir("my-skill", SkillScope::Project, Some(root)).unwrap();
        assert_eq!(
            result,
            PathBuf::from("/tmp/my-project/.linggen/skills/my-skill")
        );
    }

    #[test]
    fn test_skill_target_dir_project_no_root() {
        let err = skill_target_dir("my-skill", SkillScope::Project, None).unwrap_err();
        assert!(err.to_string().contains("Project root required"));
    }

    #[test]
    fn test_skill_target_dir_global() {
        let result = skill_target_dir("my-skill", SkillScope::Global, None).unwrap();
        let expected = crate::paths::global_skills_dir().join("my-skill");
        assert_eq!(result, expected);
    }

    // ---- SkillScope ----

    #[test]
    fn test_skill_scope_default() {
        assert_eq!(SkillScope::default(), SkillScope::Global);
    }

    #[test]
    fn test_skill_scope_serde() {
        let json = serde_json::to_string(&SkillScope::Global).unwrap();
        assert_eq!(json, "\"global\"");
        let parsed: SkillScope = serde_json::from_str("\"project\"").unwrap();
        assert_eq!(parsed, SkillScope::Project);
    }

    // ---- MarketplaceSkill serde ----

    #[test]
    fn test_marketplace_skill_serde() {
        let skill = MarketplaceSkill {
            skill_id: "my-skill".into(),
            name: "my-skill".into(),
            url: "https://github.com/linggen/skills".into(),
            description: Some("Memory skill".into()),
            install_count: 42,
            git_ref: Some("main".into()),
            content: None,
            updated_at: None,
            source_registry: Some("skills.sh".into()),
        };
        let json = serde_json::to_string(&skill).unwrap();
        let parsed: MarketplaceSkill = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.skill_id, "my-skill");
        assert_eq!(parsed.install_count, 42);
    }
}
