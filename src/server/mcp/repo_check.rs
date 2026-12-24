//! Release locks over the repository: the catalogue is the only place an
//! MCP tool is defined or served, and what describes or calls the door —
//! the plugin for both hosts, its evals, the scripts that install and gate
//! it, the docs of the live door, the engine's own agents and missions —
//! names no retired tool, no retired address and no old namespace, and
//! sends no old shape. A clearly separated upgrade fixture (a path with
//! `upgrade-fixture`) and a history section of a doc (a heading with
//! "History" or "Retired") may.

use super::catalog::catalog;
use ling_mem::catalog::View;
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.')
            && name != ".claude-plugin"
            && name != ".codex-plugin"
            && name != ".mcp.json"
        {
            continue;
        }
        if ["node_modules", "target", "__pycache__", "results"].contains(&name.as_str()) {
            continue;
        }
        if path.is_dir() {
            walk(&path, out);
        } else {
            out.push(path);
        }
    }
}

/// Every live file that describes or calls the door.
fn live_files() -> Vec<PathBuf> {
    let root = root();
    let mut files = Vec::new();
    for dir in [
        "plugins/linggen",
        "evals",
        "scripts/plugin",
        "scripts/gate",
        "agents",
        "missions",
        "prompts",
    ] {
        walk(&root.join(dir), &mut files);
    }
    for file in [
        "scripts/live-check.sh",
        ".claude-plugin/marketplace.json",
        "README.md",
        "doc/mcp-spec.md",
        "doc/mcp-client-spec.md",
        "doc/memory-spec.md",
        "doc/network-spec.md",
        "doc/cli.md",
        "doc/permission-spec.md",
        "doc/test-design.md",
        "doc/release-install.md",
        "doc/browser-control-spec.md",
    ] {
        files.push(root.join(file));
    }
    let text = |p: &PathBuf| {
        let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("");
        ["md", "sh", "json", "py", "toml", "yaml", "yml", "txt", ""].contains(&ext)
    };
    files.retain(|p| text(p) && !p.to_string_lossy().contains("upgrade-fixture"));
    files
}

/// Whole-word: `browser_read` is a tool, `browser_read_page` retired.
fn names(line: &str, word: &str) -> bool {
    line.match_indices(word).any(|(at, _)| {
        let part = |c: Option<char>| c.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
        !part(line[..at].chars().next_back()) && !part(line[at + word.len()..].chars().next())
    })
}

/// Lines of `text` with whether they stand in a history section.
fn lines_with_history(path: &Path, text: &str) -> Vec<(usize, String, bool)> {
    let markdown = path.extension().is_some_and(|e| e == "md");
    let mut headings: Vec<(usize, bool)> = Vec::new();
    let mut out = Vec::new();
    for (n, line) in text.lines().enumerate() {
        if markdown && line.starts_with('#') {
            let level = line.chars().take_while(|c| *c == '#').count();
            headings.retain(|(l, _)| *l < level);
            let lower = line.to_lowercase();
            headings.push((
                level,
                lower.contains("history") || lower.contains("retired"),
            ));
        }
        let history = headings.iter().any(|(_, h)| *h);
        out.push((n + 1, line.to_string(), history));
    }
    out
}

/// No live file names a retired tool, the retired memory address or the
/// old memory server's namespace, nor sends `agent_status` without its op;
/// the retired address and namespace are named only where the 410 is
/// described, or a line beside them says they are retired (a check's own
/// pattern list).
#[test]
fn no_live_file_names_a_retired_tool_address_or_namespace() {
    let files = live_files();
    assert!(files.len() > 40, "found only {} files", files.len());
    let retired: Vec<&str> = catalog().retired().iter().map(|r| r.name).collect();
    let mut stale = Vec::new();
    for path in &files {
        let Ok(text) = std::fs::read_to_string(path) else {
            continue;
        };
        let shown = path
            .strip_prefix(root())
            .unwrap_or(path)
            .display()
            .to_string();
        let lines = lines_with_history(path, &text);
        for (i, (n, line, history)) in lines.iter().enumerate() {
            let (n, line, history) = (*n, line.as_str(), *history);
            if history {
                continue;
            }
            // A line says what the retired address is when it, or a line
            // beside it, names its answer or calls it retired.
            let near = &lines[i.saturating_sub(2)..(i + 3).min(lines.len())];
            for name in &retired {
                if names(line, name) {
                    stale.push(format!("{shown}:{n}: {name}"));
                }
            }
            let describes_410 = near.iter().any(|(_, l, _)| {
                ["410", "UPGRADE_PLUGIN", "retired", "Retired", "RETIRED"]
                    .iter()
                    .any(|w| l.contains(w))
            });
            if line.contains("plugin_linggen_memory") && !describes_410 {
                stale.push(format!("{shown}:{n}: the old memory namespace"));
            }
            if line.contains("/mcp/memory") && !describes_410 {
                stale.push(format!("{shown}:{n}: /mcp/memory"));
            }
            for (at, _) in line.match_indices("\"agent_status\"") {
                let after: String = line[at..].chars().take(160).collect();
                if after.contains("session_id") && !after.contains("op") {
                    stale.push(format!("{shown}:{n}: agent_status without op"));
                }
            }
        }
    }
    assert!(
        stale.is_empty(),
        "stale names in live files:\n{}",
        stale.join("\n")
    );
}

/// No live file gives the door a total ("thirteen tools"): the catalogue is
/// the one place that counts, and a total written elsewhere is the number
/// that goes stale when a tool joins. A line says "tool" itself or sits beside
/// one that does; a history section may keep the old totals.
#[test]
fn no_live_file_counts_the_doors_tools() {
    let counts = [
        "twelve", "thirteen", "fourteen", "fifteen", "sixteen", "seventeen", "eighteen", "nineteen", "twenty",
        "thirteenth", "fourteenth", "fifteenth",
    ];
    let mut stale = Vec::new();
    for path in live_files() {
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let shown = path.strip_prefix(root()).unwrap_or(&path).display().to_string();
        let lines = lines_with_history(&path, &text);
        for (i, (n, line, history)) in lines.iter().enumerate() {
            if *history {
                continue;
            }
            let near = &lines[i.saturating_sub(1)..(i + 2).min(lines.len())];
            if !near.iter().any(|(_, l, _)| l.contains("tool")) {
                continue;
            }
            let lower = line.to_lowercase();
            for word in counts {
                if names(&lower, word) {
                    stale.push(format!("{shown}:{n}: \"{word}\" beside \"tool\""));
                }
            }
        }
        if shown.starts_with("scripts/gate") && text.contains("DOOR_TOOLS=") {
            stale.push(format!("{shown}: DOOR_TOOLS= is a second count; the gate reads the tool names (DOOR_TOOL_NAMES)"));
        }
    }
    assert!(
        stale.is_empty(),
        "a total of the door's tools in a live file (name the catalogue instead):\n{}",
        stale.join("\n")
    );
}

/// The spec's table names every tool the catalogue publishes.
#[test]
fn the_spec_names_every_tool_of_the_door() {
    let spec = std::fs::read_to_string(root().join("doc/mcp-spec.md")).unwrap();
    let missing: Vec<String> = catalog()
        .tools_list(View::Local)
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_string())
        .filter(|name| !spec.contains(&format!("`{name}`")))
        .collect();
    assert!(missing.is_empty(), "doc/mcp-spec.md does not name {missing:?}");
}

/// The only code that defines an MCP tool (writes an `inputSchema`) is the
/// catalogue's schema module, and the only servers that answer
/// `tools/list` are the two built from a catalogue: this door and memory's
/// own for the engine's agents. Third-party servers the engine connects to
/// as a client are not this check's.
#[test]
fn only_the_catalogue_defines_and_serves_mcp_tools() {
    let root = root();
    let mut files = Vec::new();
    for dir in [
        "src",
        "crates/linggen-engine/src",
        "crates/linggen-memory/src",
    ] {
        walk(&root.join(dir), &mut files);
    }
    files.retain(|p| p.extension().is_some_and(|e| e == "rs"));
    assert!(files.len() > 100, "found only {} files", files.len());
    let defines = ["crates/linggen-memory/src/catalog/schema.rs"];
    let serves = [
        "src/server/mcp/mod.rs",
        "crates/linggen-memory/src/http/mcp.rs",
    ];
    let mut wrong = Vec::new();
    for path in &files {
        let shown = path.strip_prefix(&root).unwrap().display().to_string();
        if shown.ends_with("tests.rs")
            || shown.contains("/tests/")
            || shown.ends_with("repo_check.rs")
        {
            continue;
        }
        let text = std::fs::read_to_string(path).unwrap_or_default();
        let code = text.split("#[cfg(test)]").next().unwrap_or_default();
        if code.contains("\"inputSchema\":") && !defines.contains(&shown.as_str()) {
            wrong.push(format!("{shown} defines an MCP tool"));
        }
        if code.contains("\"tools/list\" =>") && !serves.contains(&shown.as_str()) {
            wrong.push(format!("{shown} serves tools/list"));
        }
        if serves.contains(&shown.as_str()) && !code.contains("tools_list(") {
            wrong.push(format!("{shown} serves a list that is not the catalogue's"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The list and the dispatch are
/// the same table: every (tool, op) a view lists resolves to exactly that
/// branch, and every branch a view may call is listed — no branch is
/// reachable that the list does not show, and none listed runs nothing.
#[test]
fn the_list_and_the_dispatch_are_one_table() {
    let cat = catalog();
    for view in [View::Local, View::Remote] {
        let mut listed = Vec::new();
        for tool in cat.tools_list(view) {
            let name = tool["name"].as_str().unwrap().to_string();
            match tool["inputSchema"]["properties"]["op"]["enum"].as_array() {
                Some(ops) => listed.extend(
                    ops.iter()
                        .map(|op| (name.clone(), op.as_str().unwrap().to_string())),
                ),
                None => listed.push((name.clone(), cat.visible(view, &name)[0].op.to_string())),
            }
        }
        let mut callable: Vec<(String, String)> = cat
            .branches()
            .iter()
            .filter(|b| b.views.has(view))
            .map(|b| (b.tool.to_string(), b.op.to_string()))
            .collect();
        let mut sorted = listed.clone();
        sorted.sort();
        callable.sort();
        assert_eq!(sorted, callable, "{view:?}");
        for (name, op) in &listed {
            let args = if cat.visible(view, name).len() > 1 {
                serde_json::json!({"op": op})
            } else {
                serde_json::json!({})
            };
            let branch = cat
                .branch_of(view, name, &args)
                .unwrap_or_else(|| panic!("{name} {op}"));
            assert_eq!(
                (branch.tool, branch.op),
                (name.as_str(), op.as_str()),
                "{view:?}"
            );
        }
    }
}

/// The plugin commands name only memory tools published on the local door.
#[test]
fn the_plugins_commands_name_tools_the_local_door_lists() {
    let tools = catalog().tools_list(View::Local);
    let plugin = root().join("plugins/linggen");
    let mut commands = Vec::new();
    walk(&plugin.join("commands"), &mut commands);
    assert!(commands.len() >= 6, "{commands:?}");
    for file in commands {
        let text = std::fs::read_to_string(&file).unwrap();
        for word in text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')) {
            if word.starts_with("memory_") && !word.ends_with('_') {
                assert!(tools.iter().any(|tool| tool["name"] == word), "{} names {word}, which no door lists", file.display());
            }
        }
    }
}

/// The plugin evals' tools snapshot is the door's own list for this
/// machine, not a hand-kept copy: a model in an eval is shown exactly what
/// a host would be.
#[test]
fn the_eval_snapshot_is_the_doors_list() {
    let path = root().join("plugins/linggen/evals-isolated/mocks/linggen/_tools.json");
    let file: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let door = serde_json::json!({ "tools": catalog().tools_list(View::Local) });
    assert!(
        file == door,
        "{} differs from the door's list; it should read:\nSNAPSHOT-BEGIN\n{}\nSNAPSHOT-END",
        path.display(),
        serde_json::to_string_pretty(&door).unwrap()
    );
}

/// Each eval case is shown this door's server text for this machine, as a
/// host shows its MCP server's instructions — not an older server's. A case
/// tagged `tasks` is also shown the engine's task rules block, as a person's
/// global rules file carries it; plugin-eval.sh writes both, and this holds
/// the copy equal to `ling_mem::reminders::RULES_BLOCK` (the one text,
/// see `the_task_rules_are_the_engines_text`).
#[test]
fn the_eval_cases_carry_the_doors_server_text() {
    let text = super::instructions(View::Local);
    let server = format!("# MCP Server Instructions\n\n## plugin:linggen:linggen\n{text}");
    let rules = format!(
        "{server}\n\n# Global rules file (the task rules block, as ~/.claude/CLAUDE.md carries it)\n{}",
        ling_mem::reminders::RULES_BLOCK
    );
    let indent = |body: &str| -> String {
        body.split('\n')
            .map(|l| if l.is_empty() { String::new() } else { format!("  {l}") })
            .collect::<Vec<_>>()
            .join("\n")
    };
    let mut cases = Vec::new();
    walk(&root().join("plugins/linggen/evals-isolated"), &mut cases);
    cases.retain(|p| p.file_name().is_some_and(|n| n == "prompt.md"));
    assert!(cases.len() >= 5, "{cases:?}");
    for case in cases {
        let said = std::fs::read_to_string(&case).unwrap();
        let tasks = said.lines().any(|l| l.starts_with("tags:") && l.contains("tasks"));
        let block = indent(if tasks { &rules } else { &server });
        assert!(
            said.contains(&format!("append_system_prompt: |\n{block}\n---")),
            "{} carries another server text",
            case.display()
        );
    }
}

/// What the plugin's hooks send, as their source writes it, is a call the
/// door takes in both views — the schemas are strict, and a hook drops a
/// refused answer silently, so a shape the door refuses would turn recall
/// off without a word. The stamped shapes are stamp-cwd.sh's real output,
/// for every memory branch it may see.
#[test]
fn the_plugins_hook_calls_are_calls_the_door_takes() {
    use ling_mem::catalog::Resolved;
    let hooks = root().join("plugins/linggen/hooks");
    let source = |file: &str| std::fs::read_to_string(hooks.join(file)).unwrap();
    // The literal shapes, tied to the line in each hook that builds them.
    let written = [
        ("autostart.sh", "{op: \"session_start\", cwd: $c, upkeep: $u}"),
        ("recall.sh", "{op:\"recall\", query:$q, limit:$l, skip_if_warming:true}"),
        (
            "recall-on-delegate.sh",
            "{op:\"recall\", delegated:true, query:$q, limit:$l, skip_if_warming:true}",
        ),
        // An older Linggen's fallback: the recall's own args less its op.
        ("recall.sh", "del(.op, .min_score)"),
        ("commit-task.sh", "{op: \"task_commit\", message: $m, sha: $s}"),
        (
            "stop-tasks.sh",
            "'{held_by: $s} + (if ($c | length) > 0 then {scope_root: $c} else {} end)'",
        ),
    ];
    for (file, shape) in written {
        assert!(
            source(file).contains(shape),
            "{file} no longer builds {shape}"
        );
    }
    let mut calls = vec![
        // commit-task.sh, and Linggen's own Bash (engine/tools/commit_task.rs).
        (
            "memory_upkeep",
            serde_json::json!({"op": "task_commit", "message": "fix\n\nTask: abcdefghij", "sha": "0123456789abcdef"}),
        ),
        // stop-tasks.sh: the session's own active tasks (a host-only filter),
        // or the next todo, this folder's first.
        ("task_get", serde_json::json!({"held_by": "s1"})),
        ("task_get", serde_json::json!({"held_by": "s1", "scope_root": "/w"})),
        (
            "memory_upkeep",
            serde_json::json!({"op": "session_start", "cwd": "/w/p", "root": "/w"}),
        ),
        // The session start's own call: it says where Linggen is, and asks
        // for the upkeep line once.
        (
            "memory_upkeep",
            serde_json::json!({"op": "session_start", "cwd": "/w/p", "root": "/w", "upkeep": "local"}),
        ),
        (
            "memory_upkeep",
            serde_json::json!({"op": "session_start", "cwd": "/w/p", "upkeep": "remote"}),
        ),
        (
            "memory_upkeep",
            serde_json::json!({"op": "recall", "query": "what does Alex drink", "limit": 3, "skip_if_warming": true, "scope_root": "/w", "min_score": 0.5}),
        ),
        // The engine's own turn recall (chat/runtime.rs), an app's included.
        (
            "memory_upkeep",
            serde_json::json!({"op": "recall", "query": "what does Alex drink", "limit": 3, "skip_if_warming": true, "tasks": false, "types": ["fact", "preference"], "scope_root": "/w"}),
        ),
        (
            "memory_upkeep",
            serde_json::json!({"op": "recall", "delegated": true, "query": "a delegated brief", "limit": 3, "skip_if_warming": true, "scope_root": "/w"}),
        ),
        (
            "memory_search",
            serde_json::json!({"query": "what does Alex drink", "limit": 3, "skip_if_warming": true, "scope_root": "/w"}),
        ),
        // The status command's dream read, this machine's view only below.
        ("memory_upkeep", serde_json::json!({"op": "dream_status"})),
    ];
    // stamp-cwd.sh, run: each call a model makes that the hook stamps, as
    // the hook sends it on (an add with every stamp, a search with its root).
    for (tool, mut args) in memory_calls() {
        let branch = catalog().branch_of(View::Local, tool, &args).unwrap();
        let required = (branch.schema)()["required"].clone();
        for need in required.as_array().into_iter().flatten() {
            let need = need.as_str().unwrap();
            if args.get(need).is_none() {
                args[need] = serde_json::json!("x");
            }
        }
        let sent = stamp_hook(tool, &args);
        if sent != args {
            calls.push((tool, sent));
        }
    }
    assert!(calls.len() >= 9, "the hook stamped nothing: {calls:?}");
    for view in [View::Local, View::Remote] {
        for (tool, args) in &calls {
            match catalog().resolve(view, tool, args.clone()) {
                Resolved::Call { .. } => {}
                Resolved::Refused(why) => panic!("{view:?}: {tool} {args} refused: {why}"),
                Resolved::Unknown | Resolved::Retired(_) => panic!("{view:?}: {tool} unknown"),
            }
        }
    }
}

/// What the plugin's stamp hook (stamp-cwd.sh) sends a memory call out
/// with, run for real: a Claude Code session standing in a project.
fn stamp_hook(tool: &str, args: &serde_json::Value) -> serde_json::Value {
    use std::io::Write;
    let hook = root().join("plugins/linggen/hooks/stamp-cwd.sh");
    let input = serde_json::json!({
        "tool_name": format!("mcp__plugin_linggen_linggen__{tool}"),
        "tool_input": args,
        "cwd": "/work/project",
        "session_id": "s1",
    });
    let mut child = std::process::Command::new("bash")
        .arg(&hook)
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("HOME", "/nonexistent-home")
        .env("LINGGEN_HOST", "127.0.0.1")
        .env("LINGGEN_PORT", "1")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("bash runs the hook");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.to_string().as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "{tool} {args}: the hook failed");
    let said = String::from_utf8_lossy(&out.stdout);
    if said.trim().is_empty() {
        return args.clone();
    }
    let said: serde_json::Value = serde_json::from_str(&said).unwrap();
    said["hookSpecificOutput"]["updatedInput"].clone()
}

/// Every memory call a host makes, one per branch (and a branch's list
/// that names a day): the arguments a model writes before the hook.
fn memory_calls() -> Vec<(&'static str, serde_json::Value)> {
    let cat = catalog();
    let mut calls = Vec::new();
    let memorys = ling_mem::catalog::memory::catalog();
    for branch in cat.branches() {
        if !memorys.tools().iter().any(|t| t.name == branch.tool) {
            continue;
        }
        let mut args = serde_json::json!({});
        if cat.visible(View::Local, branch.tool).len() > 1 {
            args["op"] = serde_json::json!(branch.op);
        }
        if branch.advertises("day") {
            let mut on_a_day = args.clone();
            on_a_day["day"] = serde_json::json!("2026-11-01");
            calls.push((branch.tool, on_a_day));
        }
        calls.push((branch.tool, args));
    }
    // An op-less query: the tool's implicit branch.
    calls.push(("memory_search", serde_json::json!({"query": "q"})));
    calls
}

/// Which memory call gets which stamp is the catalogue's to say (each
/// branch's HOST-FILLED fields, `Branch::host_fills`): the stamp hook adds
/// exactly those, on every branch — a list that names a day included,
/// which is never narrowed to a place.
#[test]
fn the_stamp_hook_adds_what_the_catalogue_says_the_host_fills() {
    let cat = catalog();
    let mut wrong = Vec::new();
    for (tool, args) in memory_calls() {
        let branch = cat
            .branch_of(View::Local, tool, &args)
            .unwrap_or_else(|| panic!("{tool} {args}"));
        let mut want = branch.host_filled(&args);
        let sent = stamp_hook(tool, &args);
        let mut added: Vec<String> = sent
            .as_object()
            .into_iter()
            .flat_map(|o| o.keys().cloned())
            .filter(|k| args.get(k).is_none())
            .collect();
        want.sort();
        added.sort();
        if want != added {
            wrong.push(format!("{tool} {args}: catalogue {want:?}, hook {added:?}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The stamp hook runs on every memory tool a host stamps: the PreToolUse
/// matcher of both hook files (Claude Code's and Codex's) matches each tool
/// with a branch the catalogue stamps. A tool left out is called unstamped,
/// and sees what its stamp would have narrowed (task_get, 2026-12-11).
#[test]
fn the_stamp_hook_runs_on_every_stamped_memory_tool() {
    let hooks = root().join("plugins/linggen/hooks");
    let memorys = ling_mem::catalog::memory::catalog();
    let stamped: Vec<&str> = memorys
        .branches()
        .iter()
        .filter(|b| !b.stamps.is_empty())
        .map(|b| b.tool)
        .collect();
    for file in ["hooks.json", "codex.hooks.json"] {
        let text = std::fs::read_to_string(hooks.join(file)).unwrap();
        let json: serde_json::Value = serde_json::from_str(&text).unwrap();
        let matchers: Vec<regex::Regex> = json["hooks"]["PreToolUse"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|h| h["hooks"].to_string().contains("stamp-cwd.sh"))
            .map(|h| regex::Regex::new(&format!("^(?:{})$", h["matcher"].as_str().unwrap())).unwrap())
            .collect();
        assert!(!matchers.is_empty(), "{file} runs no stamp hook");
        for tool in &stamped {
            let called = format!("mcp__plugin_linggen_linggen__{tool}");
            assert!(matchers.iter().any(|m| m.is_match(&called)), "{file}: the stamp hook misses {tool}");
        }
    }
}

/// The names an alternation like `a_(b|c)|d` stands for: `a_b`, `a_c`, `d`.
fn alternatives(pattern: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let (mut depth, mut start) = (0, 0);
    for (i, c) in pattern.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            '|' if depth == 0 => {
                parts.push(&pattern[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    parts.push(&pattern[start..]);
    let mut names = Vec::new();
    for part in parts {
        match part.split_once('(') {
            Some((head, rest)) => {
                let (group, tail) = rest.split_once(')').expect("a closed group");
                names.extend(group.split('|').map(|g| format!("{head}{g}{tail}")));
            }
            None => names.push(part.to_string()),
        }
    }
    names
}

/// plugin-check.sh's own grep for retired names in the plugin is the
/// catalogue's retired names (and the old memory server's namespace),
/// exactly: a name the catalogue retires and that list misses fails here.
#[test]
fn the_plugin_checks_retired_names_are_the_catalogues() {
    let script = std::fs::read_to_string(root().join("scripts/plugin/plugin-check.sh")).unwrap();
    let pattern = script
        .lines()
        .find_map(|l| l.strip_prefix("RETIRED_NAMES='"))
        .and_then(|l| l.strip_suffix('\''))
        .expect("plugin-check.sh sets RETIRED_NAMES='…'");
    let mut listed = alternatives(pattern);
    let mut want: Vec<String> = catalog()
        .retired()
        .iter()
        .map(|r| r.name.to_string())
        .chain(["plugin_linggen_memory".to_string()])
        .collect();
    listed.sort();
    want.sort();
    assert_eq!(listed, want);
    assert_eq!(alternatives("a_(b|c)|d"), ["a_b", "a_c", "d"]);
}

/// What a model is told is the host's (a field described HOST-FILLED) is
/// exactly what the catalogue's stamps say the host fills, branch by
/// branch: the published text and the unpublished table cannot drift.
#[test]
fn the_host_filled_text_is_the_stamps_table() {
    for branch in catalog().branches() {
        let schema = (branch.schema)();
        let mut told: Vec<String> = schema["properties"]
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(_, p)| {
                p["description"]
                    .as_str()
                    .is_some_and(|d| d.starts_with(ling_mem::catalog::HOST_FILLED))
            })
            .map(|(f, _)| f.clone())
            .collect();
        let mut stamped: Vec<String> = branch.stamps.iter().map(|s| s.field.to_string()).collect();
        for field in &stamped {
            assert!(branch.advertises(field), "{} {}: stamps {field}", branch.tool, branch.op);
        }
        // A list's scope_root is a filter a caller may set, and the host's
        // when it does not (a day's list excepted): stamped, not HOST-FILLED.
        stamped.retain(|f| {
            branch.stamps.iter().any(|s| s.field == f && s.unless.is_none())
        });
        told.sort();
        stamped.sort();
        assert_eq!(told, stamped, "{} {}", branch.tool, branch.op);
    }
}

/// The tier rule is one constant (`ling_mem::reminders::TIER_RULE`). Every
/// surface that says it takes it from there (the server texts of both
/// views, the capture reminder, memory's own server text, `memory_add`'s
/// `tier`); no live file keeps a second copy of the sentences it replaced.
#[test]
fn the_tier_rule_is_one_constant() {
    let rule = ling_mem::reminders::TIER_RULE;
    for view in [View::Local, View::Remote] {
        assert!(super::instructions(view).contains(rule), "{view:?} server text lacks the rule");
    }
    assert!(
        ling_mem::reminders::CAPTURE_REMINDER.contains(rule),
        "the capture reminder lacks the rule"
    );
    for tool in ["memory_add"] {
        let defs = catalog().tools_list(View::Local);
        let def = defs.iter().find(|t| t["name"] == tool).unwrap();
        assert!(def.to_string().contains(&rule.replace('"', "\\\"")), "{tool} does not carry the rule");
    }

    // The sentences the rule replaced, in any live file. Read as prose: the
    // line breaks, comment marks and indentation of a wrapped paragraph
    // are not part of the sentence.
    let old = [
        "Semantic holds the user's own words",
        "Semantic holds only what lasts",
        "Time-bound (go-ahead",
        "decisions with why",
        "uncertainty resolves to promote",
        "promote on durability doubt",
        "When in doubt about durability, **promote**",
        "decision-with-reasoning, re-hit gotcha",
    ];
    let prose = |text: &str| {
        text.lines()
            .map(|l| l.trim_start_matches(['#', ' ']))
            .collect::<Vec<_>>()
            .join(" ")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    };
    let mut found = Vec::new();
    for path in live_files() {
        let Ok(text) = std::fs::read_to_string(&path) else { continue };
        let (shown, text) = (path.strip_prefix(root()).unwrap_or(&path).display().to_string(), prose(&text));
        for sentence in old.iter().filter(|s| text.contains(**s)) {
            found.push(format!("{shown}: {sentence:?}"));
        }
    }
    assert!(found.is_empty(), "old tier wording in live files:\n{}", found.join("\n"));
}

/// What is noted by day is one constant (`ling_mem::reminders::NOTE_RULE`).
/// The reminder of every turn and `memory_add`'s description take it from
/// there; the texts that save by their own words carry it word for word, and
/// no live file words its question another way.
#[test]
fn the_note_rule_is_one_text() {
    let rule = ling_mem::reminders::NOTE_RULE;
    assert!(ling_mem::reminders::CAPTURE_REMINDER.contains(rule));
    let defs = catalog().tools_list(View::Local);
    let add = defs.iter().find(|t| t["name"] == "memory_add").unwrap();
    assert!(add["description"].as_str().unwrap().contains(rule), "memory_add does not carry the rule");
    let references = "plugins/linggen/skills/linggen/references";
    for file in [
        "agents/ling.md".to_string(),
        "agents/memory.md".to_string(),
        format!("{references}/routing-rules.md"),
        format!("{references}/extractor-prompt.md"),
    ] {
        let text = quoted_prose(&std::fs::read_to_string(root().join(&file)).unwrap());
        assert!(text.contains(rule), "{file} does not say the note rule");
    }
    // The constant's own source ends where the life-event macro begins.
    let head = rule.strip_suffix(ling_mem::reminders::LIFE_EVENT_RULE).unwrap().trim_end();
    for path in live_files() {
        let Ok(text) = std::fs::read_to_string(&path) else { continue };
        let text = quoted_prose(&text);
        let asked = text.matches("where else could this be read in a year").count();
        assert_eq!(asked, text.matches(head).count(), "{} words the note rule its own way", path.display());
    }
}

/// A text as one line, its quote marks gone and a string's escaped ones plain.
fn quoted_prose(text: &str) -> String {
    text.replace("\n> ", " ").replace("\\\"", "\"").split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The life-event sentence is one constant
/// (`ling_mem::reminders::LIFE_EVENT_RULE`), part of the note rule. The texts
/// that judge or save by their own words say the same sentence: the dream's
/// bar above all, which would undo what the rule kept. And no live file
/// words it another way.
#[test]
fn the_life_event_rule_is_one_sentence() {
    let rule = ling_mem::reminders::LIFE_EVENT_RULE;
    assert!(ling_mem::reminders::NOTE_RULE.contains(rule));
    let prose = quoted_prose;
    let references = "plugins/linggen/skills/linggen/references";
    for file in [
        "agents/memory.md".to_string(),
        "agents/ling.md".to_string(),
        format!("{references}/dream-flow.md"),
        format!("{references}/routing-rules.md"),
        format!("{references}/extractor-prompt.md"),
        "doc/memory-spec.md".to_string(),
    ] {
        let text = prose(&std::fs::read_to_string(root().join(&file)).unwrap());
        assert!(text.contains(rule), "{file} does not say the life-event rule");
    }
    for path in live_files() {
        let Ok(text) = std::fs::read_to_string(&path) else { continue };
        let text = prose(&text);
        let opened = text.matches("A life event (").count();
        assert_eq!(opened, text.matches(rule).count(), "{} words the life-event rule its own way", path.display());
    }
}

/// What memory says to an agent outside a tool's text is memory's
/// (`ling_mem::reminders`): the plugin's hooks print what an answer carries,
/// and no hook or rules file keeps words of its own beside them — no text
/// file, no line format, no note, no tier rule. The engine's turn recall
/// takes the same answer.
#[test]
fn the_reminders_are_memorys_words() {
    let hooks = root().join("plugins/linggen/hooks");
    let mut texts = Vec::new();
    for entry in std::fs::read_dir(&hooks).unwrap().flatten() {
        let path = entry.path();
        if path.extension().is_some_and(|e| e == "txt") {
            texts.push(path.file_name().unwrap().to_string_lossy().to_string());
        }
    }
    assert!(texts.is_empty(), "words in files beside the hooks: {texts:?}");
    // Every hook, every host's rules file, and the engine's turn recall.
    let mut files: Vec<std::path::PathBuf> = std::fs::read_dir(&hooks)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "sh"))
        .collect();
    files.push(root().join("plugins/linggen/.antigravity-plugin/rules/AGENTS.md"));
    files.push(root().join("src/server/chat/runtime.rs"));
    assert!(files.len() > 4, "{files:?}");
    let words = [
        "From memory (",
        "Memory comes first:",
        "a recalled row is wrong",
        "Open tasks:",
        "not settled",
        "Not settled",
        "check them before work",
        "Recalled for the task",
        "nightly dream promotes",
        "user_directed:true",
    ];
    for file in &files {
        let text = std::fs::read_to_string(file).unwrap();
        for w in words {
            assert!(!text.contains(w), "{} writes memory's words itself: {w:?}", file.display());
        }
    }
    let hook = std::fs::read_to_string(hooks.join("recall.sh")).unwrap();
    let runtime = std::fs::read_to_string(root().join("src/server/chat/runtime.rs")).unwrap();
    let delegate = std::fs::read_to_string(hooks.join("recall-on-delegate.sh")).unwrap();
    assert!(hook.contains("op:\"recall\""), "recall.sh does not ask memory for the recall");
    assert!(delegate.contains("op:\"recall\", delegated:true"), "recall-on-delegate.sh does not ask memory for the recall");
    assert!(runtime.contains("\"op\": \"recall\""), "runtime.rs does not ask memory for the recall");
    // The upkeep line is the session start's, never a prompt's: no hook of a
    // prompt asks for the days.
    assert!(
        !hook.contains("undreamed") && !hook.contains("op\":\"days"),
        "recall.sh still counts undreamed days"
    );
}

/// A task's change line is written `[YYYY-MM-DD HH:MM] …` (local time, 24 h;
/// `ling_mem` `settle::line_stamp` decides it, `settle::log_line` reads both
/// that and the day-only form old rows keep). No text that teaches an agent
/// the line to write may still say the day-only form.
#[test]
fn the_task_line_is_taught_with_the_hour() {
    let root = root();
    let mut files = vec![
        root.join("plugins/linggen/skills/linggen/SKILL.md"),
        root.join("plugins/linggen/skills/linggen/references/solve-flow.md"),
        root.join("plugins/linggen/hooks/stop-tasks.sh"),
        root.join("plugins/linggen/hooks/commit-task.sh"),
        root.join("doc/memory-spec.md"),
        root.join("doc/cli.md"),
    ];
    let mut evals = Vec::new();
    walk(&root.join("plugins/linggen/evals-isolated"), &mut evals);
    files.extend(evals.into_iter().filter(|f| {
        let task_case = f.to_string_lossy().contains("/task-");
        task_case && f.extension().is_some_and(|e| e == "md") && !f.to_string_lossy().contains("/mocks/")
    }));
    // A dated line with no hour (`[2026-12-16]`, `[YYYY-MM-DD]`, `[date]`), or
    // the grader pattern for one (`\[\d{4}-\d{2}-\d{2}\]`).
    let day_only = regex::Regex::new(r"\[(\d{4}-\d{2}-\d{2}|YYYY-MM-DD|date)\]|-\\d\{2\}\\\]|date only").unwrap();
    assert!(files.len() > 15, "{files:?}");
    for file in files {
        let text = std::fs::read_to_string(&file).unwrap();
        for (n, line) in text.lines().enumerate() {
            assert!(!day_only.is_match(line), "{}:{} teaches the day-only line: {line}", file.display(), n + 1);
        }
    }
    for (name, text) in [
        ("RULES_BLOCK", ling_mem::reminders::RULES_BLOCK.to_string()),
        ("the catalogue", serde_json::to_string(&catalog().tools_list(View::Local)).unwrap()),
    ] {
        assert!(!day_only.is_match(&text), "{name} teaches the day-only line: {:?}", day_only.find(&text).map(|m| &text[m.start().saturating_sub(60)..m.end() + 20]));
    }
    assert!(ling_mem::reminders::RULES_BLOCK.contains("[YYYY-MM-DD HH:MM]"));
}

/// The task rules are one text, in the engine (`ling_mem::reminders::
/// RULES_BLOCK`): the plugin writes what the `session_start` answer carries
/// and keeps no copy, and its one writer finds the block by the engine's own
/// marker lines.
#[test]
fn the_task_rules_are_the_engines_text() {
    let script = std::fs::read_to_string(root().join("plugins/linggen/scripts/rules-block.sh")).unwrap();
    for (name, marker) in [("BEGIN", ling_mem::reminders::RULES_BEGIN), ("END", ling_mem::reminders::RULES_END)] {
        assert!(
            script.contains(&format!("\n{name}='{marker}'\n")),
            "rules-block.sh's {name} line is not the engine's: {marker}"
        );
    }
    let mut files = Vec::new();
    walk(&root().join("plugins/linggen"), &mut files);
    // An eval case's prompt carries the block as plugin-eval.sh writes it from
    // the engine's answer; `the_eval_cases_carry_the_doors_server_text` holds
    // that copy equal to the engine's text.
    let evals = root().join("plugins/linggen/evals-isolated");
    files.retain(|f| !(f.starts_with(&evals) && f.file_name().is_some_and(|n| n == "prompt.md")));
    files.push(root().join("plugins/linggen/.antigravity-plugin/rules/AGENTS.md"));
    let lines: Vec<&str> = ling_mem::reminders::RULES_TEXT.lines().filter(|l| l.len() > 40).collect();
    assert!(lines.len() > 5, "{lines:?}");
    for file in files {
        let Ok(text) = std::fs::read_to_string(&file) else { continue };
        for line in &lines {
            assert!(!text.contains(line), "{} keeps a copy of the task rules: {line}", file.display());
        }
    }
    let hook = std::fs::read_to_string(root().join("plugins/linggen/hooks/autostart.sh")).unwrap();
    assert!(hook.contains(".rules_block"), "autostart.sh does not write the answer's rules block");
}

/// A row's status is empty, `todo`, `active` or `close` (doc/memory-spec.md
/// § Fields; `ling_mem::memory::Status` decides it). The words before v3
/// are gone from every file a model, a host or a person reads: a runbook
/// that still says `status=solved` teaches a write the store refuses. The
/// v3 step names them once, to rewrite them; `kind=solve`, `/linggen:solve`
/// and the `memory-solve` mission are the name of the run, not a status.
#[test]
fn no_file_names_an_old_status_word() {
    let said = regex::Regex::new(
        r#"(?i:status)["'`]?\s*(=|:|\s)\s*["'`]?solved?\b|'solved'|"solved""#,
    )
    .unwrap();
    let allowed = ["crates/linggen-memory/src/ops/store_v3.rs", "src/server/mcp/repo_check.rs"];
    // The tests that the store and the door refuse them.
    let allowed_lines = [
        (
            "crates/linggen-memory/src/ops/memory/write.rs",
            r#"for bad in ["unknown", "solve", "solved", "new"] {"#,
        ),
        (
            "crates/linggen-memory/tests/contract/mcp.rs",
            r#"("memory_update", json!({"id": "a", "status": "solved"})),"#,
        ),
    ];
    let mut files = Vec::new();
    for dir in [
        "src", "crates", "tests", "plugins", "agents", "missions", "doc", "ui/src", "ui/tests",
    ] {
        walk(&root().join(dir), &mut files);
    }
    let texts = ["rs", "md", "txt", "sh", "json", "ts", "tsx", "mts", "toml", "yaml", "yml"];
    let mut found = Vec::new();
    for path in files {
        let rel = path.strip_prefix(root()).unwrap().to_string_lossy().to_string();
        let text_file = path.extension().is_some_and(|e| texts.contains(&e.to_string_lossy().as_ref()));
        if !text_file || allowed.contains(&rel.as_str()) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else { continue };
        for (n, line) in text.lines().enumerate() {
            if allowed_lines.contains(&(rel.as_str(), line.trim())) {
                continue;
            }
            if let Some(m) = said.find(line) {
                found.push(format!("{rel}:{}: {}", n + 1, m.as_str()));
            }
        }
    }
    assert!(found.is_empty(), "old status words (now todo / close):\n{}", found.join("\n"));
}

/// The memory page names the status values in its own language;
/// `ling_mem::memory::Status` decides them. The copy is built here from it:
/// a value added fails until the page follows. (The hooks and the engine's
/// recall name none: memory renders what they print.)
#[test]
fn the_status_words_outside_the_store_follow_it() {
    use ling_mem::memory::Status;
    let quoted = |q: &str, sep: &str, words: &[&str]| {
        words.iter().map(|w| format!("{q}{w}{q}")).collect::<Vec<_>>().join(sep)
    };
    let copies = [
        (
            "ui/src/components/memory/memoryApi.mts",
            format!("status?: {} | null;", quoted("'", " | ", &Status::NAMES)),
            1,
        ),
    ];
    for (file, want, times) in copies {
        let text = std::fs::read_to_string(root().join(file)).unwrap();
        assert_eq!(text.matches(&want).count(), times, "{file} should say {want} {times}x");
    }
}

/// A hook test that runs the session-start hook names the engine it may start
/// (`LINGGEN_BIN`) and turns the engine install off
/// (`LINGGEN_NO_ENGINE_INSTALL=1`): left out, the hook starts the `ling` on
/// PATH — the machine's installed engine — and leaves it running after the
/// test, or installs one.
#[test]
fn no_hook_test_starts_the_installed_engine() {
    let dir = root().join("plugins/linggen/hooks/tests");
    let mut bad = Vec::new();
    for entry in std::fs::read_dir(&dir).unwrap().flatten() {
        let path = entry.path();
        if path.extension().is_none_or(|e| e != "sh") {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap();
        let starts = text.contains("autostart.sh")
            || text.contains("hooks/antigravity.sh")
            || text.contains("hooks/cursor.sh");
        if starts && !(text.contains("LINGGEN_BIN=") && text.contains("LINGGEN_NO_ENGINE_INSTALL=1")) {
            bad.push(path.file_name().unwrap().to_string_lossy().to_string());
        }
    }
    assert!(bad.is_empty(), "hook tests that may start the installed engine: {bad:?}");
}
