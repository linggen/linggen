//! `ling mem scan [WINDOW]` — walk one day's local session logs (Claude Code,
//! Codex, OpenClaw, Linggen) into the scan candidates file,
//! `~/.linggen/memory/.scan-output.jsonl`. No model, no network, no store:
//! it runs the same with the engine up or stopped.
//!
//! The work is four bash scripts (`crates/linggen-memory/scan/`), embedded
//! here. Each run writes them into a private temporary folder (mode 0700,
//! removed afterwards) and runs `bash scan.sh` there. They are not piped to
//! bash: they find each other beside themselves by path, so they must exist
//! as files — and a folder only this user can open means nothing can swap one
//! between the write and the run. The output file, its header line, the
//! summary line on stdout and the exit codes are the scripts' own.

use clap::Args;
use std::process::Command;

/// The scripts, by the file names they look for.
const SCRIPTS: [(&str, &str); 4] = [
    ("scan.sh", include_str!("../../scan/scan.sh")),
    (
        "collect_sessions.sh",
        include_str!("../../scan/collect_sessions.sh"),
    ),
    (
        "extract_session.sh",
        include_str!("../../scan/extract_session.sh"),
    ),
    (
        "linggen_rows.sh",
        include_str!("../../scan/linggen_rows.sh"),
    ),
];

/// What the scripts run on.
const TOOLS: [&str; 3] = ["bash", "jq", "perl"];

#[derive(Debug, Args)]
pub struct ScanArgs {
    /// One day, `YYYY-MM-DD`; or a window back from today: `today`/`24h`
    /// (the default), `week`, `month`, `<n>d`, `<n>w`, `<n>m`, `<n>y`.
    pub window: Option<String>,
    /// List one day's sessions as NDJSON without writing candidates.
    #[arg(long)]
    pub sessions: bool,
    /// Print one session as filtered text; requires --source.
    #[arg(long)]
    pub extract: Option<String>,
    /// Session source: CC, Codex, OpenClaw, or Linggen.
    #[arg(long)]
    pub source: Option<String>,
    /// Extract messages from this day (YYYY-MM-DD; default today).
    #[arg(long)]
    pub day: Option<String>,
    /// Maximum transcript bytes (0 means unlimited).
    #[arg(long)]
    pub max_chars: Option<String>,
}

/// A scan that did not succeed: the status to exit with, and the one line to
/// print — none when the scripts already printed their own.
#[derive(Debug)]
pub struct ScanExit {
    pub code: i32,
    pub line: Option<String>,
}

impl std::fmt::Display for ScanExit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.line {
            Some(line) => f.write_str(line),
            None => write!(f, "scan exited with status {}", self.code),
        }
    }
}

impl std::error::Error for ScanExit {}

/// `readable`: a file naming, one per line, the Linggen sessions the account
/// the scan runs for may read (the engine's rule, asked by its caller); the
/// scan reads no other of Linggen's own sessions.
pub fn run(
    args: ScanArgs,
    owner_account: Option<&str>,
    local_owner: &str,
    linggen_home: &std::path::Path,
    readable: &std::path::Path,
) -> anyhow::Result<()> {
    let (script, script_args) = select_script(args)?;
    if let Some(tool) = TOOLS.iter().find(|t| !on_path(t)) {
        return Err(ScanExit {
            code: 1,
            line: Some(format!("ling mem scan needs {tool}, which is not on PATH")),
        }
        .into());
    }
    let dir = tempfile::Builder::new()
        .prefix("ling-mem-scan-")
        .tempdir()?;
    for (name, text) in SCRIPTS {
        std::fs::write(dir.path().join(name), text)?;
    }
    let status = Command::new("bash")
        .arg(dir.path().join(script))
        .args(script_args)
        .env("LINGGEN_SCAN_OWNER_ID", owner_account.unwrap_or_default())
        .env("LINGGEN_SCAN_LOCAL_ID", local_owner)
        .env("LINGGEN_SCAN_SESSIONS", readable)
        .env("LINGGEN_HOME", linggen_home)
        .status()?;
    match status.code() {
        Some(0) => Ok(()),
        code => Err(ScanExit {
            code: code.unwrap_or(1),
            line: None,
        }
        .into()),
    }
}

fn select_script(args: ScanArgs) -> Result<(&'static str, Vec<String>), ScanExit> {
    let refuse = |line: &str| ScanExit {
        code: 2,
        line: Some(format!("ling mem scan {line}")),
    };
    if args.sessions && args.extract.is_some() {
        return Err(refuse("--extract cannot be combined with --sessions"));
    }
    if let Some(file) = args.extract {
        if args.window.is_some() {
            return Err(refuse("--extract does not take a window"));
        }
        let source = args
            .source
            .ok_or_else(|| refuse("--extract needs --source"))?;
        if !["CC", "Codex", "OpenClaw", "Linggen"].contains(&source.as_str()) {
            return Err(refuse("--source must be CC, Codex, OpenClaw, or Linggen"));
        }
        if args.day.as_deref().is_some_and(|day| !is_day(day)) {
            return Err(refuse("--day needs one day, YYYY-MM-DD"));
        }
        if args
            .max_chars
            .as_deref()
            .is_some_and(|n| n.is_empty() || !n.bytes().all(|b| b.is_ascii_digit()))
        {
            return Err(refuse("--max-chars needs a non-negative whole number"));
        }
        let mut values = vec![file, source];
        if args.day.is_some() || args.max_chars.is_some() {
            // Empty invokes the script's own local-date default.
            values.push(args.day.unwrap_or_default());
        }
        values.extend(args.max_chars);
        return Ok(("extract_session.sh", values));
    }
    for (option, present) in [
        ("--source", args.source.is_some()),
        ("--day", args.day.is_some()),
        ("--max-chars", args.max_chars.is_some()),
    ] {
        if present {
            return Err(refuse(&format!("{option} needs --extract")));
        }
    }
    if args.sessions && !args.window.as_deref().is_some_and(is_day) {
        return Err(refuse("--sessions needs one day, YYYY-MM-DD"));
    }
    Ok((
        if args.sessions {
            "collect_sessions.sh"
        } else {
            "scan.sh"
        },
        args.window.into_iter().collect(),
    ))
}

fn is_day(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() == 10
        && bytes.iter().enumerate().all(|(i, b)| match i {
            4 | 7 => *b == b'-',
            _ => b.is_ascii_digit(),
        })
}

/// Is `tool` a file in one of `$PATH`'s folders?
fn on_path(tool: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|paths| std::env::split_paths(&paths).any(|d| d.join(tool).is_file()))
}
