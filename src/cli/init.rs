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

    // 4. Download default skills (best-effort)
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
        let name = path.file_name().unwrap_or_default().to_string_lossy().to_string();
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

/// Download skills from the linggen/skills GitHub repo (best-effort).
async fn install_default_skills() {
    let target_dir = crate::paths::global_skills_dir();

    println!("  [..] {DOWNLOADING_SKILLS}");
    let (owner, repo) = ("linggen", "skills");
    let zip_url = marketplace::build_github_zip_url(owner, repo, "main");

    let client = match marketplace::http_client() {
        Ok(c) => c,
        Err(_) => {
            println!(
                "  {}[SKIP]{} Skills download (could not create HTTP client)",
                YELLOW, RESET
            );
            return;
        }
    };

    match marketplace::download_to_temp(&client, &zip_url).await {
        Ok(temp_zip) => {
            match marketplace::extract_skills_from_zip(
                &temp_zip,
                &target_dir,
                marketplace::SkillPick::All,
            )
            .context("Failed to extract skills")
            {
                Ok(installed) if !installed.is_empty() => {
                    println!(
                        "  {}[OK]{} Installed {} skills from linggen/skills",
                        GREEN,
                        RESET,
                        installed.len()
                    );
                }
                Ok(_) => {
                    println!("  {}[SKIP]{} No skills found in repository", YELLOW, RESET);
                }
                Err(e) => {
                    println!(
                        "  {}[SKIP]{} Skills extraction failed: {}",
                        YELLOW, RESET, e
                    );
                }
            }
            let _ = fs::remove_file(&temp_zip);
        }
        Err(_) => {
            println!(
                "  {}[SKIP]{} Skills download failed (offline or repo unavailable)",
                YELLOW, RESET
            );
        }
    }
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
        assert!(lines[0].contains("Left skills/ling-mem as it is"), "{lines:?}");
        assert!(!lines.iter().any(|l| l.contains("WARN")));
        assert!(dir.path().join("ling-mem/notes.txt").is_file(), "nothing deleted");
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
        assert!(lines[0].contains("Ran install scripts for: tool"), "{lines:?}");
    }

    #[test]
    fn the_download_notice_is_short_and_says_it_is_large() {
        assert!(DOWNLOADING_SKILLS.split_whitespace().count() <= 20);
        assert!(DOWNLOADING_SKILLS.contains("large"));
    }
}
