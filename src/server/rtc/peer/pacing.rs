//! How much of a download may be in the pipe at once.
//!
//! Every data channel of a peer shares one SCTP association: what is written
//! goes out in the order it was written, whichever channel it is on. The media
//! lane is drained after the control lane (`PeerLoop::fill_send_buffer`), but
//! that orders only what is not written yet. With no bound of its own a
//! download filled str0m's whole send buffer, 1 MiB, and on a relay that
//! carries 40 KB/s every answer then waited behind 25 seconds of song: the
//! phone's requests timed out, and it took the link for dead.
//!
//! So media is let in by time, not by size: about [`HOLD`] of what the link
//! has been seen to carry. A fast link still gets [`CEILING`].
//!
//! No crate paths in this file: `tests/rtc_link_bench.rs` includes it and
//! measures it over a slow link.

use std::time::{Duration, Instant};

/// How long the media in the pipe may take to leave it: the most an answer
/// waits behind a download.
const HOLD: Duration = Duration::from_secs(1);

/// One more chunk is let in while less than this is there, however slow the
/// link: under two chunks and there is nothing to send while an ack travels.
const FLOOR: usize = 16 * 1024;

/// Below str0m's own buffer (1 MiB), so a control frame always finds room.
const CEILING: usize = 896 * 1024;

const START: usize = 64 * 1024;

/// A look at the rate is as short as this when the bytes are moving…
const LOOK_MIN: Duration = Duration::from_millis(100);
/// …and ends here when they are not.
const LOOK_MAX: Duration = Duration::from_secs(2);

/// The media lane's bound, learnt from what the peer has acknowledged.
pub struct MediaPace {
    window: usize,
    written: u64,
    look_began: Instant,
    left_then: u64,
    /// The window held bytes back during this look, so the rate seen is the
    /// link's and not the file reader's.
    held: bool,
}

impl MediaPace {
    pub fn new(now: Instant) -> Self {
        Self {
            window: START,
            written: 0,
            look_began: now,
            left_then: 0,
            held: false,
        }
    }

    pub fn wrote(&mut self, bytes: usize) {
        self.written += bytes as u64;
    }

    /// Whether one more chunk may be written, with `buffered` media bytes
    /// written and not acknowledged yet.
    pub fn may_write(&mut self, now: Instant, buffered: usize) -> bool {
        let left = self.written.saturating_sub(buffered as u64);
        self.look(now, left);
        if buffered == 0 {
            // Nothing was waiting: whatever time passed says nothing of the link.
            self.begin_look(now, left);
        }
        let room = buffered < self.window;
        self.held |= !room;
        room
    }

    fn look(&mut self, now: Instant, left: u64) {
        let took = now.saturating_duration_since(self.look_began);
        let moved = left.saturating_sub(self.left_then);
        let enough = took >= LOOK_MIN && moved >= (self.window / 2) as u64;
        if !enough && took < LOOK_MAX {
            return;
        }
        if self.held {
            let per_hold = moved as f64 * HOLD.as_secs_f64() / took.as_secs_f64();
            self.window = (per_hold as usize).clamp(FLOOR, CEILING);
        }
        self.begin_look(now, left);
    }

    fn begin_look(&mut self, now: Instant, left: u64) {
        self.look_began = now;
        self.left_then = left;
        self.held = false;
    }
}
