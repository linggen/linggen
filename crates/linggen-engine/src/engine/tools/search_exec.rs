use super::foreground_shell::Ran;
use super::tool_helpers::{build_globset, expand_file_tool_path, to_rel_string};
use super::{ceil_char_boundary, floor_char_boundary, SearchMatch, ToolResult, Tools};
use anyhow::Result;
use grep::matcher::Matcher;
use grep::regex::RegexMatcher;
use grep::searcher::sinks::UTF8;
use grep::searcher::Searcher;
use ignore::WalkBuilder;
use serde::Deserialize;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Duration;

#[derive(Debug, Deserialize)]
pub(super) struct SearchArgs {
    pub(super) query: String,
    pub(super) path: Option<String>,
    pub(super) globs: Option<Vec<String>>,
    pub(super) max_results: Option<usize>,
}

#[derive(Debug, Deserialize)]
pub(super) struct RunCommandArgs {
    pub(super) cmd: String,
    pub(super) timeout_ms: Option<u64>,
    /// Start it beside the chat and return at once
    /// (doc/background-tasks-spec.md).
    #[serde(default)]
    pub(super) run_in_background: bool,
    #[serde(skip)]
    pub(super) cancel_flag: Option<Arc<AtomicBool>>,
    /// The app this command is run for (a `bash` app's entry): it is told
    /// where its account's data is (`AppReach::apply_command_env`).
    #[serde(skip)]
    pub(super) app: Option<AppCommand>,
}

/// An app a command is run for: the use's reach, the app's folder and its
/// declared `sync.dir`.
#[derive(Debug)]
pub(super) struct AppCommand {
    pub(super) reach: crate::account::data::AppReach,
    pub(super) skill_dir: Option<std::path::PathBuf>,
    pub(super) sync: Option<String>,
}

/// How much of one matching line is handed back. A minified file is one line
/// of a megabyte: a match in it is worth its surroundings, not the file.
const MAX_SNIPPET_BYTES: usize = 500;

/// A matching line as the model is shown it: whole, or for a long one the
/// part around the first match, saying how long the line is.
fn snippet_of(matcher: &RegexMatcher, line: &str) -> String {
    if line.len() <= MAX_SNIPPET_BYTES {
        return line.to_string();
    }
    let at = matcher
        .find(line.as_bytes())
        .ok()
        .flatten()
        .map_or(0, |found| found.start());
    let start = at
        .saturating_sub(MAX_SNIPPET_BYTES / 4)
        .min(line.len() - MAX_SNIPPET_BYTES);
    let start = ceil_char_boundary(line, start);
    let end = floor_char_boundary(line, start + MAX_SNIPPET_BYTES);
    format!(
        "{}{}{} [part of a line of {} bytes]",
        if start > 0 { "…" } else { "" },
        &line[start..end],
        if end < line.len() { "…" } else { "" },
        line.len()
    )
}

/// SIGTERM then SIGKILL the child's whole process group. A shell command is
/// a pipeline, not one process — killing only the shell leaves its children
/// running and holding the output pipes open.
pub(crate) fn kill_process_group(child: &std::process::Child) {
    #[cfg(unix)]
    {
        let pid = child.id() as i32;
        unsafe {
            libc::killpg(pid, libc::SIGTERM);
        }
        std::thread::sleep(Duration::from_millis(100));
        unsafe {
            libc::killpg(pid, libc::SIGKILL);
        }
    }
    #[cfg(not(unix))]
    {
        // On non-unix, we can't use killpg; the caller already uses child.kill().
        let _ = child;
    }
}

/// Raises its flag when it goes, at the end of a call or when the call is
/// dropped; a command still waited on is then killed.
struct CancelWhenDropped(Arc<AtomicBool>);

impl Drop for CancelWhenDropped {
    fn drop(&mut self) {
        self.0.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

impl Tools {
    pub(super) async fn search_rg(&self, args: SearchArgs) -> Result<ToolResult> {
        self.run_blocking("search_rg", move |tools| tools.search_rg_inner(args))
            .await
    }

    /// Watch a foreground Bash as a background task if Steer or the
    /// foreground limit moved it (`foreground_shell.rs`). Every command a
    /// tool runs in the foreground comes here — Bash, a `bash` app — so it
    /// runs off the runtime's workers, under the foreground limit, and is
    /// killed when its call is dropped (Stop drops it): the guard raises the
    /// flag the shell's wait reads.
    pub(super) async fn run_command(&self, mut args: RunCommandArgs) -> Result<ToolResult> {
        let cancel = args.cancel_flag.get_or_insert_with(Default::default).clone();
        let _cancel_when_dropped = CancelWhenDropped(cancel);
        let ran = self
            .run_blocking("run_command", move |tools| tools.run_foreground_shell(args))
            .await?;
        match ran {
            Ran::Done(result) => Ok(result),
            Ran::Moved(moved) => self.watch_moved(moved).await,
        }
    }

    fn search_rg_inner(&self, args: SearchArgs) -> Result<ToolResult> {
        let globset = build_globset(args.globs.as_deref())?;
        let max_results = args.max_results.unwrap_or(200);

        let matcher = RegexMatcher::new(&args.query).or_else(|_| {
            let escaped = regex::escape(&args.query);
            RegexMatcher::new(&escaped)
                .map_err(|e| anyhow::anyhow!("invalid search pattern '{}': {}", args.query, e))
        })?;

        let mut matches = Vec::new();
        let mut searcher = Searcher::new();
        let cwd = self.cwd();
        let root = args.path.as_ref().map_or_else(
            || cwd.clone(),
            |path| cwd.join(expand_file_tool_path(path, dirs::home_dir().as_deref())),
        );
        // The engine gate checks the requested root as it checks Read. Check
        // again here before walking: the walk filter need not visit its root.
        if args.path.is_some() && !self.permits_read(&root) {
            anyhow::bail!("This path was not approved for reading.");
        }
        let glob_root = if root.is_file() {
            root.parent().unwrap_or(&root)
        } else {
            &root
        };
        let mut walker = WalkBuilder::new(&root);
        walker.standard_filters(true).hidden(true);
        self.filter_read_walk(&mut walker);

        for entry in walker.build() {
            let entry = match entry {
                Ok(v) => v,
                Err(_) => continue,
            };
            if !entry.file_type().map(|t| t.is_file()).unwrap_or(false) {
                continue;
            }

            let path = entry.path();
            let rel_path = to_rel_string(glob_root, path)?;
            if let Some(gs) = &globset {
                if !gs.is_match(Path::new(&rel_path)) {
                    continue;
                }
            }
            let result_path = if args.path.is_some() {
                path.to_string_lossy().into_owned()
            } else {
                rel_path
            };
            let mut file_matches = Vec::new();

            let _ = searcher.search_path(
                &matcher,
                path,
                UTF8(|line_num, line_content| {
                    file_matches.push(SearchMatch {
                        path: result_path.clone(),
                        line: line_num as usize,
                        snippet: snippet_of(&matcher, line_content.trim_end()),
                    });
                    if matches.len() + file_matches.len() >= max_results {
                        return Ok(false);
                    }
                    Ok(true)
                }),
            );

            matches.extend(file_matches);
            if matches.len() >= max_results {
                break;
            }
        }

        Ok(ToolResult::SearchMatches(matches))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_line_is_shown_around_its_match() {
        let matcher = RegexMatcher::new("needle").unwrap();
        assert_eq!(snippet_of(&matcher, "a needle here"), "a needle here");
        for (before, after) in [(0, 900_000), (400_000, 500_000), (900_000, 0)] {
            let line = format!("{}needle{}", "汉".repeat(before / 3), "字".repeat(after / 3));
            let shown = snippet_of(&matcher, &line);
            assert!(shown.contains("needle"), "{before}");
            assert!(shown.len() < MAX_SNIPPET_BYTES + 60, "{}", shown.len());
            assert!(shown.ends_with(&format!("[part of a line of {} bytes]", line.len())));
        }
    }
}
