use super::tool_helpers::{
    build_globset, expand_file_tool_path, sanitize_rel_path, to_rel_string,
};
use super::{ToolResult, Tools};
use anyhow::Result;
use ignore::WalkBuilder;
use serde::Deserialize;
use std::collections::HashSet;
use std::fs;
use std::path::{Component, Path};
use tracing::info;

/// Extract the longest non-wildcard directory prefix from an absolute glob pattern.
/// e.g. "/home/user/.linggen/skills/*/SKILL.md" → "/home/user/.linggen/skills"
fn abs_glob_base_dir(pattern: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for component in Path::new(pattern).components() {
        let s = component.as_os_str().to_str().unwrap_or("");
        if s.contains('*') || s.contains('?') || s.contains('[') {
            break;
        }
        match component {
            Component::RootDir => parts.push("/"),
            _ => parts.push(s),
        }
    }
    if parts.is_empty() {
        return "/".to_string();
    }
    let joined: String = if parts[0] == "/" {
        format!("/{}", parts[1..].join("/"))
    } else {
        parts.join("/")
    };
    joined
}

pub(crate) fn glob_roots(args: &serde_json::Value, cwd: &Path) -> Vec<std::path::PathBuf> {
    let args = super::normalize_tool_args("Glob", args.clone());
    let patterns = args.get("globs").and_then(|value| value.as_array());
    let mut roots = Vec::new();
    for pattern in patterns.into_iter().flatten().filter_map(|value| value.as_str()) {
        let expanded = expand_file_tool_path(pattern, dirs::home_dir().as_deref());
        let root = if Path::new(&expanded).is_absolute() {
            abs_glob_base_dir(&expanded).into()
        } else {
            cwd.to_path_buf()
        };
        if !roots.contains(&root) { roots.push(root); }
    }
    if roots.is_empty() { roots.push(cwd.to_path_buf()); }
    roots
}

#[derive(Debug, Deserialize)]
pub(super) struct ListFilesArgs {
    pub(super) globs: Option<Vec<String>>,
    pub(super) max_results: Option<usize>,
}

#[derive(Debug, Deserialize)]
pub(super) struct ReadFileArgs {
    #[serde(alias = "file", alias = "filepath")]
    pub(super) path: String,
    pub(super) max_bytes: Option<usize>,
    pub(super) line_range: Option<[usize; 2]>,
}

impl Tools {
    pub(super) async fn list_files(&self, args: ListFilesArgs) -> Result<ToolResult> {
        self.run_blocking("list_files", move |tools| tools.list_files_inner(args))
            .await
    }

    pub(super) async fn read_file(&self, args: ReadFileArgs) -> Result<ToolResult> {
        self.run_blocking("read_file", move |tools| tools.read_file_inner(args))
            .await
    }

    /// Every match, sorted newest first (then by path), cut to
    /// `max_results` — as the tool's description says, so the first path
    /// is the one most recently changed, not the first the walk reached.
    fn list_files_inner(&self, args: ListFilesArgs) -> Result<ToolResult> {
        let max_results = args.max_results.unwrap_or(200);
        let mut found: Vec<(std::time::SystemTime, String)> = Vec::new();
        let mut keep = |path: &Path, shown: String| {
            let modified = fs::metadata(path)
                .and_then(|m| m.modified())
                .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
            found.push((modified, shown));
        };

        // Expand tilde and partition into absolute vs relative globs.
        let all_globs: Vec<String> = args
            .globs
            .unwrap_or_default()
            .into_iter()
            .map(|g| expand_file_tool_path(&g, dirs::home_dir().as_deref()))
            .collect();

        let mut rel_globs: Vec<String> = Vec::new();
        let mut abs_globs: Vec<String> = Vec::new();
        for g in &all_globs {
            if Path::new(g).is_absolute() {
                abs_globs.push(g.clone());
            } else {
                rel_globs.push(g.clone());
            }
        }

        // Walk workspace root for relative globs (or all files if no globs).
        if !rel_globs.is_empty() || abs_globs.is_empty() {
            let globset = build_globset(if rel_globs.is_empty() {
                None
            } else {
                Some(&rel_globs)
            })?;
            let cwd = self.cwd();
            let mut walker = WalkBuilder::new(&cwd);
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
                let rel = to_rel_string(&cwd, path)?;
                if let Some(gs) = &globset {
                    if !gs.is_match(Path::new(&rel)) {
                        continue;
                    }
                }
                keep(path, rel);
            }
        }

        // Walk absolute directories for tilde-expanded absolute globs
        // (e.g. ~/.linggen/skills/*/SKILL.md).
        for abs_glob in &abs_globs {
            let base_dir = abs_glob_base_dir(abs_glob);
            let walk_root = Path::new(&base_dir);
            if !walk_root.is_dir() {
                continue;
            }
            let gs = build_globset(Some(std::slice::from_ref(abs_glob)))?;
            let Some(gs) = gs else { continue };
            // The same filters as a relative glob (.gitignore, .ignore), so a
            // `**` over a parent of several repos never walks their `target/`
            // or `node_modules/`; hidden files stay in, since an absolute glob
            // often names one (`~/.linggen/skills/*/SKILL.md`). A path named
            // inside an ignored folder is still found: the walk starts there.
            let mut walker = WalkBuilder::new(walk_root);
            walker.standard_filters(true).hidden(false);
            self.filter_read_walk(&mut walker);
            for entry in walker.build() {
                let entry = match entry {
                    Ok(v) => v,
                    Err(_) => continue,
                };
                if !entry.file_type().map(|t| t.is_file()).unwrap_or(false) {
                    continue;
                }
                let path_str = entry.path().to_string_lossy().to_string();
                if gs.is_match(Path::new(&path_str)) {
                    keep(entry.path(), path_str);
                }
            }
        }

        found.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        found.truncate(max_results);
        Ok(ToolResult::FileList(found.into_iter().map(|(_, p)| p).collect()))
    }

    fn read_file_inner(&self, args: ReadFileArgs) -> Result<ToolResult> {
        // Expand ~/ to home directory before processing.
        let expanded = expand_file_tool_path(&args.path, dirs::home_dir().as_deref());
        let abs_path = Path::new(&expanded);

        // Absolute paths are read directly (no workspace sandboxing).
        if abs_path.is_absolute() {
            if self.permits_read(abs_path) && abs_path.is_file() {
                return self.do_read_file(&args.path, abs_path, args.max_bytes, args.line_range);
            }
            return Ok(ToolResult::Success(self.prompt(
                crate::prompts::keys::FILE_NOT_FOUND_MEMORY,
                &[("path", &args.path)],
            )));
        }

        let cwd = self.cwd();
        let rel = sanitize_rel_path(&cwd, &args.path).unwrap_or_else(|_| args.path.clone());
        let filename = Path::new(&rel)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(&rel);
        let path = cwd.join(&rel);

        if !self.permits_read(&path) && path.exists() {
            anyhow::bail!("This file was not approved for reading.");
        }
        if path.exists() && path.is_dir() {
            anyhow::bail!(
                "{}",
                self.prompt(crate::prompts::keys::READ_IS_DIRECTORY, &[("path", &rel)],)
            );
        }

        if path.exists() && path.is_file() {
            return self.do_read_file(&rel, &path, args.max_bytes, args.line_range);
        }

        // File not found, try smart search candidates.
        info!("File not found: {}. Attempting smart search...", rel);
        let candidates = self.smart_search_candidates(&rel, 10)?;
        if let Some(best_match) = candidates.first() {
            let full_path = cwd.join(best_match);
            let note = if candidates.len() > 1 {
                self.prompt(
                    crate::prompts::keys::SMART_SEARCH_REDIRECT_MULTI,
                    &[
                        ("original", &rel),
                        ("count", &candidates.len().to_string()),
                        ("found", best_match),
                        ("others", &candidates[1..].join(", ")),
                    ],
                )
            } else {
                self.prompt(
                    crate::prompts::keys::SMART_SEARCH_REDIRECT,
                    &[("original", &rel), ("found", best_match)],
                )
            };
            return self.do_read_file_with_note(
                best_match,
                &full_path,
                args.max_bytes,
                args.line_range,
                &note,
            );
        }

        // 3. Last resort: tell the model we searched everywhere
        Ok(ToolResult::Success(self.prompt(
            crate::prompts::keys::FILE_NOT_FOUND_EXHAUSTED,
            &[("rel", &rel), ("filename", filename)],
        )))
    }

    pub(super) fn smart_search_candidates(
        &self,
        query: &str,
        max_results: usize,
    ) -> Result<Vec<String>> {
        let mut out: Vec<String> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        let limit = max_results.max(1);

        let filename = Path::new(query)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(query);

        // 1) Exact basename matches anywhere in the repo.
        if !filename.is_empty() {
            let glob_pattern = format!("**/{}", filename);
            if let Ok(ToolResult::FileList(matches)) = self.list_files_inner(ListFilesArgs {
                globs: Some(vec![glob_pattern]),
                max_results: Some(limit),
            }) {
                for m in matches {
                    if seen.insert(m.clone()) {
                        out.push(m);
                        if out.len() >= limit {
                            return Ok(out);
                        }
                    }
                }
            }
        }

        // 2) Case-insensitive filename/path contains matches.
        let query_lower = query.to_lowercase();
        let filename_lower = filename.to_lowercase();
        let cwd2 = self.cwd();
        let mut walker = WalkBuilder::new(&cwd2);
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
            let rel = match to_rel_string(&cwd2, path) {
                Ok(v) => v,
                Err(_) => continue,
            };
            let rel_lower = rel.to_lowercase();
            let name_lower = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_lowercase();

            let name_match = !filename_lower.is_empty()
                && !name_lower.is_empty()
                && (name_lower == filename_lower
                    || name_lower.contains(&filename_lower)
                    || filename_lower.contains(&name_lower));
            let path_match = !query_lower.is_empty() && rel_lower.contains(&query_lower);
            if (name_match || path_match) && seen.insert(rel.clone()) {
                out.push(rel);
                if out.len() >= limit {
                    break;
                }
            }
        }

        Ok(out)
    }

    pub(super) fn do_read_file(
        &self,
        rel: &str,
        path: &Path,
        max_bytes: Option<usize>,
        line_range: Option<[usize; 2]>,
    ) -> Result<ToolResult> {
        // Snapshot before reading, so a concurrent change isn't marked as seen.
        let stamp = super::write_tools::FileStamp::at(path);
        if let Some(picture) = super::read_picture::read_picture(rel, path)? {
            self.record_seen_file(path, stamp);
            return Ok(picture);
        }
        let max = max_bytes.unwrap_or(64 * 1024);

        let (content, truncated) = if let Some([start, end]) = line_range {
            if start == 0 || end < start {
                anyhow::bail!(
                    "invalid line_range [{}, {}]; expected 1-based inclusive range with start <= end",
                    start,
                    end
                );
            }

            use std::io::BufRead;
            let file = fs::File::open(path)?;
            let reader = std::io::BufReader::new(file);
            let mut out = String::new();
            let mut truncated = false;

            for (idx, line_res) in reader.lines().enumerate() {
                let line_no = idx + 1;
                if line_no < start {
                    continue;
                }
                if line_no > end {
                    break;
                }
                let line = line_res?;
                if !out.is_empty() {
                    out.push('\n');
                }
                out.push_str(&line);
                if out.len() > max {
                    out.truncate(out.floor_char_boundary(max));
                    truncated = true;
                    break;
                }
            }

            (out, truncated)
        } else {
            let file = fs::File::open(path)?;
            let mut buf = Vec::new();
            use std::io::Read;
            file.take(max as u64 + 1).read_to_end(&mut buf)?;
            let truncated = buf.len() > max;
            if truncated {
                buf.truncate(max);
            }
            (String::from_utf8_lossy(&buf).to_string(), truncated)
        };

        self.record_seen_file(path, stamp);
        Ok(ToolResult::FileContent {
            path: rel.to_string(),
            content,
            truncated,
        })
    }

    pub(super) fn do_read_file_with_note(
        &self,
        rel: &str,
        path: &Path,
        max_bytes: Option<usize>,
        line_range: Option<[usize; 2]>,
        note: &str,
    ) -> Result<ToolResult> {
        let mut result = self.do_read_file(rel, path, max_bytes, line_range)?;
        match &mut result {
            ToolResult::FileContent { path, content, .. } => {
                *path = format!("{} ({})", path, note);
                *content = format!("/* {} */\n\n{}", note, content);
            }
            ToolResult::PictureFile { path, .. } => *path = format!("{} ({})", path, note),
            _ => {}
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A line-range read over its byte budget stops on a character, not
    /// inside one — a mid-character cut panics and kills the turn.
    #[test]
    fn a_line_range_read_never_cuts_inside_a_character() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("notes.txt");
        fs::write(&path, "月光".repeat(40) + "\n").unwrap();
        let tools = Tools::new(dir.path().to_path_buf()).unwrap();
        match tools
            .do_read_file("notes.txt", &path, Some(100), Some([1, 5]))
            .unwrap()
        {
            ToolResult::FileContent {
                content, truncated, ..
            } => {
                assert!(truncated);
                assert_eq!(content.len(), 99);
            }
            other => panic!("expected file content, got {other:?}"),
        }
    }

    /// Glob does what it says: every match sorted newest first, then cut
    /// to `max_results` — never the first matches the walk came to.
    #[tokio::test]
    async fn glob_returns_the_newest_matches_first() {
        let dir = tempfile::tempdir().unwrap();
        let base = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        for (name, age) in [("a.txt", 30), ("b.txt", 0), ("c.txt", 10), ("d.txt", 20)] {
            let file = fs::File::create(dir.path().join(name)).unwrap();
            file.set_modified(base - std::time::Duration::from_secs(age)).unwrap();
        }
        let tools = Tools::new(dir.path().to_path_buf()).unwrap();
        let call = super::super::ToolCall {
            tool: "Glob".into(),
            args: serde_json::json!({"globs": ["*.txt"], "max_results": 3}),
            block_id: None,
        };
        match tools.execute(call).await.unwrap() {
            ToolResult::FileList(paths) => assert_eq!(paths, ["b.txt", "c.txt", "d.txt"]),
            other => panic!("expected a file list, got {other:?}"),
        }
    }

    /// An absolute `**` glob over a folder of repos skips what each repo's
    /// .gitignore ignores (a `target/` of millions of files hung a run for
    /// twenty minutes), keeps hidden files, and still finds files when the
    /// glob itself starts inside an ignored folder.
    #[tokio::test]
    async fn absolute_glob_skips_what_git_ignores() {
        let parent = tempfile::tempdir().unwrap();
        let repo = parent.path().join("repo");
        for dir in [".git", "src", "target/debug", ".hidden"] {
            fs::create_dir_all(repo.join(dir)).unwrap();
        }
        fs::write(repo.join(".gitignore"), "target/\n").unwrap();
        for file in ["src/live.js", "target/debug/live.js", ".hidden/live.js"] {
            fs::write(repo.join(file), "x").unwrap();
        }
        let tools = Tools::new(parent.path().to_path_buf()).unwrap();
        let glob = |pattern: String| super::super::ToolCall {
            tool: "Glob".into(),
            args: serde_json::json!({"globs": [pattern]}),
            block_id: None,
        };
        let root = parent.path().to_string_lossy().to_string();
        let mut found = match tools.execute(glob(format!("{root}/**/live.js"))).await.unwrap() {
            ToolResult::FileList(paths) => paths,
            other => panic!("expected a file list, got {other:?}"),
        };
        found.sort();
        assert_eq!(
            found,
            [format!("{root}/repo/.hidden/live.js"), format!("{root}/repo/src/live.js")]
        );
        let inside = format!("{root}/repo/target/debug/*.js");
        match tools.execute(glob(inside)).await.unwrap() {
            ToolResult::FileList(paths) => {
                assert_eq!(paths, [format!("{root}/repo/target/debug/live.js")])
            }
            other => panic!("expected a file list, got {other:?}"),
        }
    }
}
