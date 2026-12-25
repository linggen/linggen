//! The standing a peer is judged by at its check points — the session
//! streams, the media channel, the events and page state it is sent — kept
//! with the device it was resolved for (`control::standing_for`).
//!
//! Resolved again when the device the peer named changes, and at most
//! [`FRESH`] after the last time, so a level set on this Mac reaches a live
//! channel without a reconnect.

use std::time::{Duration, Instant};

use crate::server::person::{Person, Standing};
use crate::server::rtc::UserContext;

/// How long a resolved standing is taken as current.
const FRESH: Duration = Duration::from_secs(2);

pub(super) struct PeerStanding {
    device: Option<String>,
    standing: Standing,
    at: Instant,
}

impl PeerStanding {
    pub(super) fn new(user_ctx: &UserContext, device: Option<String>) -> Self {
        Self {
            standing: super::control::standing_for(user_ctx, device.as_deref()),
            device,
            at: Instant::now(),
        }
    }

    /// The standing last resolved.
    #[cfg(test)]
    pub(super) fn resolved(&self) -> &Standing {
        &self.standing
    }

    /// The standing for `device` (the one the peer has named, if any).
    /// `true` beside it when the person changed since the last call.
    pub(super) fn current(
        &mut self,
        user_ctx: &UserContext,
        device: Option<String>,
    ) -> (Standing, bool) {
        if self.device == device && self.at.elapsed() < FRESH {
            return (self.standing.clone(), false);
        }
        let next = super::control::standing_for(user_ctx, device.as_deref());
        let moved = next.person() != self.standing.person();
        *self = Self {
            device,
            standing: next,
            at: Instant::now(),
        };
        (self.standing.clone(), moved)
    }
}

/// The person whose sessions and events a peer is given
/// (`day_session::may_be_sent`): its standing's (a room consumer's is its
/// own account, `person::consumer`) — never the channel's user id, which for
/// a device on the LAN is the owner's. The owner on a channel below admin (a
/// phone still on the one it paired over) is given no one's until it
/// connects again.
pub(super) fn viewer(user_ctx: &UserContext, standing: &Standing) -> Person {
    let admin = user_ctx.permission == crate::engine::permission::PermissionMode::Admin;
    match standing.is_owner() && !admin {
        true => crate::server::person::no_one(),
        false => standing.person().clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::rtc::{ReachedBy, UserContext};

    /// A device on the LAN arrives on the owner's context; what it is given
    /// is its person's, not that context's user id. The owner's own page is
    /// given everything; a room consumer its own account's.
    #[test]
    fn a_peer_is_given_its_persons_never_the_channels() {
        let lan = UserContext {
            reached_by: ReachedBy::Lan,
            ..UserContext::owner(Some("u-owner".into()))
        };
        let given = |ctx: &UserContext, device: Option<&str>| {
            viewer(
                ctx,
                PeerStanding::new(ctx, device.map(str::to_string)).resolved(),
            )
        };
        assert!(given(&lan, None).is_no_one());
        assert!(given(&lan, Some("not-paired")).is_no_one());
        let here = UserContext {
            reached_by: ReachedBy::ThisMachine,
            ..UserContext::owner(Some("u-owner".into()))
        };
        assert!(given(&here, None).is_owner());
        let below = UserContext {
            permission: crate::engine::permission::PermissionMode::Chat,
            ..here
        };
        assert!(
            given(&below, None).is_no_one(),
            "the owner, on a channel below admin"
        );
        let room = UserContext::consumer(
            "u-room".into(),
            "browser".into(),
            crate::engine::permission::PermissionMode::Read,
            None,
            None,
        );
        assert_eq!(given(&room, None).wire(), "u-room");
    }

    /// A room consumer whose id is not an account's own is given what no one
    /// is, never what its id would name.
    #[test]
    fn a_consumer_that_is_no_one_is_given_no_ones() {
        let room = UserContext::consumer(
            crate::server::person::stamp_of("dev-1"),
            "browser".into(),
            crate::engine::permission::PermissionMode::Read,
            None,
            None,
        );
        assert!(viewer(&room, PeerStanding::new(&room, None).resolved()).is_no_one());
    }

    /// A newly named device is resolved at once, and says the person moved.
    #[test]
    fn naming_a_device_resolves_it_again() {
        let ctx = UserContext::paired();
        let mut s = PeerStanding::new(&ctx, None);
        let (_, moved) = s.current(&ctx, None);
        assert!(!moved);
        let (named, _) = s.current(&ctx, Some("not-paired".into()));
        assert_eq!(
            named.level(),
            crate::engine::permission::PermissionMode::Chat
        );
    }
}
