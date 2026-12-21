mod cli;
#[cfg(test)]
mod permission_lock_tests;
#[cfg(test)]
mod persona_language_tests;
#[cfg(test)]
mod structure_lock_tests;
mod server;

// The engine's modules, by the names the server and the CLI use for them
// (`crate::engine::…`, `crate::config::…`).
use linggen_engine::{
    account, assets, cannot_run, config, credentials, engine, extensions, hf_fetch, hf_mirror, js_runtime, language,
    host_plugins, live, logging, mcp_client, memory_host, message, mirror, notes, paths, perception,
    provider, reach, runtime, senses, state_fs, telemetry, util,
};

use crate::config::Config;
use anyhow::Result;
use clap::{Parser, Subcommand};
use std::sync::Arc;

#[derive(Parser, Debug)]
#[command(name = "ling", version)]
#[command(about = "Linggen — the root system for AI agents", long_about = None)]
struct Cli {
    /// Workspace root. If omitted, detects by walking up for .git.
    #[arg(long, global = true)]
    root: Option<std::path::PathBuf>,

    /// Host address to bind to (overrides config; default: 127.0.0.1)
    #[arg(long, global = true)]
    host: Option<String>,

    /// Port for the server (env: LINGGEN_PORT). Precedence: this flag >
    /// LINGGEN_PORT > `[server].port` in linggen.toml > built-in default.
    #[arg(long, global = true, env = "LINGGEN_PORT")]
    port: Option<u16>,

    /// Override skill discovery dir (default: ~/.linggen/skills/). Used by bundled apps.
    #[arg(long, global = true)]
    skills_dir: Option<std::path::PathBuf>,

    /// Ignored since 2.3: the engine hosts memory and stays up. Still accepted,
    /// because app shells before 2.3 pass it.
    #[arg(long, global = true)]
    idle_shutdown_secs: Option<u64>,

    /// Web UI foreground (no daemon). For dev/debugging.
    #[arg(long, default_value_t = false, hide = true)]
    web: bool,

    /// Run as background daemon (legacy, same as bare `ling`)
    #[arg(short, long, default_value_t = false, hide = true)]
    daemon: bool,

    /// Enable dev mode (proxy static assets from Vite dev server)
    #[arg(long, default_value_t = false)]
    dev: bool,

    #[cfg(feature = "test-support")]
    #[arg(long, hide = true)]
    test_fetch_fixture: Option<std::net::SocketAddr>,

    #[cfg(feature = "test-support")]
    #[arg(long, hide = true)]
    test_prepare_empty: bool,

    #[command(subcommand)]
    cmd: Option<Command>,
}

#[derive(Subcommand, Debug)]
enum Command {
    /// Stop background daemon
    Stop,
    /// Show status and diagnose installation health
    Status,
    /// Alias for status
    #[command(hide = true)]
    Doctor,
    /// Set up ~/.linggen/ environment (directories, agents, config, skills)
    Init,
    /// Install/update the ling binary to latest
    Install,
    /// Update the ling binary to latest and restart a running engine on it (keeps the previous as ling.prev)
    Update {
        /// Swap back to the previous binary (ling.prev)
        #[arg(long)]
        rollback: bool,
    },
    /// Restart the running engine on a build; this session and every turn the
    /// restart interrupts continue afterwards
    Restart {
        /// The ling binary to restart on (e.g. target/release/ling)
        #[arg(long)]
        binary: std::path::PathBuf,
        /// Seconds to wait for other sessions' turns to finish first
        #[arg(long, default_value_t = 120)]
        wait: u64,
    },
    /// The detached helper `ling restart` asks the engine to start
    #[command(hide = true)]
    EngineRestart {
        #[arg(long, required_unless_present = "current", conflicts_with = "current")]
        binary: Option<std::path::PathBuf>,
        #[arg(long, conflicts_with = "binary")]
        current: bool,
        #[arg(long)]
        pid: u32,
        #[arg(long)]
        host: String,
        #[arg(long)]
        port: u16,
    },
    /// Manage skills
    Skills {
        #[command(subcommand)]
        action: SkillsAction,
    },
    /// Run Claude Code on Linggen's models (args pass through to `claude`)
    Claude {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Manage ChatGPT OAuth authentication
    Auth {
        #[command(subcommand)]
        action: AuthAction,
    },
    /// Let anyone on this machine's network in as the owner, with no pairing
    /// (for a shared box with no screen): on, off, or show. In force at once.
    OpenLan {
        #[command(subcommand)]
        action: OpenLanAction,
    },
    /// Manage the linggen.dev account (sign-in, subscriptions, machine link)
    Account {
        #[command(subcommand)]
        action: AccountAction,
    },
    /// Memory's data verbs: `ling mem search …`, `ling mem add …`, `ling mem list`, …
    /// (`ling mem --help` lists them). Runs against the engine when it is up,
    /// else on the store directly.
    #[command(disable_help_flag = true)]
    Mem {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
}

#[derive(Subcommand, Debug)]
enum AccountAction {
    /// Sign in to linggen.dev (browser flow; the web UI does the same thing)
    Login,
    /// Sign out (remove account.toml)
    Logout,
    /// Show account + subscription/trial status
    Status,
}

#[derive(Subcommand, Debug)]
enum OpenLanAction {
    /// Anyone on this network may use this Linggen, as the owner
    On,
    /// Back to pairing: only paired devices and this machine
    Off,
    /// Say whether it is on
    Show,
}

#[derive(Subcommand, Debug)]
enum AuthAction {
    /// Login with ChatGPT (auto-detects browser availability)
    Login,
    /// Logout (clear stored tokens)
    Logout,
    /// Show authentication status
    Status,
}

#[derive(Subcommand, Debug)]
enum SkillsAction {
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

/// A runtime worker's stack. Tokio's own is 2 MiB, and a turn's future (the agent loop, a tool call
/// inside it) nests near that in a debug build: on Linux one overflowed it at a tool call of an app's turn
/// (the CI system tests, 2026-12-19), and with 1 MiB a Mac overflows at a plain turn. 8 MiB is what Linux
/// and macOS give a main thread.
const WORKER_STACK: usize = 8 * 1024 * 1024;

fn main() -> Result<()> {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_stack_size(WORKER_STACK)
        .build()?
        .block_on(run())
}

async fn run() -> Result<()> {
    let (config, config_path) = Config::load_with_path().unwrap_or_else(|e| {
        eprintln!("Warning: failed to load config, using defaults: {e}");
        (Config::default(), None)
    });

    let cli = Cli::parse();
    #[cfg(feature = "test-support")]
    if cli.test_prepare_empty {
        println!("fixture has no work");
        std::process::exit(linggen_engine::extensions::missions::NOTHING_TO_DO);
    }
    #[cfg(feature = "test-support")]
    if let Some(addr) = cli.test_fetch_fixture {
        crate::engine::web_fetch::allow_fixture_host(addr)?;
    }
    let global_root = cli.root;
    let global_host = cli.host;
    let global_port = cli.port;

    if let Some(dir) = cli.skills_dir.clone() {
        crate::paths::set_skills_dir_override(dir);
    }

    // Lightweight subcommands — no tracing/AgentManager needed.
    match &cli.cmd {
        Some(Command::Doctor) => {
            return cli::status::run(&config, config_path.as_deref()).await;
        }
        Some(Command::Stop) => {
            return cli::daemon::stop_agent().await;
        }
        Some(Command::Status) => {
            return cli::status::run(&config, config_path.as_deref()).await;
        }
        Some(Command::Init) => {
            return cli::init::run(true, None).await;
        }
        Some(Command::Install) => {
            let engine = (config.server.host(), config.server.port());
            return cli::self_update::run(false, engine).await;
        }
        Some(Command::Update { rollback }) => {
            let engine = (config.server.host(), config.server.port());
            return cli::self_update::run(*rollback, engine).await;
        }
        Some(Command::Claude { args }) => {
            return cli::claude::run(config.server.port(), args).await;
        }
        Some(Command::Mem { args }) => {
            return cli::mem::run(args.clone()).await;
        }
        Some(Command::Restart { binary, wait }) => {
            return cli::restart::request(config.server.port(), binary, *wait).await;
        }
        Some(Command::EngineRestart { binary, current: _, pid, host, port }) => {
            return cli::restart::helper(binary.as_deref(), *pid, host.clone(), *port).await;
        }
        Some(Command::OpenLan { action }) => {
            let action = match action {
                OpenLanAction::On => cli::open_lan::Action::On,
                OpenLanAction::Off => cli::open_lan::Action::Off,
                OpenLanAction::Show => cli::open_lan::Action::Show,
            };
            return cli::open_lan::run(action, &config, global_port.unwrap_or(config.server.port())).await;
        }
        Some(Command::Account { action }) => {
            return match action {
                AccountAction::Login => cli::account::run_login().await,
                AccountAction::Logout => cli::account::run_logout().await,
                AccountAction::Status => cli::account::run_status().await,
            };
        }
        Some(Command::Auth { action }) => {
            match action {
                AuthAction::Login => {
                    crate::provider::codex_auth::browser_login().await?;
                    println!("ChatGPT OAuth login successful.");
                }
                AuthAction::Logout => {
                    let manager = crate::provider::codex_auth::CodexAuthManager::new();
                    manager.logout().await?;
                    println!("ChatGPT OAuth tokens cleared.");
                }
                AuthAction::Status => {
                    let tokens = crate::provider::codex_auth::CodexAuthTokens::load(
                        &crate::provider::codex_auth::codex_auth_file(),
                    );
                    if tokens.is_valid() {
                        println!("Authenticated via ChatGPT OAuth.");
                        if let Some(ref account_id) = tokens.account_id {
                            println!("  Account ID: {}", account_id);
                        }
                        if let Some(ref last) = tokens.last_refresh {
                            println!("  Last refresh: {}", last);
                        }
                        if tokens.needs_refresh() {
                            println!("  Status: Needs refresh (will auto-refresh on next use)");
                        } else {
                            println!("  Status: Valid");
                        }
                    } else {
                        println!(
                            "Not authenticated. Run `ling auth login` to sign in with ChatGPT."
                        );
                    }
                }
            }
            return Ok(());
        }
        Some(Command::Skills { action }) => {
            let sa = match action {
                SkillsAction::Add {
                    name,
                    repo,
                    git_ref,
                    global,
                    force,
                    source,
                } => cli::skills_cmd::SkillsAction::Add {
                    name: name.clone(),
                    repo: repo.clone(),
                    git_ref: git_ref.clone(),
                    global: *global,
                    force: *force,
                    source: source.clone(),
                },
                SkillsAction::Remove { name, global } => cli::skills_cmd::SkillsAction::Remove {
                    name: name.clone(),
                    global: *global,
                },
                SkillsAction::List => cli::skills_cmd::SkillsAction::List,
                SkillsAction::Search { query } => cli::skills_cmd::SkillsAction::Search {
                    query: query.clone(),
                },
            };
            return cli::skills_cmd::run(sa, &config).await;
        }
        _ => {}
    }

    // Default (bare `ling`) or --daemon: start background daemon + open browser
    if cli.daemon || (!cli.web && cli.cmd.is_none()) {
        let daemon_host = global_host.clone().or_else(|| {
            // Pass the configured host on only when it isn't the default —
            // `start_agent` treats `None` as "whatever the config says".
            let h = config.server.host();
            (h != "127.0.0.1").then_some(h)
        });
        cli::daemon::start_agent(&config, global_port, daemon_host, global_root).await?;
        // Open browser on macOS
        let port = global_port.unwrap_or(config.server.port());
        let url = format!("http://localhost:{}", port);
        #[cfg(target_os = "macos")]
        {
            let _ = std::process::Command::new("open").arg(&url).spawn();
        }
        #[cfg(target_os = "linux")]
        {
            // Skip browser open on headless/SSH sessions (no DISPLAY or WAYLAND_DISPLAY)
            if std::env::var("DISPLAY").is_ok() || std::env::var("WAYLAND_DISPLAY").is_ok() {
                let _ = std::process::Command::new("xdg-open").arg(&url).spawn();
            }
        }
        return Ok(());
    }

    // Full commands — need tracing.
    let log_dir = match logging::setup_tracing_with_settings(logging::LoggingSettings {
        level: config.logging.level.as_deref(),
        directory: config.logging.directory.as_deref(),
        retention_days: config.logging.retention_days,
    }) {
        Ok(path) => Some(path),
        Err(err) => {
            eprintln!("Failed to initialize logging: {err}");
            None
        }
    };

    match cli.cmd {
        // --web (foreground mode)
        None => {
            let ws_root = crate::paths::resolve_workspace_root(global_root)?;
            let (cfg_host, cfg_port) = config.server.addr();
            let port = global_port.unwrap_or(cfg_port);
            let host = global_host.clone().unwrap_or(cfg_host);
            // Captured before the config moves into the manager below.
            let migrated_legacy_addr = config.server.migrated_legacy_addr;
            let config_problems = config.problems.clone();

            // Memory is hosted in this process: open its store before the
            // listener binds; the engine's own memory calls reach it
            // in-process (`memory_host::post_verb`).
            memory_host::start(port).await;

            // Install/update built-in agent specs to ~/.linggen/agents/
            if let Err(e) = cli::init::install_default_agents() {
                tracing::warn!("Failed to install default agents: {e}");
            }
            // Refresh built-in instructions before loading missions. The
            // sentinel keeps a deleted mission from being seeded again.
            if let Err(e) = cli::init::install_default_missions() {
                tracing::warn!("Failed to install built-in missions: {e}");
            }

            let skills = Arc::new(extensions::skills::SkillLoader::new());
            let agent_loader = Arc::new(extensions::agents::AgentLoader::new());
            let missions = Arc::new(extensions::missions::MissionLoader::new());
            let config_dir = config_path
                .as_ref()
                .and_then(|p| p.parent().map(|d| d.to_path_buf()));
            let interface_mode = engine::InterfaceMode::Web;

            let (manager, rx) = engine::agent::AgentManager::new(
                config,
                config_dir,
                skills.clone(),
                agent_loader,
                missions.clone(),
                interface_mode,
            );

            // Boot: the first read, before any session. Every later change
            // of skills goes through `server::api::skills::skills_changed`.
            let _ = skills.load_all(Some(&ws_root)).await;

            // Auto-install built-in skills if none found
            if skills.list_skills().await.is_empty() {
                let sm = skills.clone();
                let ws = ws_root.clone();
                let missions = missions.clone();
                tokio::spawn(async move {
                    tracing::info!("No skills found, auto-installing built-in skills...");
                    if let Err(e) = auto_install_builtin_skills().await {
                        tracing::warn!("Auto-install skills failed: {e}");
                        return;
                    }
                    let _ = sm.load_all(Some(&ws)).await;
                    missions.reload();
                    tracing::info!("Built-in skills installed");
                });
            }

            let _ = manager.get_or_create_project(ws_root.clone()).await?;

            if cli.web {
                // Web UI foreground
                // One pidfile whichever way the server was launched: `ling
                // daemon` records the child it spawned, and the child records
                // itself here — so `ling status` never reads a pid from a
                // previous life (it showed a July pid on 2026-09-01).
                let pid_file = cli::daemon::agent_pid_file();
                if let Err(e) = std::fs::write(&pid_file, std::process::id().to_string()) {
                    tracing::warn!("Could not write {}: {e}", pid_file.display());
                }
                tracing::info!("--- Linggen Agent Startup ---");
                if let Some(path) = config_path.as_ref() {
                    tracing::info!("Config File: {}", path.display());
                } else {
                    tracing::info!("Config File: (default)");
                }
                // What the load set right instead of refusing the config.
                for problem in &config_problems {
                    tracing::error!("[config] {problem}");
                }
                tracing::info!("Workspace Root: {}", ws_root.display());
                tracing::info!("Server Address: {host}:{port}");
                if migrated_legacy_addr {
                    tracing::info!(
                        "[server] host/port are superseded by `url = \"{host}:{port}\"` \
                         — still honoured, write the one field when convenient"
                    );
                }
                if let Some(dir) = log_dir.as_ref() {
                    tracing::info!("Log Directory: {}", dir.display());
                }

                let config_snap = manager.get_config_snapshot().await;
                tracing::info!("Max Tool Iterations: {}", config_snap.agent.max_iters);

                {
                    let models_guard = manager.models.read().await;
                    let models = models_guard.list_models();
                    tracing::info!("Configured Models ({}):", models.len());
                    for m in models {
                        tracing::info!(
                            "  - ID: {}, Provider: {}, Model: {}, URL: {}",
                            m.id,
                            m.provider,
                            m.model,
                            m.url
                        );
                    }
                }

                let agents = manager.list_agents(&ws_root).await?;
                tracing::info!("Active Agents ({}):", agents.len());
                for a in agents {
                    tracing::info!("  - Name: {}, Tools: {:?}", a.name, a.tools);
                }
                tracing::info!("------------------------------");

                server::start_server(
                    manager,
                    skills,
                    missions,
                    &host,
                    port,
                    cli.dev,
                    cli.idle_shutdown_secs,
                    rx,
                )
                .await?;
                let _ = std::fs::remove_file(&pid_file);
            }
        }

        // Already handled above
        Some(Command::Doctor)
        | Some(Command::Stop)
        | Some(Command::Status)
        | Some(Command::Init)
        | Some(Command::Install)
        | Some(Command::Update { .. })
        | Some(Command::Skills { .. })
        | Some(Command::Auth { .. })
        | Some(Command::Account { .. })
        | Some(Command::OpenLan { .. })
        | Some(Command::Claude { .. })
        | Some(Command::Mem { .. })
        | Some(Command::Restart { .. })
        | Some(Command::EngineRestart { .. }) => unreachable!(),
    }

    Ok(())
}

async fn auto_install_builtin_skills() -> Result<()> {
    let target = crate::paths::global_skills_dir();
    let zip_url = extensions::marketplace::build_github_zip_url("linggen", "skills", "main");
    let client = extensions::marketplace::http_client()?;
    let temp_zip = extensions::marketplace::download_to_temp(&client, &zip_url).await?;
    let result = extensions::marketplace::extract_skills_from_zip(
        &temp_zip,
        &target,
        extensions::marketplace::SkillPick::All,
    );
    let _ = std::fs::remove_file(&temp_zip);
    result?;
    // Run install scripts for all newly installed skills.
    if let Ok(entries) = std::fs::read_dir(&target) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if let Err(e) = extensions::skills::run_install_script(&path) {
                    tracing::warn!(skill = %path.display(), err = %e, "Install script failed");
                }
            }
        }
    }
    Ok(())
}
