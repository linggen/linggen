//! Virtual-time WebRTC link bench — measures data-channel throughput through
//! str0m + sctp-proto under controlled RTT and loss, entirely in-process.
//!
//! Why this exists: the first real off-LAN sync crawled at ~70 KB/s even
//! after the send buffer was kept full, which points at SCTP congestion
//! behavior rather than our queueing. str0m is Sans-IO, so both peers can be
//! driven on a fake clock with a simulated link — deterministic, root-free,
//! and a 10 MB transfer at 100 ms RTT finishes in milliseconds of real time.
//!
//! Run: cargo test --test rtc_link_bench -- --ignored --nocapture

use std::collections::VecDeque;
use std::net::SocketAddr;
use std::time::{Duration, Instant};

use str0m::channel::ChannelId;
use str0m::net::{Protocol, Receive};
use str0m::{Candidate, Event, IceConnectionState, Input, Output, Rtc, RtcConfig};

#[path = "../src/server/rtc/peer/pacing.rs"]
mod pacing;
use pacing::MediaPace;

const CHUNK: usize = 16 * 1024; // production DOWNLOAD_CHUNK
const TRANSFER: usize = 5 * 1024 * 1024;

/// One direction of the link: packets in flight, delivered when due.
struct Pipe {
    queue: VecDeque<(Instant, Vec<u8>)>,
    latency: Duration,
    loss_permille: u32,
    rng: u64,
    dropped: usize,
    carried: usize,
    /// Bytes a second the link carries, and how many may wait to go (what a
    /// relay or a phone's network queues); none: as fast as it is given.
    narrow: Option<(usize, usize)>,
    /// When the last packet waiting will have gone.
    free_at: Option<Instant>,
}

impl Pipe {
    fn new(latency: Duration, loss_permille: u32) -> Self {
        Pipe {
            queue: VecDeque::new(),
            latency,
            loss_permille,
            rng: 0x2545_F491_4F6C_DD1D,
            dropped: 0,
            carried: 0,
            narrow: None,
            free_at: None,
        }
    }

    fn narrow(latency: Duration, rate: usize, waiting: usize) -> Self {
        Pipe {
            narrow: Some((rate, waiting)),
            ..Pipe::new(latency, 0)
        }
    }

    /// Deterministic xorshift — the whole bench replays identically.
    fn roll(&mut self) -> u32 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 7;
        self.rng ^= self.rng << 17;
        (self.rng % 1000) as u32
    }

    fn send(&mut self, now: Instant, payload: Vec<u8>) {
        if self.roll() < self.loss_permille {
            self.dropped += 1;
            return;
        }
        let mut gone = now;
        if let Some((rate, waiting)) = self.narrow {
            let from = self.free_at.map_or(now, |t| t.max(now));
            if (from - now).as_secs_f64() * rate as f64 > waiting as f64 {
                self.dropped += 1;
                return;
            }
            gone = from + Duration::from_secs_f64(payload.len() as f64 / rate as f64);
            self.free_at = Some(gone);
        }
        self.carried += 1;
        self.queue.push_back((gone + self.latency, payload));
    }

    fn next_due(&self) -> Option<Instant> {
        self.queue.front().map(|(t, _)| *t)
    }

    fn take_due(&mut self, now: Instant) -> Option<Vec<u8>> {
        if self.queue.front().is_some_and(|(t, _)| *t <= now) {
            return self.queue.pop_front().map(|(_, p)| p);
        }
        None
    }
}

/// Everything the bench observes while draining a peer's outputs.
#[derive(Default)]
struct Observed {
    connected: bool,
    server_channel: Option<ChannelId>,
    control_channel: Option<ChannelId>,
    /// When each control frame arrived, in order.
    answers: Vec<Instant>,
    received: usize,
    first_byte: Option<Instant>,
}

/// Poll one peer until it reports a timeout, forwarding transmits into its
/// outbound pipe. Sans-IO contract: Timeout is only returned once transmits
/// and events are exhausted, so this never spins.
fn drain(
    rtc: &mut Rtc,
    is_client: bool,
    out_pipe: &mut Pipe,
    now: Instant,
    obs: &mut Observed,
) -> Instant {
    loop {
        match rtc.poll_output().unwrap() {
            Output::Timeout(t) => return t,
            Output::Transmit(t) => out_pipe.send(now, t.contents.to_vec()),
            Output::Event(e) => match e {
                Event::IceConnectionStateChange(s) => {
                    if s == IceConnectionState::Completed {
                        obs.connected = true;
                    }
                }
                Event::ChannelOpen(id, label) if !is_client => match label.as_str() {
                    "control" => obs.control_channel = Some(id),
                    _ => obs.server_channel = Some(id),
                },
                Event::ChannelData(d) if is_client && !d.binary => obs.answers.push(now),
                Event::ChannelData(d) if is_client => {
                    obs.first_byte.get_or_insert(now);
                    obs.received += d.data.len();
                }
                _ => {}
            },
        }
    }
}

/// What one transfer came to.
struct Run {
    kbs: f64,
    dropped: usize,
    stalls: usize,
    stalled: f64,
    /// How long each answer written during it took to arrive.
    waits: Vec<Duration>,
}

fn drive(rtt: Duration, loss_permille: u32, paced: bool) -> Run {
    // Which packets a lossy link drops changes the outcome twofold: the
    // middle of nine runs is what is compared.
    let mut runs: Vec<Run> = (0..if loss_permille > 0 { 9u64 } else { 1 })
        .map(|n| {
            let pipe = || Pipe {
                rng: 0x2545_F491_4F6C_DD1D ^ (n * 0x9E37_79B9),
                ..Pipe::new(rtt / 2, loss_permille)
            };
            transfer(rtt, (pipe(), pipe()), TRANSFER, paced)
        })
        .collect();
    runs.sort_by(|a, b| a.kbs.total_cmp(&b.kbs));
    runs.remove(runs.len() / 2)
}

/// `size` bytes of media down the link, an answer of 2 KB on the control
/// channel every second of it, written as `PeerLoop::fill_send_buffer` does:
/// answers first, then media while it is let in.
fn transfer(
    rtt: Duration,
    (mut a_to_b, mut b_to_a): (Pipe, Pipe),
    size: usize,
    paced: bool,
) -> Run {
    let loss_permille = a_to_b.loss_permille;
    let start = Instant::now();
    let mut now = start;

    let client_addr: SocketAddr = "1.1.1.1:1000".parse().unwrap();
    let server_addr: SocketAddr = "2.2.2.2:2000".parse().unwrap();

    // Client plays the phone (offerer). Server mirrors production's
    // relay-peer config: full ICE, host candidate only.
    let mut client = RtcConfig::new().build(now);
    let mut server = RtcConfig::new().build(now);
    client
        .add_local_candidate(Candidate::host(client_addr, "udp").unwrap())
        .unwrap();
    server
        .add_local_candidate(Candidate::host(server_addr, "udp").unwrap())
        .unwrap();

    let mut change = client.sdp_api();
    let _cid = change.add_channel("media".into());
    let _ctl = change.add_channel("control".into());
    let (offer, pending) = change.apply().unwrap();
    let answer = server.sdp_api().accept_offer(offer).unwrap();
    client.sdp_api().accept_answer(pending, answer).unwrap();

    let mut obs = Observed::default();
    let mut to_send: usize = size;
    let mut pace = MediaPace::new(now);
    let mut asked: Vec<Instant> = Vec::new();
    let mut unsent = 0usize;
    let mut stalls: usize = 0;
    let mut stalled = Duration::ZERO;

    let deadline = now + Duration::from_secs(600); // virtual watchdog

    while obs.received < size && now < deadline {
        // Outputs first — a write below may need the buffer they free.
        let t_client = drain(&mut client, true, &mut a_to_b, now, &mut obs);
        let t_server = drain(&mut server, false, &mut b_to_a, now, &mut obs);

        // The production write pattern: each wake, fill until write refuses.
        let mut wrote = false;
        if let (Some(id), Some(_)) = (obs.control_channel, obs.first_byte) {
            if asked
                .last()
                .is_none_or(|t| now - *t >= Duration::from_secs(1))
            {
                asked.push(now);
                unsent += 1;
            }
            while unsent > 0
                && server
                    .channel(id)
                    .is_some_and(|mut ch| matches!(ch.write(false, &[b'a'; 2048]), Ok(true)))
            {
                unsent -= 1;
                wrote = true;
            }
        }
        if let Some(id) = obs.server_channel {
            if let Some(mut ch) = server.channel(id) {
                while to_send > 0 && (!paced || pace.may_write(now, ch.buffered_amount())) {
                    let n = CHUNK.min(to_send);
                    match ch.write(true, &vec![0u8; n]) {
                        Ok(true) => {
                            pace.wrote(n);
                            to_send -= n;
                            wrote = true;
                        }
                        _ => break,
                    }
                }
            }
        }
        if wrote {
            // The writes queued packets — ship them at this same instant.
            let _ = drain(&mut server, false, &mut b_to_a, now, &mut obs);
        }

        // Advance virtual time to the next thing that can happen.
        let mut next = t_client.min(t_server);
        for t in [a_to_b.next_due(), b_to_a.next_due()].into_iter().flatten() {
            next = next.min(t);
        }
        let prev = now;
        now = next.max(now + Duration::from_micros(10));
        // A jump well past the RTT during the data phase is a retransmission
        // timer firing — the stall signature this bench exists to count.
        if obs.first_byte.is_some() && now - prev > rtt * 3 {
            stalls += 1;
            stalled += now - prev;
        }

        // Deliver due packets one at a time, draining the receiver between
        // deliveries — DTLS keeps a small inbound queue.
        loop {
            let mut delivered = false;
            if let Some(p) = a_to_b.take_due(now) {
                let recv = Receive {
                    proto: Protocol::Udp,
                    source: client_addr,
                    destination: server_addr,
                    contents: p.as_slice().try_into().unwrap(),
                };
                server.handle_input(Input::Receive(now, recv)).unwrap();
                let _ = drain(&mut server, false, &mut b_to_a, now, &mut obs);
                delivered = true;
            }
            if let Some(p) = b_to_a.take_due(now) {
                let recv = Receive {
                    proto: Protocol::Udp,
                    source: server_addr,
                    destination: client_addr,
                    contents: p.as_slice().try_into().unwrap(),
                };
                client.handle_input(Input::Receive(now, recv)).unwrap();
                let _ = drain(&mut client, true, &mut a_to_b, now, &mut obs);
                delivered = true;
            }
            if !delivered {
                break;
            }
        }
        client.handle_input(Input::Timeout(now)).unwrap();
        server.handle_input(Input::Timeout(now)).unwrap();
    }

    assert!(obs.connected, "ICE never completed (rtt={rtt:?})");
    assert!(
        obs.received >= size,
        "transfer incomplete: {}/{size} (rtt={rtt:?} loss={loss_permille}‰)",
        obs.received
    );

    let elapsed = now - obs.first_byte.unwrap_or(start);
    // An answer that had not arrived by the end waited at least until then.
    let arrived = obs.answers.iter().copied().chain(std::iter::repeat(now));
    Run {
        kbs: (obs.received as f64 / 1024.0) / elapsed.as_secs_f64(),
        dropped: a_to_b.dropped + b_to_a.dropped,
        stalls,
        stalled: stalled.as_secs_f64() / elapsed.as_secs_f64(),
        waits: asked
            .iter()
            .zip(arrived)
            .map(|(from, to)| to - *from)
            .collect(),
    }
}

#[test]
#[ignore = "bench — run explicitly with --ignored --nocapture"]
fn throughput_matrix() {
    println!(
        "\n{:>8} {:>7} {:>6} {:>12} {:>9} {:>9} {:>10}",
        "RTT", "loss‰", "paced", "KB/s", "dropped", "stalls", "stalled%"
    );
    for (rtt_ms, loss) in [
        (2u64, 0u32),
        (100, 0),
        (100, 10),
        (100, 30),
        (200, 10),
        (600, 0),
    ] {
        for paced in [false, true] {
            let r = drive(Duration::from_millis(rtt_ms), loss, paced);
            println!(
                "{rtt_ms:>6}ms {loss:>7} {paced:>6} {:>12.0} {:>9} {:>9} {:>9.0}%",
                r.kbs,
                r.dropped,
                r.stalls,
                r.stalled * 100.0
            );
        }
    }
}

/// A song over a relay of `rate` bytes a second that queues a megabyte, as a
/// phone's network does.
fn slow(rate: usize, paced: bool) -> Run {
    let rtt = Duration::from_millis(150);
    let up = Pipe::narrow(rtt / 2, rate, 1024 * 1024);
    let down = Pipe::narrow(rtt / 2, rate, 1024 * 1024);
    transfer(rtt, (up, down), (rate * 60).min(TRANSFER), paced)
}

#[test]
#[ignore = "bench — run explicitly with --ignored --nocapture"]
fn answers_during_a_download() {
    println!(
        "\n{:>9} {:>6} {:>8} {:>12} {:>12}",
        "link KB/s", "paced", "KB/s", "median wait", "worst wait"
    );
    for kbs in [10usize, 20, 40, 80, 200, 800] {
        for paced in [false, true] {
            let mut r = slow(kbs * 1024, paced);
            r.waits.sort();
            println!(
                "{kbs:>9} {paced:>6} {:>8.1} {:>11.1}s {:>11.1}s",
                r.kbs,
                r.waits[r.waits.len() / 2].as_secs_f64(),
                r.waits.last().unwrap().as_secs_f64()
            );
        }
    }
}

/// While a song comes down over a slow relay, what else the phone asked is
/// answered in time, and the song loses little by it.
#[test]
fn a_download_does_not_starve_the_answers() {
    for kbs in [20usize, 40, 200] {
        let r = slow(kbs * 1024, true);
        let worst = r.waits.iter().max().unwrap();
        assert!(
            *worst < Duration::from_secs(4),
            "{kbs} KB/s: an answer waited {worst:?}"
        );
        assert!(
            r.kbs > kbs as f64 * 0.8,
            "{kbs} KB/s: the song came at {:.0}",
            r.kbs
        );
    }
}
