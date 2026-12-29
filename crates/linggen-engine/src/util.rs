//! Small helpers every layer may use. One copy of each: look here before
//! writing another.

use std::path::{Path, PathBuf};

/// The current process's executable, with any launch symlinks resolved.
pub fn resolved_current_exe() -> std::io::Result<PathBuf> {
    let path = std::env::current_exe()?;
    // An updater may have just moved or removed the running executable.
    Ok(path.canonicalize().unwrap_or(path))
}

/// Bytes as lowercase hex — how every digest here is written.
pub fn hex(bytes: impl AsRef<[u8]>) -> String {
    bytes.as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

/// A file's SHA-256 in hex, read in pieces: a file may be larger than memory.
pub fn file_sha256(path: &Path) -> std::io::Result<String> {
    use sha2::Digest;
    use std::io::Read;
    let mut file = std::fs::File::open(path)?;
    let mut hasher = sha2::Sha256::new();
    let mut piece = vec![0u8; 64 * 1024];
    loop {
        match file.read(&mut piece)? {
            0 => return Ok(hex(hasher.finalize())),
            n => hasher.update(&piece[..n]),
        }
    }
}

/// Mark a file we wrote as runnable (0755). Nothing to do off unix.
#[cfg(unix)]
pub fn set_executable(path: &std::path::Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
}

#[cfg(not(unix))]
pub fn set_executable(_path: &std::path::Path) -> std::io::Result<()> {
    Ok(())
}

/// Signal the whole process group a child of ours leads.
#[cfg(unix)]
pub fn kill_group(pid: Option<u32>, signal: i32) {
    if let Some(pid) = pid {
        // SAFETY: a signal to a group this program created; no memory is touched.
        unsafe {
            libc::killpg(pid as i32, signal);
        }
    }
}

#[cfg(not(unix))]
pub fn kill_group(_pid: Option<u32>, _signal: i32) {}

/// For `#[serde(default = …)]` on a switch that is on unless turned off.
pub fn default_true() -> bool {
    true
}

/// Han, kana and Hangul: scripts written without spaces between words.
pub fn is_cjk(c: char) -> bool {
    matches!(c,
        '\u{3040}'..='\u{30FF}'   // Hiragana, Katakana
        | '\u{3400}'..='\u{4DBF}' // CJK Extension A
        | '\u{4E00}'..='\u{9FFF}' // CJK Unified Ideographs
        | '\u{F900}'..='\u{FAFF}' // CJK Compatibility Ideographs
        | '\u{1100}'..='\u{11FF}' // Hangul Jamo
        | '\u{AC00}'..='\u{D7AF}' // Hangul Syllables
        | '\u{20000}'..='\u{2A6DF}' // CJK Extension B
    )
}

#[cfg(test)]
mod cjk_tests {
    #[test]
    fn scripts_and_non_cjk() {
        for (c, expected) in [
            ('中', true), ('あ', true), ('ア', true), ('한', true),
            ('ᄀ', true), ('𠀀', true), ('a', false), ('é', false),
            ('1', false), (' ', false), ('😀', false),
        ] {
            assert_eq!(super::is_cjk(c), expected, "{c:?}");
        }
    }
}

pub fn now_ts_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub fn now_ts_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Bin directories a user's shell has but launchd's stock
/// `PATH=/usr/bin:/bin:/usr/sbin:/sbin` does not: package managers,
/// per-user installers, language installs (rustup, Go). Only the ones that
/// exist are used. The Flutter SDK has no standard home, so its usual
/// spots are listed.
const EXTRA_BIN_DIRS: [&str; 9] = [
    "~/.local/bin",
    "/usr/local/bin",
    "/usr/local/sbin",
    "/opt/homebrew/bin",
    "/opt/homebrew/sbin",
    "~/.cargo/bin",
    "~/dev/flutter/bin",
    "~/flutter/bin",
    "~/development/flutter/bin",
];

/// `$PATH` for shell children, with the user bin dirs above appended.
///
/// A GUI-launched daemon (Linggen.app → launchd) inherits launchd's stock
/// PATH and hands it to every `sh -c` child, so tools the usual installers
/// drop — `ling-mem` in `~/.local/bin`, anything from Homebrew, `cargo` in
/// `~/.cargo/bin` — are simply not found. A daemon started from a terminal
/// inherits the full interactive PATH and works, which is what makes the
/// failure look intermittent.
///
/// Appended, never prepended: the inherited PATH keeps the precedence it
/// already has, so this only resolves commands that would otherwise fail.
/// Computed once — the directory set doesn't change while the daemon runs.
pub fn shell_path() -> &'static str {
    static PATH: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    PATH.get_or_init(|| {
        let inherited = std::env::var("PATH").unwrap_or_default();
        let extras: Vec<std::path::PathBuf> = EXTRA_BIN_DIRS
            .iter()
            .map(|d| resolve_path(std::path::Path::new(d)))
            .collect();
        // Managed-runtime bins go last, and unconditionally: the prewarm
        // task creates them while the daemon runs, so an is_dir() gate here
        // would leave a first boot without them until restart.
        join_path(&inherited, &extras, &crate::runtime::path_dirs())
    })
}

/// `inherited`, then each of `extras` that is a directory, then every one of
/// `always` — each dir once, first occurrence wins.
fn join_path(
    inherited: &str,
    extras: &[std::path::PathBuf],
    always: &[std::path::PathBuf],
) -> String {
    let mut dirs: Vec<String> = Vec::new();
    let mut add = |dir: String| {
        if !dir.is_empty() && !dirs.contains(&dir) {
            dirs.push(dir);
        }
    };
    inherited.split(':').for_each(|d| add(d.to_string()));
    extras
        .iter()
        .filter(|d| d.is_dir())
        .for_each(|d| add(d.to_string_lossy().to_string()));
    always
        .iter()
        .for_each(|d| add(d.to_string_lossy().to_string()));
    dirs.join(":")
}

/// Marks where a wrapped command's output ends and its final `pwd` begins.
pub const CWD_SENTINEL: &str = "__LINGGEN_CWD__";

/// `command`, then the sentinel and `pwd`, keeping the command's exit code.
///
/// Joined on a NEWLINE, never `;`: a command that ends in `&`, in a newline,
/// or in a heredoc terminator made `…; __linggen_ec` a syntax error, and `sh`
/// then ran nothing at all — a background `nohup … &` was simply never
/// started (2026-09-23), a trailing newline failed the same way (2026-07-27).
pub fn wrap_with_cwd_sentinel(command: &str) -> String {
    format!("{command}\n__linggen_ec=$?; echo '{CWD_SENTINEL}'; pwd; exit $__linggen_ec")
}

/// Expand bare `~` and `~/…` against `home`, without canonicalizing.
/// Named users and paths without a leading tilde are left alone, as is
/// every path when `home` is unknown. The suffix uses the existing `Path::join`
/// semantics; expansion does not otherwise rewrite the path.
pub fn expand_tilde(path: &Path, home: Option<&Path>) -> PathBuf {
    let Some(home) = home else {
        return path.to_path_buf();
    };
    let text = path.to_string_lossy();
    if text == "~" {
        home.to_path_buf()
    } else if let Some(rest) = text.strip_prefix("~/") {
        home.join(rest)
    } else {
        path.to_path_buf()
    }
}

/// Resolve a path. Expands a leading `~` to `$HOME` first, then follows
/// symlinks via `canonicalize`. On macOS, `/tmp` → `/private/tmp`.
///
/// Falls back to the expanded-but-not-canonicalized path when the target
/// doesn't exist, so callers that want a best-effort absolute path (e.g.
/// mission cwd before directories are created) still get a usable value.
pub fn resolve_path(path: &Path) -> PathBuf {
    let expanded = expand_tilde(path, dirs::home_dir().as_deref());
    expanded.canonicalize().unwrap_or(expanded)
}

/// `rel` under `root`, if it stays there: `rel` is normalised first (only
/// plain names — no root, no `..`, no prefix), then the deepest part of the
/// path that exists has its links followed and must still lie inside the
/// real `root`. A part not made yet is checked through the folder that will
/// hold it. The one check every "a path inside this root" asks.
pub fn inside(root: &Path, rel: &Path) -> Option<PathBuf> {
    use std::path::Component;
    let mut parts = Vec::new();
    for part in rel.components() {
        match part {
            Component::Normal(name) => parts.push(name),
            Component::CurDir => {}
            _ => return None,
        }
    }
    let real_root = root.canonicalize().ok()?;
    let mut real = real_root.clone();
    let mut rest = parts.as_slice();
    while let Some((name, tail)) = rest.split_first() {
        match real.join(name).canonicalize() {
            Ok(next) => {
                real = next;
                rest = tail;
            }
            // There but not followable (a dangling link): refused.
            Err(_) if real.join(name).symlink_metadata().is_ok() => return None,
            Err(_) => break,
        }
    }
    if !real.starts_with(&real_root) {
        return None;
    }
    Some(rest.iter().fold(real, |path, name| path.join(name)))
}

#[cfg(test)]
pub(crate) mod tilde_cases {
    use std::path::Path;

    /// One reading everywhere — the gate, the file tools, the log folder:
    /// `~` and `~/…` are the home folder; a named user's `~name`, a tilde
    /// that is not first, and every path when the home folder is unknown
    /// are left as written. (Until 2026-11-17 the file tools and the log
    /// folder kept a bare `~` literal while the gate read it as home.)
    pub(crate) fn check(expand: impl Fn(&str, Option<&Path>) -> String) {
        let home = Path::new("fixture-home");
        let sep = std::path::MAIN_SEPARATOR;
        let child = format!("fixture-home{sep}x");
        let trailing = format!("fixture-home{sep}");
        for (input, expected) in [
            ("~", "fixture-home"),
            ("~/x", child.as_str()),
            ("~x", "~x"),
            ("~user/x", "~user/x"),
            ("x/~/y", "x/~/y"),
            ("", ""),
            ("x/y", "x/y"),
            ("~/", trailing.as_str()),
        ] {
            assert_eq!(expand(input, Some(home)), expected, "{input:?} with home");
            assert_eq!(expand(input, None), input, "{input:?} without home");
        }
    }
}

/// The text a panic carried — `panic!("…")` and failed assertions give a
/// `&str` or a `String`; anything else has no words.
pub fn panic_message(payload: &(dyn std::any::Any + Send)) -> String {
    payload
        .downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "a panic with no message".to_string())
}

/// Await a fallible future, turning a panic inside it into an error. A panic
/// that unwinds a spawned task ends it with no result: a chat turn then never
/// finishes and says nothing, where an error reaches every caller's existing
/// failure handling.
pub async fn panic_as_error<T>(
    fut: impl std::future::Future<Output = anyhow::Result<T>>,
) -> anyhow::Result<T> {
    use futures_util::FutureExt;
    std::panic::AssertUnwindSafe(fut)
        .catch_unwind()
        .await
        .unwrap_or_else(|payload| {
            Err(anyhow::anyhow!(
                "internal error, the turn stopped: {}",
                panic_message(&*payload)
            ))
        })
}

/// Poison-tolerant locking for std `Mutex`.
///
/// A panic while a std lock is held marks it poisoned, and `lock().unwrap()`
/// then panics in every later caller — one bad request would take a registry
/// or cache down for the rest of the daemon's life. The data is whatever the
/// panicking thread left, which for these caches and registries is still
/// usable, so recover the guard instead.
pub trait LockExt<T: ?Sized> {
    fn lock_ok(&self) -> std::sync::MutexGuard<'_, T>;
}

impl<T: ?Sized> LockExt<T> for std::sync::Mutex<T> {
    fn lock_ok(&self) -> std::sync::MutexGuard<'_, T> {
        self.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// The `RwLock` side of [`LockExt`].
pub trait RwLockExt<T: ?Sized> {
    fn read_ok(&self) -> std::sync::RwLockReadGuard<'_, T>;
    fn write_ok(&self) -> std::sync::RwLockWriteGuard<'_, T>;
}

impl<T: ?Sized> RwLockExt<T> for std::sync::RwLock<T> {
    fn read_ok(&self) -> std::sync::RwLockReadGuard<'_, T> {
        self.read().unwrap_or_else(|e| e.into_inner())
    }
    fn write_ok(&self) -> std::sync::RwLockWriteGuard<'_, T> {
        self.write().unwrap_or_else(|e| e.into_inner())
    }
}

/// Constant-time equality for secrets (device tokens), so a caller cannot
/// learn a token byte by byte from response timing.
pub fn ct_eq(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

#[cfg(test)]
mod panic_tests {
    use super::*;

    #[tokio::test]
    async fn a_panic_comes_back_as_an_error_with_its_message() {
        let err = panic_as_error(async {
            let s = String::from("月");
            let _ = &s[..1];
            Ok(())
        })
        .await
        .unwrap_err();
        assert!(err
            .to_string()
            .starts_with("internal error, the turn stopped: "));
        assert!(err.to_string().contains("char boundary"), "{err}");
    }

    #[tokio::test]
    async fn results_pass_through_untouched() {
        assert_eq!(panic_as_error(async { Ok(7) }).await.unwrap(), 7);
        let err = panic_as_error(async { Err::<(), _>(anyhow::anyhow!("model timed out")) })
            .await
            .unwrap_err();
        assert_eq!(err.to_string(), "model timed out");
    }

    #[test]
    fn a_formatted_panic_keeps_its_words() {
        let payload = std::panic::catch_unwind(|| panic!("tool {} broke", "Read")).unwrap_err();
        assert_eq!(panic_message(&*payload), "tool Read broke");
    }

    /// Runs `command` wrapped, returning (exit code, stdout).
    fn run_wrapped(command: &str) -> (i32, String) {
        let out = std::process::Command::new("sh")
            .arg("-c")
            .arg(wrap_with_cwd_sentinel(command))
            .current_dir("/tmp")
            .output()
            .unwrap();
        (
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stdout).into(),
        )
    }

    #[test]
    fn a_wrapped_command_keeps_its_exit_code_and_reports_its_cwd() {
        let (code, out) = run_wrapped("echo hi; false");
        assert_eq!(code, 1);
        assert!(out.starts_with("hi\n"));
        assert!(out.contains(&format!("{CWD_SENTINEL}\n")));
    }

    #[test]
    fn a_trailing_ampersand_newline_or_heredoc_still_runs() {
        for command in ["sleep 0 &", "echo a\n", "cat <<EOF\nbody\nEOF"] {
            let (code, out) = run_wrapped(command);
            assert_eq!(code, 0, "{command:?} failed: {out}");
            assert!(out.contains(CWD_SENTINEL), "{command:?} lost the sentinel");
        }
    }
}

#[cfg(test)]
mod shell_path_tests {
    use super::*;

    #[test]
    fn extras_are_appended_only_when_present_and_never_twice() {
        let tmp = tempfile::tempdir().unwrap();
        let cargo = tmp.path().join("cargo/bin");
        let flutter = tmp.path().join("flutter/bin");
        let missing = tmp.path().join("nowhere/bin");
        std::fs::create_dir_all(&cargo).unwrap();
        std::fs::create_dir_all(&flutter).unwrap();
        let cargo_s = cargo.to_string_lossy().to_string();
        let flutter_s = flutter.to_string_lossy().to_string();

        // The user already has flutter on PATH: it keeps its place up front.
        let inherited = format!("{flutter_s}:/usr/bin::/bin:/usr/bin");
        let runtime = tmp.path().join("runtime/bin"); // not created yet
        let got = join_path(
            &inherited,
            &[cargo.clone(), missing, flutter.clone(), cargo.clone()],
            &[runtime.clone()],
        );
        let want = [
            flutter_s.as_str(),
            "/usr/bin",
            "/bin",
            cargo_s.as_str(),
            &runtime.to_string_lossy(),
        ]
        .join(":");
        assert_eq!(got, want);
    }

    #[test]
    fn the_cargo_and_flutter_homes_are_listed() {
        assert!(EXTRA_BIN_DIRS.contains(&"~/.cargo/bin"));
        assert!(EXTRA_BIN_DIRS.iter().any(|d| d.ends_with("flutter/bin")));
    }
}
