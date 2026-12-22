use crate::extensions::skills::marketplace;
use anyhow::{Context, Result};
use rust_embed::Embed;
use std::fs;
use std::path::PathBuf;

const GREEN: &str = "\x1b[32m";
const YELLOW: &str = "\x1b[33m";
const RESET: &str = "\x1b[0m";

/// All files under `agents/` are embedded at compile time.
#[derive(Embed)]
#[folder = "agents/"]
struct AgentAssets;

pub async fn run(_global: bool, _root: Option<PathBuf>) -> Result<()> {
    println!("ling init — setting up Linggen environment\n");

    // 1. Create ~/.linggen/ directory tree
    ensure_directories();

    // 2. Install default agent specs
    install_default_agents()?;
    install_default_missions()?;

    // 3. Create default config if missing
    ensure_default_config()?;

    // 4. The default skills for this OS (best-effort)
    install_default_skills().await;

    // 5. Run install scripts for skills that declare one
    run_skill_install_scripts();

    // 6. Summary
    println!();
    println!("{}Done!{} Linggen is ready.", GREEN, RESET);
    println!("  Run `ling` to start the server and open the web UI.");
    println!("  Run `ling doctor` to verify your setup.");

    Ok(())
}

/// Create all standard directories under ~/.linggen/ if they don't exist.
fn ensure_directories() {
    let dirs = [
        crate::paths::linggen_home().to_path_buf(),
        crate::paths::config_dir(),
        crate::paths::logs_dir(),
        crate::paths::global_agents_dir(),
        crate::paths::global_skills_dir(),
        crate::paths::global_missions_dir(),
    ];

    for dir in &dirs {
        match fs::create_dir_all(dir) {
            Ok(_) => {
                let rel = dir
                    .strip_prefix(crate::paths::linggen_home())
                    .map(|p| format!("~/.linggen/{}", p.display()))
                    .unwrap_or_else(|_| dir.display().to_string());
                println!("  {}[OK]{} {}", GREEN, RESET, rel);
            }
            Err(e) => {
                println!("  [ERR] {} — {}", dir.display(), e);
            }
        }
    }
}

/// Install (or update) built-in agent specs to `~/.linggen/agents/`.
/// Always overwrites to keep agents in sync with the binary version.
pub fn install_default_agents() -> Result<()> {
    let agents_dir = crate::paths::global_agents_dir();
    fs::create_dir_all(&agents_dir)?;

    let mut count = 0;
    for filename in AgentAssets::iter() {
        if let Some(file) = AgentAssets::get(&filename) {
            let dest = agents_dir.join(filename.as_ref());
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(&dest, file.data.as_ref())?;
            count += 1;
        }
    }

    println!(
        "  {}[OK]{} Installed {} default agent specs",
        GREEN, RESET, count
    );
    Ok(())
}

/// Seed new built-in missions and refresh the installed ones without
/// changing personal settings (`extensions::missions::builtin`). The
/// sentinel keeps deleted missions deleted.
pub fn install_default_missions() -> Result<()> {
    let dir = crate::paths::global_missions_dir();
    let count = crate::extensions::missions::builtin::sync(&dir)?;
    if count > 0 {
        println!(
            "  {}[OK]{} Installed or refreshed {} built-in mission file(s)",
            GREEN, RESET, count
        );
    }
    Ok(())
}

/// Create a default `linggen.runtime.toml` if no config file exists.
fn ensure_default_config() -> Result<()> {
    let (_, existing_path) = crate::config::Config::load_with_path()?;
    if let Some(path) = &existing_path {
        println!(
            "  {}[OK]{} Config already exists: {}",
            GREEN,
            RESET,
            path.display()
        );
        return Ok(());
    }

    let config = crate::config::Config::default();
    let path = config.save_runtime(None)?;
    println!(
        "  {}[OK]{} Created default config: {}",
        GREEN,
        RESET,
        path.display()
    );
    println!(
        "        {}Tip:{} Edit this file to add your model providers and API keys.",
        YELLOW, RESET
    );

    Ok(())
}

/// Skill folders an earlier release installed and no release ships now
/// (memory is inside `ling` since 2.3). `ling init` never runs an install
/// script for one and never warns about it; it leaves the folder on disk,
/// since it is the person's, and says so in one line.
const RETIRED_SKILLS: [&str; 1] = ["ling-mem"];

/// Said before the skills archive is fetched: it is large, and until it
/// arrives nothing else is printed.
const DOWNLOADING_SKILLS: &str =
    "Downloading skills from linggen/skills; this is a large download and may take minutes ...";

/// Run install scripts for any installed skills that declare an `install` field.
fn run_skill_install_scripts() {
    for line in run_install_scripts_in(&crate::paths::global_skills_dir()) {
        println!("{line}");
    }
}

/// The install scripts of the skills in `skills_dir`, run; the lines to
/// print. A retired skill's folder is left alone ([`RETIRED_SKILLS`]); a
/// folder with no `SKILL.md` is not a skill and has no script to run.
fn run_install_scripts_in(skills_dir: &std::path::Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(skills_dir) else {
        return Vec::new();
    };
    let mut folders: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    folders.sort();
    let mut lines = Vec::new();
    let mut ran = Vec::new();
    for path in folders {
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        if RETIRED_SKILLS.contains(&name.as_str()) {
            lines.push(format!(
                "  {GREEN}[OK]{RESET} Left skills/{name} as it is: retired, memory is inside ling."
            ));
            continue;
        }
        if !path.join("SKILL.md").is_file() {
            continue;
        }
        match crate::extensions::skills::run_install_script(&path) {
            Ok(Some(_)) => ran.push(name),
            Ok(None) => {} // no install script
            Err(e) => lines.push(format!(
                "  {YELLOW}[WARN]{RESET} Install script failed for {name}: {e}"
            )),
        }
    }
    if !ran.is_empty() {
        lines.push(format!(
            "  {GREEN}[OK]{RESET} Ran install scripts for: {}",
            ran.join(", ")
        ));
    }
    lines
}

/// Which skills Linggen puts on a machine by itself, by its OS
/// (`std::env::consts::OS`); `None`: none, and nothing is downloaded. The
/// skills repo holds apps, and an app is for a person's own computer: a
/// Linux engine is a server, whose owner adds the ones they want
/// (`ling skills add <name>`). Asked by `ling init` and by an engine's first
/// start; nothing else brings skills in unasked.
fn default_skills(os: &str) -> Option<marketplace::SkillPick<'static>> {
    match os {
        "linux" => None,
        _ => Some(marketplace::SkillPick::All),
    }
}

/// Said by `ling init` where no app is installed by itself.
const NO_DEFAULT_APPS: &str =
    "No apps are installed on Linux by default; add one with `ling skills add <name> --global`.";

/// Download the skills repo and put `pick` of it in `target_dir`; their names.
async fn fetch_default_skills(
    target_dir: &std::path::Path,
    pick: marketplace::SkillPick<'_>,
) -> Result<Vec<String>> {
    let zip_url = marketplace::build_github_zip_url("linggen", "skills", "main");
    let client = marketplace::http_client()?;
    let temp_zip = marketplace::download_to_temp(&client, &zip_url).await?;
    let installed = marketplace::extract_skills_from_zip(&temp_zip, target_dir, pick)
        .context("Failed to extract skills");
    let _ = fs::remove_file(&temp_zip);
    installed
}

/// `ling init`'s step: the default skills, best-effort.
async fn install_default_skills() {
    let Some(pick) = default_skills(std::env::consts::OS) else {
        println!("  {GREEN}[OK]{RESET} {NO_DEFAULT_APPS}");
        return;
    };
    println!("  [..] {DOWNLOADING_SKILLS}");
    match fetch_default_skills(&crate::paths::global_skills_dir(), pick).await {
        Ok(installed) if installed.is_empty() => {
            println!("  {YELLOW}[SKIP]{RESET} No skills found in repository");
        }
        Ok(installed) => println!(
            "  {GREEN}[OK]{RESET} Installed {} skills from linggen/skills",
            installed.len()
        ),
        Err(e) => println!("  {YELLOW}[SKIP]{RESET} Skills not installed: {e:#}"),
    }
}

/// An engine's first start with no skill installed: the default skills and
/// their install scripts. False when this machine is given none.
pub async fn install_skills_at_first_start() -> Result<bool> {
    let Some(pick) = default_skills(std::env::consts::OS) else {
        return Ok(false);
    };
    let skills_dir = crate::paths::global_skills_dir();
    tracing::info!("No skills found, auto-installing built-in skills...");
    fetch_default_skills(&skills_dir, pick).await?;
    for line in run_install_scripts_in(&skills_dir) {
        tracing::info!("{}", line.trim());
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn skill(dir: &std::path::Path, name: &str, md: Option<&str>) {
        let at = dir.join(name);
        std::fs::create_dir_all(&at).unwrap();
        if let Some(md) = md {
            std::fs::write(at.join("SKILL.md"), md).unwrap();
        }
    }

    /// The owner's case: a `ling-mem` folder left by an install older than
    /// 2.3 gives no warning and no script run, and stays on disk.
    #[test]
    fn the_retired_skill_folder_is_left_alone_without_a_warning() {
        let dir = tempfile::tempdir().unwrap();
        skill(dir.path(), "ling-mem", None);
        std::fs::write(dir.path().join("ling-mem/notes.txt"), "mine").unwrap();
        let lines = run_install_scripts_in(dir.path());
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(
            lines[0].contains("Left skills/ling-mem as it is"),
            "{lines:?}"
        );
        assert!(!lines.iter().any(|l| l.contains("WARN")));
        assert!(
            dir.path().join("ling-mem/notes.txt").is_file(),
            "nothing deleted"
        );
    }

    /// Even with a SKILL.md that declares a script, a retired skill is not run.
    #[test]
    fn a_retired_skill_with_an_install_script_is_not_run() {
        let dir = tempfile::tempdir().unwrap();
        let md = "---\nname: ling-mem\ndescription: x\ninstall: install.sh\n---\n";
        skill(dir.path(), "ling-mem", Some(md));
        std::fs::write(dir.path().join("ling-mem/install.sh"), "touch ran\n").unwrap();
        run_install_scripts_in(dir.path());
        assert!(!dir.path().join("ling-mem/ran").exists());
    }

    #[test]
    fn a_folder_without_a_skill_file_is_not_a_skill() {
        let dir = tempfile::tempdir().unwrap();
        skill(dir.path(), "leftover", None);
        assert!(run_install_scripts_in(dir.path()).is_empty());
    }

    #[test]
    fn a_skill_with_an_install_script_still_runs_it() {
        let dir = tempfile::tempdir().unwrap();
        let md = "---\nname: tool\ndescription: x\ninstall: install.sh\n---\n";
        skill(dir.path(), "tool", Some(md));
        std::fs::write(dir.path().join("tool/install.sh"), "touch ran\n").unwrap();
        let lines = run_install_scripts_in(dir.path());
        assert!(dir.path().join("tool/ran").exists(), "{lines:?}");
        assert!(
            lines[0].contains("Ran install scripts for: tool"),
            "{lines:?}"
        );
    }

    /// A Linux engine is given no app by itself; a Mac gets them all.
    #[test]
    fn linux_is_given_no_apps_and_a_mac_every_one() {
        assert!(default_skills("linux").is_none());
        assert!(matches!(
            default_skills("macos"),
            Some(marketplace::SkillPick::All)
        ));
        assert!(NO_DEFAULT_APPS.contains("ling skills add <name>"));
        assert!(NO_DEFAULT_APPS.split_whitespace().count() <= 20);
    }

    /// Both ways skills come in unasked (`ling init`, an engine's first
    /// start) go by `default_skills`: here it is asked, and `main.rs` holds
    /// no download of its own.
    #[test]
    fn the_skills_repo_is_fetched_whole_in_one_place() {
        let here = include_str!("init.rs");
        let here = &here[..here.find("#[cfg(test)]").unwrap()];
        assert_eq!(here.matches("SkillPick::All").count(), 1);
        assert_eq!(here.matches("extract_skills_from_zip(").count(), 1);
        let main = include_str!("../main.rs");
        assert!(!main.contains("SkillPick") && !main.contains("extract_skills_from_zip"));
    }

    #[test]
    fn the_download_notice_is_short_and_says_it_is_large() {
        assert!(DOWNLOADING_SKILLS.split_whitespace().count() <= 20);
        assert!(DOWNLOADING_SKILLS.contains("large"));
    }
}
