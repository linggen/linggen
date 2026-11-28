//! How long ago anyone touched this Mac's keyboard or pointer, in any
//! program: macOS's own HID idle counter (`ioreg -c IOHIDSystem`). It needs
//! no permission and says nothing about which keys or which program — only
//! the seconds. It tells "away from the Mac" from "working in another
//! program", which Linggen's own page beats cannot (doc/perception-spec.md).

/// Seconds since the last keyboard or pointer input on this Mac. `None` off
/// macOS, or when the counter cannot be read.
pub(crate) fn seconds_since_input() -> Option<u64> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let out = std::process::Command::new("/usr/sbin/ioreg")
        .args(["-c", "IOHIDSystem", "-d", "4"])
        .output()
        .ok()?;
    parse_idle_ns(&String::from_utf8_lossy(&out.stdout)).map(|ns| ns / 1_000_000_000)
}

/// The first `"HIDIdleTime" = <ns>` in ioreg's listing.
fn parse_idle_ns(listing: &str) -> Option<u64> {
    listing
        .lines()
        .find(|line| line.contains("\"HIDIdleTime\""))?
        .rsplit('=')
        .next()?
        .trim()
        .parse()
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_idle_counter_from_an_ioreg_listing() {
        let listing = "  |   \"HIDParameters\" = {}\n  |   \"HIDIdleTime\" = 42500000000\n";
        assert_eq!(parse_idle_ns(listing), Some(42_500_000_000));
        assert_eq!(parse_idle_ns("nothing here"), None);
    }
}
