//! Whether macOS lets this process talk to its own local network.
//!
//! System Settings › Privacy & Security › Local Network holds one switch per
//! app. While it is off, or the prompt is unanswered, no phone finds this Mac
//! and nothing says why. macOS has no call that tells the answer; it is
//! decided here and nowhere else ([`current`]).
//!
//! The sign is a multicast datagram that never leaves the Mac (TTL 0). Every
//! multicast address counts as the local network (Apple TN3179), and none is
//! a machine that could be off: refused with "No route to host" means this
//! process may not use the network. A refused send to one machine proves
//! nothing — a phone that is simply off answers the same after a few seconds.
//! Something else that drops local traffic (a VPN's block, a firewall) could
//! refuse it too, so a standing Bonjour record, which macOS registers only
//! with the permission, speaks against it.

use serde::Serialize;
use std::net::{IpAddr, Ipv4Addr};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum LocalNetwork {
    /// Not looked at (nothing here is open to the network, not a Mac), no
    /// network, or the signs disagree.
    Unknown,
    Allowed,
    /// Refused, or the person has not answered the prompt yet: macOS treats
    /// the two alike.
    Blocked,
}

/// What became of the multicast send.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Probe {
    Sent,
    Refused,
    /// No interface on a local network, or the send failed some other way.
    NoAnswer,
}

/// Set once this engine announces itself. Before that nothing is sent: the
/// probe itself raises macOS's prompt, which a closed engine has no use for.
static WATCHING: AtomicBool = AtomicBool::new(false);
/// Whether the present Bonjour registration was answered with a record.
static REGISTERED: AtomicBool = AtomicBool::new(false);

pub(crate) fn watch() {
    WATCHING.store(true, Relaxed);
}

/// The Bonjour thread tells what mDNSResponder said of its registration.
pub(crate) fn bonjour_registered(yes: bool) {
    REGISTERED.store(yes, Relaxed);
}

pub(crate) fn is_registered() -> bool {
    REGISTERED.load(Relaxed)
}

/// Asked afresh each time (a few system calls), so an answer in System
/// Settings shows at the next look.
pub(crate) fn current() -> LocalNetwork {
    if !WATCHING.load(Relaxed) {
        return LocalNetwork::Unknown;
    }
    decide(probe(), is_registered())
}

fn decide(probe: Probe, registered: bool) -> LocalNetwork {
    match (probe, registered) {
        (Probe::Sent, _) => LocalNetwork::Allowed,
        (Probe::Refused, false) => LocalNetwork::Blocked,
        // The switch was turned off a moment ago (the Bonjour thread registers
        // again within seconds), or something other than the switch refused.
        (Probe::Refused, true) | (Probe::NoAnswer, _) => LocalNetwork::Unknown,
    }
}

/// Whether a datagram to `to` must wait until that address has sent one here.
/// While blocked, macOS refuses the first send to a machine on this network,
/// and from then on also drops what that machine sends to the same socket;
/// a machine that speaks first is heard, and answered.
pub(crate) fn must_hear_first(to: IpAddr) -> bool {
    waits(to, &interfaces(), current)
}

fn waits(to: IpAddr, interfaces: &[Interface], state: impl FnOnce() -> LocalNetwork) -> bool {
    // A peer's socket is IPv4 only.
    let IpAddr::V4(to) = to else { return false };
    on_link(to, interfaces) && state() == LocalNetwork::Blocked
}

/// An IPv4 address of this Mac on a broadcast network (Wi-Fi, Ethernet — not
/// loopback, not a VPN's tunnel).
#[derive(Debug, Clone, Copy)]
struct Interface {
    addr: Ipv4Addr,
    mask: Ipv4Addr,
}

fn on_link(to: Ipv4Addr, interfaces: &[Interface]) -> bool {
    interfaces
        .iter()
        .any(|i| to.to_bits() & i.mask.to_bits() == i.addr.to_bits() & i.mask.to_bits())
}

pub(crate) fn probe() -> Probe {
    read(interfaces().iter().map(|i| send_multicast(i.addr)))
}

/// One interface that sends is enough; "No route to host" on all is a refusal.
fn read(sends: impl Iterator<Item = std::io::Result<()>>) -> Probe {
    let mut seen = Probe::NoAnswer;
    for sent in sends {
        match sent {
            Ok(()) => return Probe::Sent,
            Err(e) if e.kind() == std::io::ErrorKind::HostUnreachable => seen = Probe::Refused,
            Err(_) => {}
        }
    }
    seen
}

#[cfg(target_os = "macos")]
fn send_multicast(from: Ipv4Addr) -> std::io::Result<()> {
    use std::os::fd::AsRawFd;
    let socket = std::net::UdpSocket::bind("0.0.0.0:0")?;
    socket.set_multicast_ttl_v4(0)?;
    socket.set_multicast_loop_v4(false)?;
    let via = libc::in_addr {
        s_addr: u32::from_ne_bytes(from.octets()),
    };
    let set = unsafe {
        libc::setsockopt(
            socket.as_raw_fd(),
            libc::IPPROTO_IP,
            libc::IP_MULTICAST_IF,
            std::ptr::from_ref(&via).cast(),
            std::mem::size_of_val(&via) as libc::socklen_t,
        )
    };
    if set != 0 {
        return Err(std::io::Error::last_os_error());
    }
    // All hosts, the discard port.
    socket
        .send_to(&[0], (Ipv4Addr::new(224, 0, 0, 1), 9))
        .map(drop)
}

#[cfg(target_os = "macos")]
fn interfaces() -> Vec<Interface> {
    let mut found = Vec::new();
    let mut list: *mut libc::ifaddrs = std::ptr::null_mut();
    if unsafe { libc::getifaddrs(&mut list) } != 0 {
        return found;
    }
    let mut next = list;
    while let Some(entry) = unsafe { next.as_ref() } {
        next = entry.ifa_next;
        let flags = entry.ifa_flags as i32;
        if flags & libc::IFF_BROADCAST == 0
            || flags & libc::IFF_UP == 0
            || flags & libc::IFF_RUNNING == 0
        {
            continue;
        }
        let (Some(addr), false) = (ipv4_of(entry.ifa_addr), entry.ifa_netmask.is_null()) else {
            continue;
        };
        // A netmask's family field is not always filled in; its bytes are.
        let mask = unsafe {
            (*entry.ifa_netmask.cast::<libc::sockaddr_in>())
                .sin_addr
                .s_addr
        };
        found.push(Interface {
            addr,
            mask: Ipv4Addr::from(mask.to_ne_bytes()),
        });
    }
    unsafe { libc::freeifaddrs(list) };
    found
}

#[cfg(target_os = "macos")]
fn ipv4_of(addr: *const libc::sockaddr) -> Option<Ipv4Addr> {
    let family = unsafe { addr.as_ref() }?.sa_family;
    if i32::from(family) != libc::AF_INET {
        return None;
    }
    let ip = unsafe { (*addr.cast::<libc::sockaddr_in>()).sin_addr.s_addr };
    Some(Ipv4Addr::from(ip.to_ne_bytes()))
}

// Only macOS has this permission: elsewhere there is nothing to look at.
#[cfg(not(target_os = "macos"))]
fn interfaces() -> Vec<Interface> {
    Vec::new()
}

#[cfg(not(target_os = "macos"))]
fn send_multicast(_from: Ipv4Addr) -> std::io::Result<()> {
    Ok(())
}

/// Open System Settings at Privacy & Security. The three link forms
/// tried on 26.6 stop there, not at its Local Network list, so the page's line
/// names the rest.
pub(crate) fn open_settings() -> std::io::Result<()> {
    crate::server::chat::open_in_browser(
        "x-apple.systempreferences:com.apple.settings.PrivacySecurity.extension?Privacy_LocalNetwork",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Error, ErrorKind};

    fn refused() -> std::io::Result<()> {
        Err(Error::from_raw_os_error(libc::EHOSTUNREACH))
    }

    #[test]
    fn a_multicast_that_goes_is_allowed() {
        assert_eq!(read([Ok(())].into_iter()), Probe::Sent);
        // A second interface that refuses does not outweigh the first.
        assert_eq!(read([refused(), Ok(())].into_iter()), Probe::Sent);
        assert_eq!(decide(Probe::Sent, false), LocalNetwork::Allowed);
        assert_eq!(decide(Probe::Sent, true), LocalNetwork::Allowed);
    }

    #[test]
    fn a_refused_multicast_with_no_bonjour_record_is_blocked() {
        assert_eq!(read([refused()].into_iter()), Probe::Refused);
        assert_eq!(decide(Probe::Refused, false), LocalNetwork::Blocked);
    }

    #[test]
    fn no_network_or_signs_that_disagree_are_unknown() {
        assert_eq!(read(std::iter::empty()), Probe::NoAnswer);
        let gone = Err(Error::from(ErrorKind::AddrNotAvailable));
        assert_eq!(read([gone].into_iter()), Probe::NoAnswer);
        assert_eq!(decide(Probe::NoAnswer, false), LocalNetwork::Unknown);
        assert_eq!(decide(Probe::Refused, true), LocalNetwork::Unknown);
    }

    #[test]
    fn the_wire_words() {
        let all = [
            LocalNetwork::Unknown,
            LocalNetwork::Allowed,
            LocalNetwork::Blocked,
        ];
        assert_eq!(
            serde_json::json!(all),
            serde_json::json!(["unknown", "allowed", "blocked"])
        );
    }

    #[test]
    fn only_this_macs_own_network_is_on_link() {
        let wifi = Interface {
            addr: Ipv4Addr::new(10, 0, 4, 7),
            mask: Ipv4Addr::new(255, 255, 252, 0),
        };
        assert!(on_link(Ipv4Addr::new(10, 0, 7, 200), &[wifi]));
        assert!(!on_link(Ipv4Addr::new(10, 0, 8, 1), &[wifi]));
        assert!(!on_link(Ipv4Addr::new(203, 0, 113, 5), &[wifi]));
        assert!(!on_link(Ipv4Addr::new(10, 0, 7, 200), &[]));
    }

    #[test]
    fn only_a_blocked_mac_waits_and_only_for_its_own_network() {
        let wifi = [Interface {
            addr: Ipv4Addr::new(10, 0, 4, 7),
            mask: Ipv4Addr::new(255, 255, 255, 0),
        }];
        let phone = IpAddr::from([10, 0, 4, 9]);
        assert!(waits(phone, &wifi, || LocalNetwork::Blocked));
        assert!(!waits(phone, &wifi, || LocalNetwork::Allowed));
        assert!(!waits(phone, &wifi, || LocalNetwork::Unknown));
        assert!(!waits(IpAddr::from([203, 0, 113, 5]), &wifi, || {
            LocalNetwork::Blocked
        }));
    }

    /// Nothing is sent, so no prompt is raised, by an engine that announces
    /// nothing (loopback only, a test, a scratch home).
    #[test]
    fn an_engine_that_announces_nothing_is_not_looked_at() {
        assert!(!WATCHING.load(Relaxed));
        assert_eq!(current(), LocalNetwork::Unknown);
    }
}
