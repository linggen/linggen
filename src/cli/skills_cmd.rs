use crate::config::Config;
use crate::extensions::skills::marketplace::{self, SkillScope};
use anyhow::Result;
use std::path::PathBuf;

/// Notify the running server to reload skills (best-effort, no error if server isn't running).
async fn notify_reload(config: &Config) {
    let port = config.server.port();
    let url = format!("http://localhost:{}/api/skills/reload", port);
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(2))
        .build();
    if let Ok(client) = client {
        let _ = client.post(&url).send().await;
    }
}

#[derive(clap::Subcommand, Debug)]
pub enum SkillsAction {
    /// Install a skill
    Add {
        /// Skill name
        name: String,

        /// GitHub repository URL
        #[arg(long)]
        repo: Option<String>,

        /// Git ref (branch/tag)
        #[arg(long, alias = "ref")]
        git_ref: Option<String>,

        /// Install globally (~/.linggen/skills/)
        #[arg(long, default_value_t = false)]
        global: bool,

        /// Overwrite existing installation
        #[arg(long, default_value_t = false)]
        force: bool,

        /// Source registry (e.g. "clawhub")
        #[arg(long)]
        source: Option<String>,
    },
    /// Remove an installed skill
    Remove {
        /// Skill name
        name: String,

        /// Remove from global scope
        #[arg(long, default_value_t = false)]
        global: bool,
    },
    /// List installed skills
    List,
    /// Search the marketplace
    Search {
        /// Search query
        query: String,
    },
}

/// Where skill `name` lives: this machine's skills, or the project's here.
fn target_dir(name: &str, global: bool) -> Result<PathBuf> {
    if global {
        return marketplace::skill_target_dir(name, SkillScope::Global, None);
    }
    let project = crate::paths::resolve_workspace_root(None)?;
    marketplace::skill_target_dir(name, SkillScope::Project, Some(&project))
}

pub async fn run(action: SkillsAction, config: &Config) -> Result<()> {
    match action {
        SkillsAction::Add {
            name,
            repo,
            git_ref,
            global,
            force,
            source,
        } => {
            let target_dir = target_dir(&name, global)?;

            let msg = marketplace::install_skill(
                &name,
                repo.as_deref(),
                git_ref.as_deref(),
                &target_dir,
                force,
                source.as_deref(),
            )
            .await?;
            println!("{}", msg);
            notify_reload(config).await;
        }
        SkillsAction::Remove { name, global } => {
            let target_dir = target_dir(&name, global)?;

            let msg = marketplace::delete_skill(&name, &target_dir)?;
            println!("{}", msg);
            notify_reload(config).await;
        }
        SkillsAction::List => {
            println!("Installed skills:\n");
            let mut found = false;

            let dirs_to_scan: Vec<(PathBuf, &str)> = [
                Some((crate::paths::global_skills_dir(), "global")),
                crate::paths::resolve_workspace_root(None)
                    .ok()
                    .map(|ws| (ws.join(".linggen/skills"), "project")),
            ]
            .into_iter()
            .flatten()
            .collect();

            for (dir, source) in dirs_to_scan {
                if !dir.exists() {
                    continue;
                }
                let entries = match std::fs::read_dir(&dir) {
                    Ok(e) => e,
                    Err(_) => continue,
                };
                for entry in entries.filter_map(|e| e.ok()) {
                    let path = entry.path();
                    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("?");

                    // Check if it's a skill directory (has SKILL.md) or a .md file
                    let is_skill = if path.is_dir() {
                        path.join("SKILL.md").exists()
                    } else {
                        path.extension().is_some_and(|e| e == "md")
                    };

                    if is_skill {
                        println!("  {:30} ({})", name, source);
                        found = true;
                    }
                }
            }

            if !found {
                println!("  (none)");
            }
        }
        SkillsAction::Search { query } => {
            println!("Searching community skills for '{}' ...\n", query);
            let results = marketplace::search_community(&query).await?;
            if results.is_empty() {
                println!("  No results found.");
                return Ok(());
            }
            println!("  {:<30} {:<50} DESCRIPTION", "NAME", "URL");
            println!("  {}", "-".repeat(100));
            for skill in &results {
                let desc = skill
                    .description
                    .as_deref()
                    .unwrap_or("")
                    .chars()
                    .take(40)
                    .collect::<String>();
                println!("  {:<30} {:<50} {}", skill.name, skill.url, desc);
            }
            println!("\n  {} result(s)", results.len());
        }
    }

    Ok(())
}
