//! A memory server for tests: the hosted memory on a temp store, served on a
//! free loopback port — what the engine hosts, without the engine.

use std::net::SocketAddr;

static HELD: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Held by a test that touches the process's one registry (`registry()`):
/// one that connects servers — `connect_all` replaces them wholesale, so two
/// such tests at once would wipe each other's; connect nothing at the end —
/// and one that reads it, directly or by building a prompt (its MCP servers'
/// instructions come from it), so a connect beside it cannot change what it
/// reads halfway. `a_test_that_reads_the_registry_holds_it` keeps it so.
pub(crate) async fn global_registry() -> tokio::sync::MutexGuard<'static, ()> {
    HELD.lock().await
}

/// [`global_registry`] for a test that is not async.
pub(crate) fn global_registry_blocking() -> tokio::sync::MutexGuard<'static, ()> {
    HELD.blocking_lock()
}

/// The MCP URL of a fresh memory on a temp store. Keep the dir alive.
pub(crate) async fn mcp_url() -> (String, tempfile::TempDir) {
    let dir = tempfile::tempdir().expect("a temp store");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a free port");
    let port = listener.local_addr().expect("its port").port();
    let state = ling_mem::hosted::open_quiet_fake(dir.path(), format!("http://127.0.0.1:{port}"))
        .await
        .expect("open the temp store");
    let app = ling_mem::hosted::router(state);
    tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await;
    });
    (format!("http://127.0.0.1:{port}/mcp"), dir)
}

/// The calls through which a test reads the registry: itself, and the prompt
/// builds (`prompt::system_message` reads its servers' instructions).
const READS: &[&str] = &[
    "mcp_client::registry()",
    "registry().",
    "prepare_loop_messages(",
    ".system_message(",
    "rebuild_system_message(",
    "handle_parallel_batch(",
];

/// What in a test's body holds the registry: the lock, or a helper that takes it.
const HOLDS: &[&str] = &["global_registry", "with_memory()"];

/// The lock. In the engine's tests (one process, with the tests that connect
/// servers) a test that reads the registry holds it. The binary's tests run
/// in a process of their own where no test connects one, so there a test may
/// read it freely but never connects.
#[test]
fn a_test_that_reads_the_registry_holds_it() {
    let engine = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut unheld = Vec::new();
    for (file, name, body) in test_bodies(&engine.join("src")) {
        if READS.iter().any(|r| body.contains(r)) && !HOLDS.iter().any(|h| body.contains(h)) {
            unheld.push(format!("{file}: {name}"));
        }
    }
    assert!(
        unheld.is_empty(),
        "these tests read the global MCP registry without holding \
         test_memory::global_registry() (or _blocking):\n{}",
        unheld.join("\n")
    );
    let mut connecting = Vec::new();
    for (file, name, body) in test_bodies(&engine.join("../../src")) {
        if body.contains("connect_all(") {
            connecting.push(format!("{file}: {name}"));
        }
    }
    assert!(
        connecting.is_empty(),
        "a binary test connects the global MCP registry; its readers there hold no lock:\n{}",
        connecting.join("\n")
    );
}

/// Every `#[test]` / `#[tokio::test]` function under `dir`: its file, name and body.
fn test_bodies(dir: &std::path::Path) -> Vec<(String, String, String)> {
    let mut files = Vec::new();
    rust_files(dir, &mut files);
    let mut out = Vec::new();
    for file in files {
        let text = std::fs::read_to_string(&file).unwrap();
        let mut at = 0;
        while let Some(found) = next_test(&text, at) {
            let (name, open) = found;
            let close = body_end(&text, open);
            out.push((
                file.display().to_string(),
                name,
                text[open..close].to_string(),
            ));
            at = close;
        }
    }
    out
}

fn rust_files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// The next test function from `at`: its name and the index of its body's `{`.
fn next_test(text: &str, at: usize) -> Option<(String, usize)> {
    let mut from = at;
    loop {
        let rest = &text[from..];
        let attr = ["#[test]", "#[tokio::test"]
            .iter()
            .filter_map(|a| rest.find(a))
            .min()?;
        let after = from + attr;
        let fn_at = after + text[after..].find("fn ")?;
        let name: String = text[fn_at + 3..]
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .collect();
        let open = fn_at + text[fn_at..].find('{')?;
        if !name.is_empty() {
            return Some((name, open));
        }
        from = after + 1;
    }
}

/// The index just past the `}` that closes the brace at `open`, reading
/// past strings, raw strings, char literals and comments.
fn body_end(text: &str, open: usize) -> usize {
    let b = text.as_bytes();
    let (mut i, mut depth) = (open, 0usize);
    while i < b.len() {
        match b[i] {
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return i + 1;
                }
            }
            b'/' if b.get(i + 1) == Some(&b'/') => {
                i += text[i..].find('\n').unwrap_or(text.len() - i);
            }
            b'r' if matches!(b.get(i + 1), Some(b'"' | b'#'))
                && !b[i - 1].is_ascii_alphanumeric()
                && b[i - 1] != b'_' =>
            {
                let hashes = b[i + 1..].iter().take_while(|c| **c == b'#').count();
                if b.get(i + 1 + hashes) == Some(&b'"') {
                    let end = format!("\"{}", "#".repeat(hashes));
                    let start = i + 2 + hashes;
                    i = start + text[start..].find(&end).unwrap_or(0) + end.len() - 1;
                }
            }
            b'"' => {
                i += 1;
                while i < b.len() && b[i] != b'"' {
                    if b[i] == b'\\' {
                        i += 1;
                    }
                    i += 1;
                }
            }
            b'\'' => {
                // A char literal ('{', '\n', '"'), never a lifetime ('a).
                if b.get(i + 1) == Some(&b'\\') {
                    i += text[i + 2..].find('\'').map_or(0, |n| n + 2);
                } else if b.get(i + 2) == Some(&b'\'') {
                    i += 2;
                }
            }
            _ => {}
        }
        i += 1;
    }
    text.len()
}
