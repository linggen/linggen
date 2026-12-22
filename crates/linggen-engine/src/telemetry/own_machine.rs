//! Whether this engine is one of our own runs — a build being developed, a
//! scratch home, a CI runner, a test VM — which is never counted as a user.
//!
//! The one place that decides it; [`Telemetry::new`](super::Telemetry) asks
//! once. The test tools also opt out by hand (`LINGGEN_NO_TELEMETRY`, the
//! gate's `no-telemetry` file, `scripts/gate/vm/telemetry.sh`); this catches
//! the run that forgot, which is how nearly every "machine" counted before
//! 2026-11-20 came to be a test VM. Nothing about the reason is sent.

use std::path::{Path, PathBuf};

/// Why a run is ours.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Ours {
    /// The binary runs from where cargo built it.
    DevBuild,
    /// Linggen's home is in a cache or temporary folder: a test world.
    ScratchHome,
    /// A CI runner.
    Ci,
    /// macOS itself runs in a virtual machine (the release gate's guests). A
    /// Linux VM is not a reason: people run Linggen on cloud servers.
    MacGuest,
}

/// What the rule looks at, gathered once.
struct Facts {
    exe: Option<PathBuf>,
    home: PathBuf,
    temp: PathBuf,
    ci: bool,
    mac_guest: bool,
}

pub(crate) fn ours(home: &Path) -> Option<Ours> {
    judge(&Facts {
        exe: std::env::current_exe().and_then(|p| p.canonicalize()).ok(),
        home: home.canonicalize().unwrap_or_else(|_| home.to_path_buf()),
        temp: std::env::temp_dir(),
        ci: matches!(std::env::var("CI").as_deref(), Ok("true") | Ok("1")),
        mac_guest: mac_guest(),
    })
}

fn judge(f: &Facts) -> Option<Ours> {
    if cfg!(debug_assertions) && !cfg!(test) || f.exe.as_deref().is_some_and(in_cargo_target) {
        return Some(Ours::DevBuild);
    }
    if is_scratch(&f.home, &f.temp) {
        return Some(Ours::ScratchHome);
    }
    if f.ci {
        return Some(Ours::Ci);
    }
    f.mac_guest.then_some(Ours::MacGuest)
}

/// Cargo tags its target folder with a `CACHEDIR.TAG` and keeps a
/// `.fingerprint` folder beside what it built; a worktree seeded with a copy of
/// one profile has only the second. `cargo install` copies the binary out, so a
/// person who installed that way still counts.
fn in_cargo_target(exe: &Path) -> bool {
    exe.ancestors()
        .skip(1)
        .any(|dir| dir.join("CACHEDIR.TAG").is_file() || dir.join(".fingerprint").is_dir())
}

fn is_scratch(home: &Path, temp: &Path) -> bool {
    let temp = temp.canonicalize().unwrap_or_else(|_| temp.to_path_buf());
    home.starts_with(temp)
        || ["/tmp", "/private/tmp"].iter().any(|t| home.starts_with(t))
        || home.components().any(|c| c.as_os_str() == ".cache")
}

#[cfg(target_os = "macos")]
fn mac_guest() -> bool {
    let mut present: libc::c_int = 0;
    let mut size = std::mem::size_of::<libc::c_int>();
    // SAFETY: the name is a C string, and `present` / `size` describe one c_int the call may write.
    let rc = unsafe {
        libc::sysctlbyname(
            c"kern.hv_vmm_present".as_ptr(),
            (&mut present as *mut libc::c_int).cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    rc == 0 && present != 0
}

#[cfg(not(target_os = "macos"))]
fn mac_guest() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a_persons() -> Facts {
        Facts {
            exe: Some("/Applications/Linggen.app/Contents/Resources/ling".into()),
            home: "/Users/alex/.linggen".into(),
            temp: "/var/folders/ab/T".into(),
            ci: false,
            mac_guest: false,
        }
    }

    #[test]
    fn an_installed_engine_on_a_persons_home_counts() {
        assert_eq!(judge(&a_persons()), None);
        for exe in [
            "/Users/alex/.local/bin/ling",
            "/Users/alex/.cargo/bin/ling",
            "/root/.linggen/bin/ling",
        ] {
            assert_eq!(
                judge(&Facts {
                    exe: Some(exe.into()),
                    ..a_persons()
                }),
                None,
                "{exe}"
            );
        }
        assert_eq!(
            judge(&Facts {
                home: "/root/.linggen".into(),
                ..a_persons()
            }),
            None
        );
    }

    #[test]
    fn a_binary_run_from_cargos_target_folder_is_ours() {
        for mark in ["CACHEDIR.TAG", "fast/.fingerprint/"] {
            let target = tempfile::tempdir().unwrap();
            let exe = target.path().join("fast/ling");
            std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
            assert_eq!(
                judge(&Facts {
                    exe: Some(exe.clone()),
                    ..a_persons()
                }),
                None
            );
            match mark.ends_with('/') {
                true => std::fs::create_dir(target.path().join(mark)).unwrap(),
                false => std::fs::write(
                    target.path().join(mark),
                    "Signature: 8a477f597d28d172789f06886806bc55",
                )
                .unwrap(),
            }
            assert_eq!(
                judge(&Facts {
                    exe: Some(exe),
                    ..a_persons()
                }),
                Some(Ours::DevBuild),
                "{mark}"
            );
        }
    }

    #[test]
    fn a_scratch_home_is_ours() {
        for home in [
            "/Users/alex/.cache/linggen-test-home/linggen/.linggen",
            "/private/tmp/world/.linggen",
            "/tmp/x",
            "/var/folders/ab/T/w1/.linggen",
        ] {
            assert_eq!(
                judge(&Facts {
                    home: home.into(),
                    ..a_persons()
                }),
                Some(Ours::ScratchHome),
                "{home}"
            );
        }
    }

    #[test]
    fn a_ci_runner_and_a_mac_guest_are_ours() {
        assert_eq!(
            judge(&Facts {
                ci: true,
                ..a_persons()
            }),
            Some(Ours::Ci)
        );
        assert_eq!(
            judge(&Facts {
                mac_guest: true,
                ..a_persons()
            }),
            Some(Ours::MacGuest)
        );
    }

    /// The build this test runs in is under cargo's target folder: the real
    /// reading, not a made-up one.
    #[test]
    fn this_very_test_run_is_ours() {
        assert!(ours(Path::new("/Users/alex/.linggen")).is_some());
    }
}
