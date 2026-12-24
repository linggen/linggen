//! WebRTC peer connection lifecycle — one per connected client.
//!
//! Each peer runs in its own tokio task with a dedicated UDP socket.
//! The task drives str0m's Sans-IO event loop: poll_output → transmit/handle events,
//! then recv from socket → handle_input.
//!
//! Data channels:
//! - "control": session lifecycle, heartbeat, RPC (request/response)
//! - "sess-{id}": per-session chat events, server→client only

use crate::util::LockExt;
use anyhow::{Context, Result};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::net::UdpSocket;

use str0m::change::SdpOffer;
use str0m::net::{Protocol, Receive};
use str0m::{Candidate, Event, IceConnectionState, Input, Output, Rtc, RtcConfig};

use crate::engine::permission::PermissionMode;
use crate::server::{routes::classes::tunnel_allows, ServerState};

mod control;
mod forward;
mod inbound;
mod inference;
mod media_channel;
mod pacing;
mod response;
mod standing;
mod stun;
use control::{handle_control_message, process_control_request_async};
use forward::{forward_event_to_channels, EventFilter};
use inbound::{Inbound, InboundReassembly};
use inference::process_inference_request;
use response::{enqueue_push, enqueue_response, DcWrite, MAX_DC_WRITE_QUEUE};

/// How long a peer may make no progress at all before we stop waiting for it.
/// Generous on purpose: any packet in either direction resets the clock, so
/// only a peer that is genuinely stuck ever reaches this.
const SPIN_LIMIT: Duration = Duration::from_secs(5);
/// A peer not heard from for this long is gone, whatever ICE believes. A live
/// one sends consent checks every few seconds; ninety is room for a stalled
/// tab or a phone changing networks.
const PEER_SILENCE_LIMIT: Duration = Duration::from_secs(90);

/// How many addresses one peer keeps as heard from: a peer has a handful, and
/// a stranger's datagrams must not grow the list.
const HEARD_MAX: usize = 64;

/// Track a run of do-nothing iterations, and report when it has gone on past
/// [SPIN_LIMIT]. Returns when the stall began, or `None` while still in grace.
fn stall_deadline(since: &mut Option<Instant>, now: Instant) -> Option<Instant> {
    let started = *since.get_or_insert(now);
    (now.duration_since(started) > SPIN_LIMIT).then_some(started)
}

/// A datagram the network could not route to one candidate address — the
/// phone's cellular or IPv6 address seen from the Mac's Wi-Fi, say. UDP is
/// lossy and ICE tries the other pairs, so it is a lost packet, never the end
/// of the peer: one unreachable candidate used to close the whole connection.
fn is_lost_datagram(e: &std::io::Error) -> bool {
    use std::io::ErrorKind::*;
    matches!(e.kind(), HostUnreachable | NetworkUnreachable | AddrNotAvailable)
}

/// What a peer does once its control channel closes: it ends. The page closed
/// it (a reload, a closed tab, a redial), every call rides it, and no client
/// reopens it on the same peer connection.
fn exit_on_control_close() -> Flow {
    tracing::info!("Control channel closed — the page left; ending its peer");
    Flow::Exit
}

/// The identity a peer claimed via `identify`, or `None` while it is anonymous
/// (the web UI, the app shell, a phone that hasn't identified yet). Records
/// written by an anonymous peer carry no `by` — unattributed beats wrong.
pub(super) type PeerActor = Arc<std::sync::Mutex<Option<crate::server::api::pair::Actor>>>;

/// The `user_info` frame: who we think this peer is, the level it stands at
/// (`person::standing_of`), this Mac's contract numbers (`rtc::contract`), and
/// what its room allows.
///
/// Built in one place because it is sent when the control channel opens, after
/// every `identify` (how a device learns its level), and again when what it
/// said has changed ([`PeerLoop::greet_again`]). Two builders would be two
/// chances to describe the same peer differently.
pub(super) fn user_info_msg(
    user_ctx: &super::UserContext,
    identified: bool,
    (standing, unvouched): (&crate::server::person::Standing, crate::server::person::Unvouched),
) -> serde_json::Value {
    // The channel's account (on the LAN, this Mac's owner) is told only to
    // the owner and to a room consumer, whose own it is; any other peer is
    // told its own person.
    let told = user_ctx.is_consumer() || standing.is_owner();
    // The channel keeps the account this Mac had when it opened; an owner is
    // told the one it has now.
    let moved = (standing.is_owner() && !user_ctx.is_consumer())
        .then(crate::account::load_account)
        .flatten()
        .filter(|account| account.user_id.as_ref().is_some_and(|id| *id != user_ctx.user_id));
    let (user_id, user_name, avatar_url) = match moved {
        Some(account) => (account.user_id.unwrap_or_default(), account.user_name, account.avatar_url),
        None if told => (user_ctx.user_id.clone(), user_ctx.user_name.clone(), user_ctx.avatar_url.clone()),
        None => (standing.person().wire(), None, None),
    };
    let mut user = serde_json::json!({
        "user_id": user_id,
        "user_type": user_ctx.user_type_for(identified),
        "user_name": user_name,
        "avatar_url": avatar_url,
        "level": standing.level(),
    });
    // Its claim is an account the relay has not vouched for yet: it may dial
    // the relay once to be vouched for (doc/webrtc-spec.md § Verifying a
    // phone). `unverified_owner` is the same for this Mac's own account, as a
    // phone of before told only that one.
    if unvouched != crate::server::person::Unvouched::No {
        user["unverified"] = true.into();
    }
    if unvouched == crate::server::person::Unvouched::OwnersClaim {
        user["unverified_owner"] = true.into();
    }
    // The apps this Mac's owner shares with it: turned on or off, a connected
    // phone is greeted again and asks anew. A room's guest is not of the
    // household, so it is told none.
    if !user_ctx.is_consumer() {
        let owner = crate::account::data::this_mac();
        let shares = crate::server::people::current().shared_with(standing.person(), &owner);
        if !shares.is_empty() {
            user["shares"] = shares.into();
        }
    }
    let mut data = if user_ctx.is_consumer() {
        let room_cfg = super::room_config::load_room_config();
        serde_json::json!({
            "user": user,
            "room": {
                "permission": user_ctx.permission,
                "room_name": user_ctx.room_name,
                "token_budget_daily": user_ctx.token_budget_daily,
                "allowed_tools": room_cfg.allowed_tools,
                "allowed_skills": room_cfg.allowed_skills,
            },
        })
    } else {
        serde_json::json!({ "user": user })
    };
    data["contract"] = super::contract::CONTRACT.into();
    data["oldest_peer"] = super::contract::OLDEST_PEER.into();
    serde_json::json!({ "kind": "user_info", "data": data })
}

/// What a peer that has named its device was last told of itself.
struct Greeted {
    person: crate::server::person::Person,
    greeting: serde_json::Value,
    /// The contract its `identify` spoke.
    contract: u32,
}

/// What a peer told `last` is owed, now that its greeting would be `now` for
/// `person`.
#[derive(Debug, PartialEq, Eq)]
enum Owed {
    Nothing,
    /// The greeting, again.
    Greeting,
    /// A phone that takes no greeting it did not ask for is let go when it is
    /// another person here than it was told: it connects again, says who it
    /// is, and is greeted as what it is now.
    Reconnect,
}

fn owed(last: &Greeted, now: &serde_json::Value, person: &crate::server::person::Person) -> Owed {
    if last.greeting == *now {
        return Owed::Nothing;
    }
    if super::contract::takes_another_greeting(last.contract) {
        return Owed::Greeting;
    }
    match last.person == *person {
        true => Owed::Nothing,
        false => Owed::Reconnect,
    }
}

/// Create a new WebRTC peer connection from a WHIP SDP offer.
///
/// Returns the SDP answer string to send back to the client.
/// Spawns a background task to run the peer connection event loop.
pub async fn create_peer(
    offer_sdp: String,
    state: Arc<ServerState>,
    reached_by: super::ReachedBy,
    device: Option<crate::server::api::pair::Actor>,
) -> Result<String> {
    // WHIP — owner with Admin permission; how it was reached is kept for
    // what the tunnel says of it (`UserContext::tunnel_mark`), and the device
    // whose token opened it from the LAN is the peer from the start.
    let user_ctx = super::UserContext {
        reached_by,
        ..super::UserContext::owner(None)
    };
    create_peer_inner(offer_sdp, state, false, user_ctx, device).await
}

/// Create a peer for a remote offer (via signaling relay).
/// Binds to 0.0.0.0 so STUN can discover the public address.
pub async fn create_remote_peer(
    offer_sdp: String,
    state: Arc<ServerState>,
    user_ctx: super::UserContext,
) -> Result<String> {
    create_peer_inner(offer_sdp, state, true, user_ctx, None).await
}

async fn create_peer_inner(
    offer_sdp: String,
    state: Arc<ServerState>,
    remote: bool,
    user_ctx: super::UserContext,
    device: Option<crate::server::api::pair::Actor>,
) -> Result<String> {
    // Parse the SDP offer (raw SDP text from WHIP POST body)
    let offer = SdpOffer::from_sdp_string(&offer_sdp).context("Failed to parse SDP offer")?;

    // Off-LAN failures are diagnosed by what the peer offered — every
    // candidate matters (family, srflx presence), not summarize_sdp's first.
    if remote {
        for line in offer_sdp.lines() {
            if let Some(c) = line.strip_prefix("a=candidate:") {
                tracing::info!("Remote offer candidate: {c}");
            }
        }
    }

    // Bind a UDP socket for this peer connection.
    // Always bind to 0.0.0.0 so WebRTC works when accessing via LAN IP.
    let socket = UdpSocket::bind("0.0.0.0:0")
        .await
        .context("Failed to bind UDP socket")?;
    let local_addr = socket.local_addr()?;
    tracing::info!("WebRTC peer UDP socket bound to {local_addr} (remote={remote})");

    // LAN peers get ICE-lite: we are passive and the browser/webview drives
    // connectivity checks. Relay-signaled peers get FULL ICE: the phone sits
    // behind a carrier NAT and we behind the home router's, so both sides
    // must actively send checks — a passive lite agent never punches its own
    // NAT and stays unreachable from outside the LAN.
    let mut rtc = if remote {
        RtcConfig::new().build(Instant::now())
    } else {
        RtcConfig::new().set_ice_lite(true).build(Instant::now())
    };

    // Advertise both the LAN IP and 127.0.0.1 as host candidates. The LAN
    // IP makes WebRTC work for browser-to-daemon over the local network;
    // 127.0.0.1 is required for in-process webviews (Tauri, etc.) where
    // the LAN-IP path passes ICE Checking but fails consent-freshness
    // ~15s later, dropping the data channel.
    let port = local_addr.port();
    let local_ip = get_local_ip().unwrap_or(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST));
    let candidate_addr = std::net::SocketAddr::new(local_ip, port);
    let mut host_ips: Vec<std::net::IpAddr> = vec![local_ip];
    let loopback = std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST);
    if !host_ips.contains(&loopback) {
        host_ips.push(loopback);
    }
    for ip in host_ips {
        let candidate = Candidate::host(std::net::SocketAddr::new(ip, port), "udp")
            .context("Failed to create host candidate")?;
        rtc.add_local_candidate(candidate)
            .context("Failed to add local candidate")?;
    }

    // A relay-signaled peer is off-LAN, where the host candidates route
    // nowhere — discover this socket's public address and advertise it too.
    // Must happen before accept_offer: the relay carries no trickle, so only
    // candidates already in the answer SDP ever reach the phone.
    if remote {
        match stun::discover_public_addr(&socket).await {
            Some(public) if public != candidate_addr => {
                let candidate = Candidate::server_reflexive(public, candidate_addr, "udp")
                    .context("Failed to create srflx candidate")?;
                rtc.add_local_candidate(candidate)
                    .context("Failed to add srflx candidate")?;
                tracing::info!("STUN: public address {public} advertised as srflx candidate");
            }
            Some(public) => {
                tracing::info!("STUN: public address {public} equals the LAN candidate — no NAT");
            }
            None => {
                tracing::warn!("STUN discovery failed — remote peer sees LAN candidates only");
            }
        }
    }

    // Accept the offer and generate answer
    let answer = rtc
        .sdp_api()
        .accept_offer(offer)
        .context("Failed to accept SDP offer")?;

    let answer_sdp = answer.to_sdp_string();
    // SDPs are 20+ lines of boilerplate that aren't useful at DEBUG. Log the
    // interesting bits (bundle/ICE ufrag/candidate) inline; keep the full
    // string at TRACE for when someone is actually debugging SDP negotiation.
    let sdp_summary = summarize_sdp(&answer_sdp);
    tracing::debug!("SDP answer: {sdp_summary}");
    tracing::trace!("SDP answer full:\n{answer_sdp}");

    // Spawn the peer event loop. Track peer lifetime in active_peer_count
    // so the idle-shutdown watcher knows when no clients remain.
    let events_rx = state.events_tx.listen();
    // Unique id for the Yinyue presenter registry (FCFS singleton lock).
    let peer_id = state.mint_peer_id();
    state
        .active_peer_count
        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let counter = state.active_peer_count.clone();
    let cleanup_state = state.clone();
    // Who this peer turns out to be, once `identify` lands. Owned out here so
    // the teardown below still knows which device just went away — a departure
    // is a transition, and transitions belong in the activity log.
    if let Some(a) = &device {
        let whose = crate::server::person::standing_of(&a.device).person().data_account();
        crate::perception::devices::arrived(&a.device, peer_id, whose.as_ref());
    }
    let peer_actor: PeerActor = Arc::new(std::sync::Mutex::new(device));
    let departing = peer_actor.clone();
    // Every line a peer logs names it: str0m's ICE lines and ours alike, so
    // concurrent peers (a reload's old and new) can be told apart.
    let span = tracing::info_span!("peer", id = peer_id, port);
    let task = async move {
        if let Err(e) = run_peer(
            rtc,
            socket,
            candidate_addr,
            state,
            events_rx,
            user_ctx,
            peer_id,
            peer_actor,
        )
        .await
        {
            tracing::warn!("WebRTC peer exited: {e:#}");
        }
        if let Some(actor) = departing.lock().unwrap_or_else(|e| e.into_inner()).clone() {
            let whose = crate::server::person::standing_of(&actor.device).person().data_account();
            crate::perception::devices::left(&actor.device, peer_id, whose.as_ref());
        }
        counter.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
        // Release the Yinyue presenter lock on disconnect (no-op if this peer
        // never subscribed); if it held the lock, the next subscriber is promoted.
        cleanup_state.yinyue_release(peer_id);
    };
    tokio::spawn(tracing::Instrument::instrument(task, span));

    Ok(answer_sdp)
}

/// Bulk chunks wait in their own lane so a 10 MB file can never queue
/// ahead of heartbeats and RPC responses — control frames stay
/// interactive while media drains at whatever the path allows. Bounded
/// so spawn_get's channel stays the real backpressure.
const MEDIA_BACKLOG_MAX: usize = 128;

type CtrlResp = (Option<String>, str0m::channel::ChannelId, serde_json::Value);

/// The data channels a peer sends requests on (`PeerLoop::incoming_of`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Incoming {
    Control,
    Media,
    Inference,
}

/// Whether the event loop goes on after a step.
enum Flow {
    Continue,
    Exit,
}

/// Everything one peer's event loop keeps between iterations, except the
/// socket and the receivers the loop waits on.
struct PeerLoop {
    rtc: Rtc,
    state: Arc<ServerState>,
    user_ctx: super::UserContext,
    peer_id: u64,
    /// Who this peer says it is, once `identify` lands. Shared because the
    /// control channel (which sets it), the media channel (which stamps it onto
    /// uploads) and the teardown that records the departure all need it.
    peer_actor: PeerActor,
    control_channel_id: Option<str0m::channel::ChannelId>,
    /// Bulk bytes live on their own channel so a photo can't stall chat, and
    /// so they never pass through the control channel's text envelope.
    media_channel_id: Option<str0m::channel::ChannelId>,
    media_transfer: Option<media_channel::MediaTransfer>,
    /// The download asked for last, for a `get_stop` of it.
    media_get: Option<media_channel::MediaGet>,
    /// Download chunks are produced off-loop and queued here; bounded so a slow
    /// peer applies backpressure to the reader instead of growing memory.
    media_out_tx: tokio::sync::mpsc::Sender<DcWrite>,
    /// See [MEDIA_BACKLOG_MAX].
    media_backlog: VecDeque<DcWrite>,
    /// How much media may be in the pipe, so that an answer never waits
    /// long behind it.
    media_pace: pacing::MediaPace,
    /// The pace let no more in; asked again when the peer is next heard.
    media_held: bool,
    inference_channel_id: Option<str0m::channel::ChannelId>,
    /// Per-peer token counter — synced with persistent store for consumers.
    tokens_used: Arc<std::sync::atomic::AtomicI64>,
    session_channels: HashMap<String, str0m::channel::ChannelId>,
    channel_sessions: HashMap<str0m::channel::ChannelId, String>,
    /// Reassembly for control messages the client had to split — a chat with
    /// an image does not fit in one SCTP message. Per-peer, dropped with it.
    inbound: InboundReassembly,
    /// Buffer events for sessions whose data channels aren't open yet.
    /// When a session channel opens, flush the buffer.
    /// Entries expire after 60s to prevent unbounded growth from dead sessions.
    pending_events: HashMap<String, (Instant, Vec<String>)>,
    /// Reuse a single HTTP client for all proxy requests (connection pooling).
    http_client: reqwest::Client,
    /// Channel for async control request responses — avoids blocking str0m's event loop.
    ctrl_resp_tx: tokio::sync::mpsc::Sender<CtrlResp>,
    /// Queue of pending data channel writes — drained as fast as SCTP buffer
    /// allows. Each entry carries its own text/binary flag: control and session
    /// frames are JSON, media downloads are raw bytes.
    pending_dc_writes: VecDeque<DcWrite>,
    dc_write_paused: bool,
    /// Track when ICE entered Disconnected state for timeout-based cleanup.
    disconnected_since: Option<Instant>,
    /// When the peer was last heard from at all. A live browser peer is never
    /// quiet: ICE consent checks alone arrive every few seconds. A peer whose
    /// page was reloaded can stay `Connected` for ever in str0m's eyes — it never
    /// reports `Disconnected`, so the timer above never starts — and on
    /// 2026-09-21 six of sixteen such peers were still running an hour later,
    /// one of them holding Yinyue's presenter lock away from every live page.
    last_heard: Instant,
    /// When the answer went out — how long the control channel took to open
    /// is logged against it (a page's connect time, as the engine sees it).
    born: Instant,
    /// When this peer's first request came in; how long a request waits for
    /// the peer to name its device is counted from here (`IDENTIFY_GRACE`).
    first_request: Option<Instant>,
    /// The one rule's recent answers for the sessions this peer is sent
    /// events of (`forward::EventFilter::may_be_sent`).
    entered_sessions: HashMap<String, (bool, Instant)>,
    /// The standing this peer is judged by (`standing::PeerStanding`).
    standing: standing::PeerStanding,
    /// What this peer was last told of itself, once it named its device
    /// ([`PeerLoop::greet`]).
    greeted: Option<Greeted>,
    // -- Page state push (replaces HTTP polling storm) --
    view_ctx: super::page_state::ViewContext,
    dirty_flags: u64,
    /// How many events meant for this peer were lost (the relay lagged, or its
    /// write queue was full). Told once there is room: see `tell_if_behind`.
    behind: u64,
    force_page_state: bool,
    last_page_state_at: Instant,
}

/// Run the str0m event loop for a single peer connection.
///
/// This bridges:
/// - Inbound data channel messages → server actions (chat, plan, etc.)
/// - Server events (events_tx) → outbound data channel messages
///
/// Each turn: fill the send buffer, poll str0m (transmit / handle one event),
/// check the exit conditions, push forced page state, then either spin on an
/// elapsed timeout or wait for the socket, a server event, a control reply,
/// the page-state tick or the timeout.
#[allow(clippy::too_many_arguments)]
async fn run_peer(
    rtc: Rtc,
    socket: UdpSocket,
    local_candidate_addr: std::net::SocketAddr,
    state: Arc<ServerState>,
    mut events_rx: tokio::sync::broadcast::Receiver<crate::server::ServerEvent>,
    user_ctx: super::UserContext,
    peer_id: u64,
    peer_actor: PeerActor,
) -> Result<()> {
    let mut buf = vec![0u8; 65536];
    let (media_out_tx, mut media_out_rx) = tokio::sync::mpsc::channel::<DcWrite>(64);
    let (ctrl_resp_tx, mut ctrl_resp_rx) = tokio::sync::mpsc::channel::<CtrlResp>(32);
    let mut p = PeerLoop::new(
        rtc,
        state,
        user_ctx,
        peer_id,
        peer_actor,
        media_out_tx,
        ctrl_resp_tx,
    )
    .await;
    let mut page_state_interval = tokio::time::interval(Duration::from_secs(2));
    page_state_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

    // When the loop last had something to do. A peer that keeps asking for a
    // timeout already in the past, while neither sending nor receiving, is not
    // waiting for anything — it is stuck. See [SPIN_LIMIT].
    let mut stalled_since: Option<Instant> = None;
    // Addresses this socket has had a datagram from.
    let mut heard: HashSet<std::net::SocketAddr> = HashSet::new();

    loop {
        p.fill_send_buffer(&mut media_out_rx);

        // Poll str0m for output
        let timeout = match p.rtc.poll_output()? {
            Output::Timeout(t) => t,

            Output::Transmit(t) => {
                // ICE's own checks reach here before the phone's do. One sent
                // too early would shut the phone out (`local_network`); held
                // back, ICE repeats it, and the phone's check opens the way.
                if !heard.contains(&t.destination)
                    && crate::server::local_network::must_hear_first(t.destination.ip())
                {
                    tracing::debug!("datagram to {} held: not heard from yet, local network blocked", t.destination);
                    p.may_write_again(); // str0m handed it over all the same
                    continue;
                }
                if let Err(e) = socket.send_to(&t.contents, t.destination).await {
                    if !is_lost_datagram(&e) {
                        return Err(e.into());
                    }
                    tracing::debug!("datagram to {} lost: {e}", t.destination);
                }
                p.may_write_again(); // buffer drained
                continue;
            }

            Output::Event(event) => {
                if let Flow::Exit = p.on_event(event).await {
                    return Ok(());
                }
                continue;
            }
        };

        if let Flow::Exit = p.check_liveness().await {
            return Ok(());
        }

        // Calculate how long to wait
        let now = Instant::now();
        let wait = if timeout > now {
            timeout - now
        } else {
            Duration::ZERO
        };

        // Immediate page state push on view context change (don't wait for 2s tick)
        p.push_forced_page_state();

        // Keep spinning without blocking if: timeout elapsed OR we have writes ready to send.
        // But do NOT spin when paused — we need to enter select! to receive UDP (SCTP ACKs).
        // Both write lanes count. The media backlog was left out when it was
        // added, so once spawn_get had drained its channel into the backlog
        // nothing on the producer side woke the loop any more: the tail of a
        // transfer paced on unrelated wakes instead of filling until the
        // buffer refused.
        let draining =
            !p.dc_write_paused && (!p.pending_dc_writes.is_empty() || (!p.media_held && !p.media_backlog.is_empty()));
        if wait.is_zero() || draining {
            if draining {
                // Emptying the write queue is progress, however long it takes.
                stalled_since = None;
            } else if let Some(since) = stall_deadline(&mut stalled_since, now) {
                // Nothing to send, nothing received, and str0m wants a timeout
                // that has already passed — so this branch runs again
                // immediately, forever. That is what a failed DTLS handshake
                // looks like from here: `handle_timeout` keeps erroring
                // non-fatally, `?` never fires, and the peer never dies.
                //
                // It cost a live daemon on 2026-07-27: one such peer pinned a
                // runtime worker at 100% and, because this branch never awaits,
                // starved the whole runtime — /api/health stopped answering and
                // every memory call through /mcp hung. Hence both guards: give
                // up on a peer that has made no progress at all for
                // SPIN_LIMIT, and yield below so a spin can never again starve
                // the tasks that have real work.
                tracing::warn!(
                    "WebRTC peer made no progress for {:?} (alive={}) — tearing it down",
                    now.duration_since(since),
                    p.rtc.is_alive()
                );
                media_channel::abandon(&mut p.media_transfer).await;
                return Ok(());
            }
            p.rtc.handle_input(Input::Timeout(Instant::now()))?;
            tokio::task::yield_now().await;
            continue;
        }
        stalled_since = None;

        // Wait for either: UDP packet, server event, or timeout
        tokio::select! {
            // Media download chunks, produced off-loop by spawn_get. Guarded:
            // while the SCTP buffer is full this arm is always ready and would
            // starve the socket read below — no ACKs, no drain, no progress.
            // Leaving the chunks in the bounded channel backpressures the
            // producer instead, which is what we want anyway.
            Some(write) = media_out_rx.recv(),
                if p.media_backlog.len() < MEDIA_BACKLOG_MAX => {
                p.media_backlog.push_back(write);
            }

            result = socket.recv_from(&mut buf) => {
                match result {
                    Ok((n, source)) => {
                        if heard.len() < HEARD_MAX {
                            heard.insert(source);
                        }
                        p.on_udp(&buf[..n], source, local_candidate_addr)?;
                    }
                    Err(e) => {
                        tracing::warn!("UDP recv error: {e}");
                    }
                }
            }

            // Forward server events to the appropriate session data channel
            result = events_rx.recv() => {
                match result {
                    Ok(crate::server::ServerEvent::RoomDisabled) if p.user_ctx.is_consumer() => {
                        tracing::info!("Room disabled by owner — disconnecting consumer peer");
                        media_channel::abandon(&mut p.media_transfer).await;
                        return Ok(());
                    }
                    Ok(event) => p.forward_server_event(&event),
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                        tracing::warn!("WebRTC event relay lagged — dropped {n} events");
                        p.behind += n;
                    }
                    Err(_) => {}
                }
            }

            // Receive async control request responses and send on data channel
            Some((rid, cid, result)) = ctrl_resp_rx.recv() => {
                // The channel keeps its order: a phone hears that it is
                // another person here before any answer given it as that one.
                if let Flow::Exit = p.greet_again() {
                    media_channel::abandon(&mut p.media_transfer).await;
                    return Ok(());
                }
                match rid {
                    Some(rid) => enqueue_response(&mut p.pending_dc_writes, cid, &rid, result),
                    None => {
                        // Unsolicited push (e.g. page_state) — chunk if large so
                        // an oversized frame can't reset the data channel.
                        enqueue_push(&mut p.pending_dc_writes, cid, result);
                    }
                }
            }

            // Page state heartbeat — push aggregated state every 2s when dirty
            _ = page_state_interval.tick() => {
                if let Flow::Exit = p.greet_again() {
                    media_channel::abandon(&mut p.media_transfer).await;
                    return Ok(());
                }
                p.tell_if_behind();
                p.push_page_state_heartbeat();
            }

            _ = tokio::time::sleep(wait) => {
                p.rtc.handle_input(Input::Timeout(Instant::now()))?;
            }
        }
    }
}

/// Where a peer's media upload lands, when it may start one: its account's
/// own Photos backup (`Person::store`), for a fully paired peer under the
/// owner's ceiling standing at edit whose person carries an account. `None`:
/// it may not.
fn put_place(
    user_ctx: &super::UserContext,
    standing: &crate::server::person::Standing,
) -> Option<crate::account::data::StoreRoot> {
    if user_ctx.pairing_only()
        || user_ctx.permission != PermissionMode::Admin
        || standing.level() < crate::engine::permission::PermissionMode::Edit
    {
        return None;
    }
    standing.person().store(crate::account::data::Store::Media).ok()
}

impl PeerLoop {
    /// The standing this peer is judged by now; when its person changed,
    /// what the rule answered for the last one is forgotten.
    fn standing(&mut self) -> crate::server::person::Standing {
        let device = self.peer_actor.lock_ok().as_ref().map(|a| a.device.clone());
        let (now, moved) = self.standing.current(&self.user_ctx, device);
        if moved {
            self.entered_sessions.clear();
        }
        now
    }

    async fn new(
        rtc: Rtc,
        state: Arc<ServerState>,
        user_ctx: super::UserContext,
        peer_id: u64,
        peer_actor: PeerActor,
        media_out_tx: tokio::sync::mpsc::Sender<DcWrite>,
        ctrl_resp_tx: tokio::sync::mpsc::Sender<CtrlResp>,
    ) -> Self {
        let tokens_used = Arc::new(std::sync::atomic::AtomicI64::new(0));
        // Load existing usage from persistent store for this consumer
        if user_ctx.is_consumer() {
            let store = state.token_usage.lock().await;
            let (consumer_used, _) = store.get_usage(&user_ctx.user_id);
            tokens_used.store(consumer_used, std::sync::atomic::Ordering::Relaxed);
        }
        let device = peer_actor.lock_ok().as_ref().map(|a| a.device.clone());
        let standing = standing::PeerStanding::new(&user_ctx, device);
        Self {
            rtc,
            state,
            user_ctx,
            peer_id,
            peer_actor,
            control_channel_id: None,
            media_channel_id: None,
            media_transfer: None,
            media_get: None,
            media_out_tx,
            media_backlog: VecDeque::new(),
            media_pace: pacing::MediaPace::new(Instant::now()),
            media_held: false,
            inference_channel_id: None,
            tokens_used,
            session_channels: HashMap::new(),
            channel_sessions: HashMap::new(),
            inbound: InboundReassembly::default(),
            pending_events: HashMap::new(),
            http_client: reqwest::Client::new(),
            ctrl_resp_tx,
            pending_dc_writes: VecDeque::new(),
            dc_write_paused: false,
            disconnected_since: None,
            last_heard: Instant::now(),
            born: Instant::now(),
            first_request: None,
            entered_sessions: HashMap::new(),
            standing,
            greeted: None,
            view_ctx: super::page_state::ViewContext::default(),
            dirty_flags: 0,
            behind: 0,
            force_page_state: false,
            last_page_state_at: Instant::now(),
        }
    }

    /// The greeting as this peer stands now, resolved anew, and its person.
    fn greeting(&self) -> (serde_json::Value, crate::server::person::Person) {
        use crate::server::person::{unvouched_claim, Unvouched};
        let device = self.peer_actor.lock_ok().as_ref().map(|a| a.device.clone());
        let standing = control::standing_for(&self.user_ctx, device.as_deref());
        let unvouched = device.as_deref().map_or(Unvouched::No, unvouched_claim);
        let msg = user_info_msg(&self.user_ctx, device.is_some(), (&standing, unvouched));
        (msg, standing.person().clone())
    }

    /// Answer `identify` on `channel`, spoken at `contract`, with the
    /// greeting, and keep what it said.
    fn greet(&mut self, channel: str0m::channel::ChannelId, contract: u32) {
        let (greeting, person) = self.greeting();
        self.pending_dc_writes
            .push_back(DcWrite::text(channel, greeting.to_string()));
        let named = self.peer_actor.lock_ok().is_some();
        self.greeted = named.then_some(Greeted {
            person,
            greeting,
            contract,
        });
    }

    /// Tell a paired device again when what it was told of itself is no
    /// longer so: this Mac signed in to another account or out, or its owner
    /// changed what the person is given. Asked every 2 s, and before each
    /// answer goes out.
    fn greet_again(&mut self) -> Flow {
        let (Some(last), Some(channel)) = (&self.greeted, self.control_channel_id) else {
            return Flow::Continue;
        };
        let contract = last.contract;
        let (greeting, person) = self.greeting();
        match owed(last, &greeting, &person) {
            Owed::Nothing => Flow::Continue,
            Owed::Reconnect => {
                tracing::info!("this Mac's account changed — the phone connects again to be greeted");
                Flow::Exit
            }
            Owed::Greeting => {
                let mut again = greeting.clone();
                again["data"]["again"] = true.into();
                self.pending_dc_writes
                    .push_back(DcWrite::text(channel, again.to_string()));
                self.greeted = Some(Greeted {
                    person,
                    greeting,
                    contract,
                });
                Flow::Continue
            }
        }
    }

    /// Queue a text frame, unless the write queue is already full.
    fn queue_text(&mut self, channel: str0m::channel::ChannelId, text: String) {
        if self.pending_dc_writes.len() < MAX_DC_WRITE_QUEUE {
            self.pending_dc_writes
                .push_back(DcWrite::text(channel, text));
        }
    }

    /// Fill the SCTP send buffer each cycle instead of one chunk per wake.
    /// One-write-per-SACK pacing capped relay transfers near 80 KB/s while
    /// str0m happily buffers 1 MiB (MAX_BUFFERED_ACROSS_STREAMS); write()
    /// itself is the gate — it refuses at that cap, and sctp-proto accepts
    /// any message under max_send_message_size in full, so the write()
    /// assert behind the old "multi-drain crashes SCTP" revert cannot fire
    /// on this stack. Control frames always go first: a bulk download must
    /// never wedge heartbeats or RPC behind megabytes of song bytes — and
    /// what is written is past ordering, so media also has a bound of its own
    /// (`pacing`). The per-cycle caps keep the socket reads below from starving.
    fn fill_send_buffer(&mut self, media_out_rx: &mut tokio::sync::mpsc::Receiver<DcWrite>) {
        if !self.dc_write_paused {
            self.drain_lane(Lane::Control);
        }
        if !self.dc_write_paused {
            while self.media_backlog.len() < MEDIA_BACKLOG_MAX {
                match media_out_rx.try_recv() {
                    Ok(w) => self.media_backlog.push_back(w),
                    Err(_) => break,
                }
            }
            self.drain_lane(Lane::Media);
        }
    }

    /// Something left the send buffer, or may have: try both lanes again.
    fn may_write_again(&mut self) {
        self.dc_write_paused = false;
        self.media_held = false;
    }

    /// Whether the pace lets the next media frame in.
    fn media_may_go(&mut self) -> bool {
        let Some(channel) = self.media_backlog.front().map(|w| w.channel) else {
            return true;
        };
        let buffered = self.rtc.channel(channel).map_or(0, |mut ch| ch.buffered_amount());
        self.media_pace.may_write(Instant::now(), buffered)
    }

    /// Write up to 32 queued frames from one lane; pause when str0m refuses.
    fn drain_lane(&mut self, lane: Lane) {
        for _ in 0..32 {
            if matches!(lane, Lane::Media) && !self.media_may_go() {
                self.media_held = true;
                break;
            }
            let queue = match lane {
                Lane::Control => &mut self.pending_dc_writes,
                Lane::Media => &mut self.media_backlog,
            };
            let Some(write) = queue.pop_front() else {
                break;
            };
            if write.is_given_up() {
                continue;
            }
            let written = self
                .rtc
                .channel(write.channel)
                .map(|mut ch| ch.write(write.binary, &write.data))
                .unwrap_or(Ok(false));
            match written {
                Ok(true) => {
                    if matches!(lane, Lane::Media) {
                        self.media_pace.wrote(write.data.len());
                    }
                }
                _ => {
                    let queue = match lane {
                        Lane::Control => &mut self.pending_dc_writes,
                        Lane::Media => &mut self.media_backlog,
                    };
                    queue.push_front(write);
                    self.dc_write_paused = true;
                    break;
                }
            }
        }
    }

    async fn on_event(&mut self, event: Event) -> Flow {
        match event {
            Event::IceConnectionStateChange(ice_state) => {
                tracing::info!("WebRTC ICE state: {ice_state:?}");
                if matches!(ice_state, IceConnectionState::Disconnected) {
                    if !self.rtc.is_alive() {
                        tracing::info!("WebRTC peer disconnected and no longer alive, exiting");
                        media_channel::abandon(&mut self.media_transfer).await;
                        return Flow::Exit;
                    }
                    // Start a disconnect timer — if still disconnected after 30s, exit.
                    self.disconnected_since = Some(Instant::now());
                } else {
                    self.disconnected_since = None;
                }
            }
            Event::ChannelOpen(id, label) => self.on_channel_open(id, &label),
            Event::ChannelData(data) => self.on_channel_data(data).await,
            Event::ChannelClose(id) => {
                if let Flow::Exit = self.on_channel_close(id) {
                    media_channel::abandon(&mut self.media_transfer).await;
                    return Flow::Exit;
                }
            }
            _ => {}
        }
        Flow::Continue
    }

    fn on_channel_open(&mut self, id: str0m::channel::ChannelId, label: &str) {
        tracing::info!("Data channel opened: {label} (id: {id:?})");
        if label == "media" {
            self.media_channel_id = Some(id);
        } else if label == "control" {
            self.control_channel_id = Some(id);
            tracing::info!(
                "Control channel open {} ms after the answer",
                self.born.elapsed().as_millis()
            );
            // Send connection metadata: user info + room info.
            // A peer that has not identified yet is greeted as
            // what the channel knows; `identify` answers with a
            // second one of these, with the device's level.
            let standing = self.standing();
            let info_msg = user_info_msg(&self.user_ctx, false, (&standing, crate::server::person::Unvouched::No));
            self.queue_text(id, info_msg.to_string());
            // Privacy warning for consumers
            if self.user_ctx.is_consumer() {
                let warning = serde_json::json!({
                    "kind": "notification",
                    "data": {
                        "type": "privacy_warning",
                        "message": "You are chatting via a proxy room. The proxy owner can see your messages.",
                        "persistent": true
                    }
                });
                self.queue_text(id, warning.to_string());
            }
        } else if label == "inference" {
            self.inference_channel_id = Some(id);
        } else if let Some(session_id) = label.strip_prefix("sess-") {
            self.open_session_channel(id, session_id);
        }
    }

    /// Open session `session_id`'s own channel, when its person may be sent
    /// the session (`day_session::may_be_sent`, asked anew: a session made a
    /// moment ago opens at once).
    fn open_session_channel(&mut self, id: str0m::channel::ChannelId, session_id: &str) {
        let now = self.standing();
        let viewer = standing::viewer(&self.user_ctx, &now);
        if crate::server::day_session::may_be_sent(session_id, &viewer) != Some(true) {
            tracing::warn!("Rejected session channel for {session_id} — not this person's");
            return;
        }
        self.session_channels.insert(session_id.to_string(), id);
        self.channel_sessions.insert(id, session_id.to_string());
        // Catch up whoever just attached. The buffer
        // below only covers the window before a channel
        // first opens — it is pruned after 60s and dies
        // with the peer — so a channel that reopens
        // late, or a fresh peer after a reconnect, would
        // otherwise keep whatever the UI last painted.
        // A scoped push re-states the truth: busy
        // sessions, runs, and the message queue.
        self.dirty_flags |= super::page_state::DIRTY_SCOPED;
        // Flush buffered events through the write queue (not directly —
        // direct writes without poll_output() cause SCTP corruption).
        if let Some((_created, buffered)) = self.pending_events.remove(session_id) {
            tracing::debug!(
                "Flushing {} buffered events for session {session_id}",
                buffered.len()
            );
            for json in buffered {
                self.queue_text(id, json);
            }
        }
    }

    /// The one way a peer's message comes in. Each frame on a lane that takes
    /// requests is judged as its sender's own account
    /// (`person::judge_frame_account`) before its lane handles it; refused,
    /// nothing of it runs. A media chunk is the bytes of an upload its
    /// `put_begin` began, judged there.
    async fn on_channel_data(&mut self, data: str0m::channel::ChannelData) {
        let Some(lane) = self.incoming_of(data.id) else {
            // `sess-` channels are server→client only: the web
            // UI and the phone send nothing on them.
            return;
        };
        if lane == Incoming::Media && data.binary {
            self.on_media_bytes(data).await;
            return;
        }
        let text = String::from_utf8_lossy(&data.data).to_string();
        tracing::trace!("Data channel message on {:?}: {}bytes", data.id, text.len());
        let Some(text) = self.whole_message(lane, text) else {
            return;
        };
        let frame = serde_json::from_str(&text).unwrap_or(serde_json::Value::Null);
        // Resolved now from the device row, not the standing this peer keeps
        // for a while: an `identify` just before may have changed whose the
        // device is.
        let device = self.peer_actor.lock_ok().as_ref().map(|a| a.device.clone());
        let user_ctx = &self.user_ctx;
        let standing = || control::standing_for(user_ctx, device.as_deref());
        if let Err(why) = crate::server::person::judge_frame_account(&frame, standing) {
            self.refuse_frame(data.id, lane, &frame, why).await;
            return;
        }
        match lane {
            Incoming::Control => self.on_control_data(data.id, text),
            Incoming::Media => self.on_media_data(data.id, &text).await,
            Incoming::Inference => self.on_inference_data(data.id, &text),
        }
    }

    /// The lane channel `id` is, when it is one a peer sends requests on.
    fn incoming_of(&self, id: str0m::channel::ChannelId) -> Option<Incoming> {
        let id = Some(id);
        if id == self.control_channel_id {
            return Some(Incoming::Control);
        }
        if id == self.media_channel_id {
            return Some(Incoming::Media);
        }
        (id == self.inference_channel_id).then_some(Incoming::Inference)
    }

    /// The whole message `text` is part of. A control message too big for
    /// one SCTP message arrives gzipped and split; hold the pieces until the
    /// tail, then handle the whole thing as if it had come in one go.
    /// Anything else falls straight through untouched.
    fn whole_message(&mut self, lane: Incoming, text: String) -> Option<String> {
        if lane != Incoming::Control {
            return Some(text);
        }
        // Not valid JSON — let the normal path log it.
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) else {
            return Some(text);
        };
        match self.inbound.accept(&v) {
            Inbound::NotChunked => Some(text),
            Inbound::Buffered => None,
            Inbound::Complete(full) => {
                tracing::debug!(
                    "Reassembled inbound control message: {}KB",
                    full.len() / 1024
                );
                Some(full)
            }
            Inbound::Failed(why) => {
                tracing::warn!("Inbound transfer failed: {why}");
                None
            }
        }
    }

    /// The answer to a frame refused as another account (`why`): its
    /// request's own refusal — an `http_request` 403 `{"refused": …}` as the
    /// LAN gate answers it, a media `get_err` or `put_err` — or, for a frame
    /// that asks nothing back, `{"type":"refused","frame":…}`; each carries
    /// `refused` and the frame's `request_id` or `id`. A refused upload
    /// drops what was received of it.
    async fn refuse_frame(
        &mut self,
        channel: str0m::channel::ChannelId,
        lane: Incoming,
        frame: &serde_json::Value,
        why: crate::server::person::AccountRefused,
    ) {
        use serde_json::json;
        let kind = frame.get("type").and_then(serde_json::Value::as_str);
        let word = why.word();
        let mut reply = match (lane, kind) {
            (Incoming::Media, Some("get")) => json!({"type": "get_err", "error": word}),
            (Incoming::Media, Some("put_begin" | "put_end")) => {
                media_channel::abandon(&mut self.media_transfer).await;
                json!({"type": "put_err", "error": word})
            }
            (Incoming::Control, Some("http_request")) => {
                control::refused_reply(&crate::server::person::Refused::Account(why))
            }
            _ if frame.get("request_id").is_some() => json!({}),
            _ => json!({"type": "refused", "frame": kind}),
        };
        reply["refused"] = json!(word);
        for key in ["request_id", "id"] {
            if let Some(id) = frame.get(key) {
                reply[key] = id.clone();
            }
        }
        self.queue_text(channel, reply.to_string());
    }

    async fn on_media_bytes(&mut self, data: str0m::channel::ChannelData) {
        if let Some(msg) = media_channel::handle_binary(&data.data, &mut self.media_transfer).await
        {
            self.queue_text(data.id, msg);
        }
    }

    async fn on_media_data(&mut self, channel: str0m::channel::ChannelId, text: &str) {
        // Uploads write into the peer's account's own Photos backup, so
        // only fully paired devices standing at edit that carry an account
        // start one (`put_place`); gets follow the control channel's
        // endpoint rules.
        if media_channel::MediaGet::stop(&self.media_get, text) {
            return;
        }
        let standing = self.standing();
        let put_place = put_place(&self.user_ctx, &standing);
        // A get is judged as the same GET on the control channel
        // (`control::media_get`).
        let ctx = self.user_ctx.clone();
        let device = self.peer_actor.lock_ok().as_ref().map(|a| a.device.clone());
        let asked_by = (self.user_ctx.tunnel_mark(), device.clone());
        let may_get = move |url: &str| control::media_get(&ctx, device.as_deref(), url);
        if let Some(begun) = media_channel::spawn_get(
            text,
            self.state.port,
            channel,
            self.media_out_tx.clone(),
            asked_by,
            may_get,
        ) {
            self.media_get = begun;
            return;
        }
        // Copy the actor out before awaiting — the
        // guard is not Send and would poison the task.
        let who = self.peer_actor.lock_ok().clone();
        if let Some(msg) =
            media_channel::handle_text(text, &mut self.media_transfer, who, put_place).await
        {
            self.queue_text(channel, msg);
        }
    }

    fn on_control_data(&mut self, channel: str0m::channel::ChannelId, text: String) {
        let mut greet = None;
        let req = handle_control_message(
            &mut self.rtc,
            channel,
            &text,
            &self.state,
            &mut self.session_channels,
            &mut self.channel_sessions,
            &mut self.view_ctx,
            &mut self.force_page_state,
            &mut greet,
            &self.user_ctx,
            &self.peer_actor,
            self.peer_id,
        );
        if let Some(contract) = greet {
            self.greet(channel, contract);
        }
        let Some(req) = req else {
            return;
        };
        if !self.may_make_request(channel, &req) {
            return;
        }

        // Spawn async processing to avoid blocking str0m's event loop.
        let tx = self.ctrl_resp_tx.clone();
        let st = self.state.clone();
        let client = self.http_client.clone();
        let rid = req.request_id.clone();
        let cid = req.channel_id;
        let ctx_clone = self.user_ctx.clone();
        let who = self.peer_actor.clone();
        let first = *self.first_request.get_or_insert_with(Instant::now);
        let tok = self.tokens_used.clone();

        if req.msg_type == "inference" || req.msg_type == "list_models" {
            // Inference/model-list: may stream multiple responses
            let standing = self.standing();
            tokio::spawn(async move {
                process_inference_request(&req, &st, (&ctx_clone, &standing), &tok, &tx, cid).await;
            });
        } else {
            tokio::spawn(async move {
                let result = process_control_request_async(
                    &req, &st, &client, &ctx_clone, &who, first, &tok,
                )
                .await;
                let _ = tx.send((rid, cid, result)).await;
            });
        }
    }

    /// Enforce consumer permissions: browser consumers can only chat
    /// and load static assets. All dynamic data (sessions, models,
    /// skills) is pushed via page_state — no HTTP needed. A refused
    /// `http_request` is answered 403 here.
    fn may_make_request(
        &mut self,
        channel: str0m::channel::ChannelId,
        req: &ControlRequest,
    ) -> bool {
        if req.msg_type != "http_request" {
            return true;
        }
        let url = req.body.get("url").and_then(|v| v.as_str()).unwrap_or("");
        let method = req
            .body
            .get("method")
            .and_then(|v| v.as_str())
            .unwrap_or("GET");
        // A phone mid-pairing reached us on the QR
        // alone, and this tunnel re-issues to
        // loopback, which the LAN gate trusts
        // completely — a channel is by itself full
        // access to this machine. It has proved
        // only that somebody stood at this screen,
        // so it gets the one call that turns a scan
        // into a device token and nothing else.
        let allowed = if self.user_ctx.pairing_only() {
            url == "/api/pair/qr-confirm"
        } else {
            tunnel_allows(self.user_ctx.permission, method, url)
        };
        if !allowed {
            if let Some(rid) = &req.request_id {
                let err = serde_json::json!({
                    "request_id": rid,
                    "data": { "status": 403, "body": "{\"error\":\"Not allowed\"}" }
                });
                self.queue_text(channel, err.to_string());
            }
        }
        allowed
    }

    /// Inference channel: proxy client sends list_models / inference / room_chat
    fn on_inference_data(&mut self, channel: str0m::channel::ChannelId, text: &str) {
        let Ok(msg) = serde_json::from_str::<serde_json::Value>(text) else {
            return;
        };
        let msg_type = msg
            .get("type")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let request_id = msg
            .get("request_id")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        if msg_type == "inference" || msg_type == "list_models" {
            let req = ControlRequest {
                request_id,
                channel_id: channel,
                msg_type,
                body: msg,
            };
            let tx = self.ctrl_resp_tx.clone();
            let st = self.state.clone();
            let ctx_clone = self.user_ctx.clone();
            let tok = self.tokens_used.clone();
            let cid = channel;
            let standing = self.standing();
            tokio::spawn(async move {
                process_inference_request(&req, &st, (&ctx_clone, &standing), &tok, &tx, cid).await;
            });
        } else if msg_type == "room_chat" {
            // A room's chat is its consumers' and the owner's: no other peer
            // speaks into it.
            if self.user_ctx.is_consumer() || self.standing().is_owner() {
                self.on_room_chat(&msg);
            }
        } else {
            tracing::warn!("Unknown inference channel message type: {msg_type}");
        }
    }

    /// Room chat from proxy consumer — broadcast to all local peers
    fn on_room_chat(&self, msg: &serde_json::Value) {
        let chat_text = msg
            .get("text")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        if chat_text.is_empty() || chat_text.len() > 2000 {
            return;
        }
        let sender_name = msg
            .get("sender_name")
            .and_then(|v| v.as_str())
            .or(self.user_ctx.user_name.as_deref())
            .unwrap_or(&self.user_ctx.user_id)
            .chars()
            .take(64)
            .collect();
        let avatar_url = msg
            .get("avatar_url")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
            .or_else(|| self.user_ctx.avatar_url.clone());
        tracing::info!(
            "[room_chat] inbound on inference channel from user_id={} text_len={}",
            self.user_ctx.user_id,
            chat_text.len()
        );
        let _ = self
            .state
            .events_tx
            .send(crate::server::ServerEvent::RoomChat {
                sender_id: self.user_ctx.user_id.clone(),
                sender_name,
                avatar_url,
                text: chat_text,
            });
    }

    fn on_channel_close(&mut self, id: str0m::channel::ChannelId) -> Flow {
        if let Some(session_id) = self.channel_sessions.remove(&id) {
            self.session_channels.remove(&session_id);
            tracing::info!("Session channel closed: {session_id}");
        }
        if Some(id) == self.inference_channel_id {
            self.inference_channel_id = None;
            tracing::info!("Inference channel closed");
        }
        if Some(id) == self.control_channel_id {
            self.control_channel_id = None;
            // A half-sent transfer must not outlive the
            // channel that started it.
            self.inbound.clear();
            // The page closed its peer (a reload, a closed tab): every call
            // rides this channel and nothing reopens it on the same peer, so
            // the peer is done. Waiting for ICE to time out kept each reload's
            // old peer running 30–45 s longer (2026-11-02).
            return exit_on_control_close();
        }
        Flow::Continue
    }

    /// Exit when the peer has gone silent, or stayed disconnected too long.
    async fn check_liveness(&mut self) -> Flow {
        // Silence is death, whatever ICE believes.
        if Instant::now().duration_since(self.last_heard) > PEER_SILENCE_LIMIT {
            tracing::info!("WebRTC peer silent for {:?} — exiting", PEER_SILENCE_LIMIT);
            media_channel::abandon(&mut self.media_transfer).await;
            return Flow::Exit;
        }

        // Exit if disconnected for more than 30 seconds (str0m has no Failed/Closed states).
        if let Some(since) = self.disconnected_since {
            if Instant::now().duration_since(since) > Duration::from_secs(30) {
                tracing::info!("WebRTC peer disconnected for 30s — exiting");
                media_channel::abandon(&mut self.media_transfer).await;
                return Flow::Exit;
            }
        }
        Flow::Continue
    }

    /// One inbound UDP packet into str0m.
    fn on_udp(
        &mut self,
        contents: &[u8],
        source: std::net::SocketAddr,
        local_candidate_addr: std::net::SocketAddr,
    ) -> Result<()> {
        // Pick the local candidate destination that matches the
        // packet's source. A packet from 127.0.0.1 must have been
        // sent to 127.0.0.1; one from a LAN address went to the
        // LAN candidate. Without this, str0m can't pair STUN
        // checks and consent-freshness fails ~15s after Connected.
        let destination = if source.ip().is_loopback() {
            std::net::SocketAddr::new(
                std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
                local_candidate_addr.port(),
            )
        } else {
            local_candidate_addr
        };
        let receive = Receive {
            proto: Protocol::Udp,
            source,
            destination,
            contents: contents.try_into()?,
        };
        self.rtc
            .handle_input(Input::Receive(Instant::now(), receive))?;
        self.last_heard = Instant::now();
        // An inbound packet may carry SCTP acks, which is what
        // frees send-buffer space — retry any paused write.
        self.may_write_again();
        Ok(())
    }

    fn forward_server_event(&mut self, event: &crate::server::ServerEvent) {
        if !self.view_ctx.wants_pushes() {
            return;
        }
        if self.pending_dc_writes.len() >= MAX_DC_WRITE_QUEUE {
            self.behind += 1; // what follows is dropped at the queue
        }
        let now = self.standing();
        let viewer = standing::viewer(&self.user_ctx, &now);
        let mut filter = EventFilter {
            viewer: &viewer,
            person: now.person(),
            view: self.view_ctx.view.as_deref(),
            pinned_session_id: if self.view_ctx.view.as_deref() == Some("embed") {
                self.view_ctx.session_id.as_deref()
            } else {
                None
            },
            peer_id: self.peer_id,
            entered: &mut self.entered_sessions,
        };
        forward_event_to_channels(
            event,
            &self.session_channels,
            self.control_channel_id,
            self.inference_channel_id,
            &mut self.pending_events,
            &mut self.pending_dc_writes,
            &self.state,
            &mut self.dirty_flags,
            &mut filter,
        );
    }

    /// A peer that lost events loads its chat again: the lost ones are not
    /// kept, the saved chat has what they said. Told when its queue has
    /// drained to half, so the notice is not the next frame dropped.
    fn tell_if_behind(&mut self) {
        if self.behind == 0 || self.pending_dc_writes.len() > MAX_DC_WRITE_QUEUE / 2 {
            return;
        }
        let Some(cid) = self.control_channel_id else {
            return;
        };
        self.dirty_flags |= super::page_state::DIRTY_ALL;
        let notice = crate::server::ServerEvent::Resync {
            reason: "fell_behind".into(),
            lagged_count: Some(std::mem::take(&mut self.behind)),
        };
        let seq = self
            .state
            .event_seq
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if let Some(json) = crate::server::ui_events::map_server_event_to_ui_message(notice, seq, &crate::server::person::owner())
            .and_then(|m| serde_json::to_string(&m).ok())
        {
            self.queue_text(cid, json);
        }
    }

    /// A view-context change pushes page state at once (debounced 200 ms)
    /// instead of waiting for the 2 s tick.
    fn push_forced_page_state(&mut self) {
        if !self.view_ctx.wants_pushes() {
            return;
        }
        let Some(cid) = self.control_channel_id.filter(|_| self.force_page_state) else {
            return;
        };
        let now_inst = Instant::now();
        if now_inst.duration_since(self.last_page_state_at) < Duration::from_millis(200) {
            return;
        }
        let flags = self.dirty_flags | super::page_state::DIRTY_ALL;
        self.dirty_flags = 0;
        self.force_page_state = false;
        self.last_page_state_at = now_inst;
        self.spawn_page_state(cid, flags, true);
    }

    /// The 2 s heartbeat: push aggregated page state when dirty.
    fn push_page_state_heartbeat(&mut self) {
        if !self.view_ctx.wants_pushes() {
            return;
        }
        let should_send =
            (self.dirty_flags != 0 || self.force_page_state) && self.control_channel_id.is_some();
        if !should_send {
            return;
        }
        let now_inst = Instant::now();
        // Debounce: skip if last push was < 200ms ago (rapid context changes)
        if now_inst.duration_since(self.last_page_state_at) < Duration::from_millis(200) {
            return;
        }
        let Some(cid) = self.control_channel_id else {
            return;
        };
        let flags = self.dirty_flags;
        self.dirty_flags = 0;
        self.force_page_state = false;
        self.last_page_state_at = now_inst;
        self.spawn_page_state(cid, flags, false);
    }

    /// Build page state off-loop and hand it back through the control reply
    /// channel. A forced push logs its size.
    fn spawn_page_state(&mut self, cid: str0m::channel::ChannelId, flags: u64, forced: bool) {
        let st = self.state.clone();
        let tx = self.ctrl_resp_tx.clone();
        let user_ctx_clone = self.user_ctx.clone();
        let ctx = self.view_ctx.clone();
        let identified = self.peer_actor.lock_ok().is_some();
        let now = self.standing();
        let person = now.person().clone();
        let viewer = standing::viewer(&self.user_ctx, &now);
        tokio::spawn(async move {
            let who = (&user_ctx_clone, identified);
            let seen = (&viewer, &person);
            let ps = super::page_state::build_page_state(&st, &ctx, flags, who, seen).await;
            if let Ok(data) = serde_json::to_value(&ps) {
                if forced {
                    let size = data.to_string().len();
                    tracing::info!(
                        "Pushing page_state (forced): {}bytes, models={}",
                        size,
                        data.get("models")
                            .and_then(|v| v.as_array())
                            .map(|a| a.len())
                            .unwrap_or(0)
                    );
                }
                let msg = serde_json::json!({ "kind": "page_state", "data": data });
                let _ = tx.send((None, cid, msg)).await;
            }
        });
    }
}

/// The two write queues, drained control first.
#[derive(Clone, Copy)]
enum Lane {
    Control,
    Media,
}

/// Pending control channel requests that need async processing.
/// Since str0m's event loop is synchronous, we queue async work and
/// process it outside the poll loop.
pub(super) struct ControlRequest {
    pub(super) request_id: Option<String>,
    pub(super) channel_id: str0m::channel::ChannelId,
    pub(super) msg_type: String,
    pub(super) body: serde_json::Value,
}

/// Get the local (non-loopback) IP address for WebRTC host candidates.
/// Connects a UDP socket to a public address to determine the local IP
/// (no actual packets are sent).
pub(crate) fn get_local_ip() -> Option<std::net::IpAddr> {
    let socket = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("8.8.8.8:80").ok()?;
    socket.local_addr().ok().map(|a| a.ip())
}

/// One-line summary of an SDP: pulls out the fields a human actually reads
/// (ICE ufrag, setup role, host candidate). Full SDP is 20+ lines of
/// boilerplate; at DEBUG level that just spams. Use TRACE for the full body.
fn summarize_sdp(sdp: &str) -> String {
    let mut ufrag = "?";
    let mut setup = "?";
    let mut candidate = String::new();
    for line in sdp.lines() {
        if let Some(v) = line.strip_prefix("a=ice-ufrag:") {
            ufrag = v;
        } else if let Some(v) = line.strip_prefix("a=setup:") {
            setup = v;
        } else if let Some(v) = line.strip_prefix("a=candidate:") {
            // Keep the first candidate only (usually host candidate).
            if candidate.is_empty() {
                candidate = v.to_string();
            }
        }
    }
    let bytes = sdp.len();
    let lines = sdp.lines().count();
    if candidate.is_empty() {
        format!("{bytes}B/{lines}L ufrag={ufrag} setup={setup}")
    } else {
        format!("{bytes}B/{lines}L ufrag={ufrag} setup={setup} candidate={candidate}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A reload closes the old page's control channel at once; its peer must
    /// not run on for the 30 s ICE takes to call it disconnected.
    #[test]
    fn a_closed_control_channel_ends_the_peer() {
        assert!(matches!(exit_on_control_close(), Flow::Exit));
    }

    #[test]
    fn an_unroutable_candidate_is_a_lost_datagram_not_the_end() {
        use std::io::{Error, ErrorKind};
        assert!(is_lost_datagram(&Error::from_raw_os_error(65))); // EHOSTUNREACH, macOS
        assert!(is_lost_datagram(&Error::from(ErrorKind::NetworkUnreachable)));
        assert!(is_lost_datagram(&Error::from(ErrorKind::AddrNotAvailable)));
        assert!(!is_lost_datagram(&Error::from(ErrorKind::PermissionDenied)));
    }

    #[test]
    fn a_stall_counts_only_past_the_spin_limit() {
        let t0 = Instant::now();
        let mut since = None;
        assert_eq!(stall_deadline(&mut since, t0), None);
        assert_eq!(stall_deadline(&mut since, t0 + SPIN_LIMIT), None);
        assert_eq!(
            stall_deadline(&mut since, t0 + SPIN_LIMIT + Duration::from_millis(1)),
            Some(t0)
        );
    }
}

#[cfg(test)]
mod greeting_tests {
    use crate::engine::permission::PermissionMode;

    /// An upload needs edit and an account, and lands in that account's own
    /// backup (the test home: this Mac signed out, home itself): the home
    /// account's where it always was, another account's in its own place; a
    /// signed-out phone never starts one at any level, nor do a peer
    /// mid-pairing and a room consumer.
    #[test]
    fn a_media_upload_needs_edit_and_an_account() {
        use crate::server::person::{for_test, stamp_of};
        let may_put = |ctx: &crate::server::rtc::UserContext, standing: &crate::server::person::Standing| {
            super::put_place(ctx, standing).is_some()
        };
        let home = |level| for_test("", level);
        let paired = crate::server::rtc::UserContext::paired();
        assert!(!may_put(&paired, &home(PermissionMode::Chat)));
        assert!(!may_put(&paired, &home(PermissionMode::Read)));
        let homes = super::put_place(&paired, &home(PermissionMode::Edit)).expect("the home account's");
        assert!(homes.is_home());
        let friends = super::put_place(&paired, &for_test("u-friend", PermissionMode::Edit)).expect("its own");
        assert!(!friends.is_home() && friends.dir().ends_with("accounts/u-friend/media"));
        assert!(!may_put(&paired, &for_test(&stamp_of("dev-1"), PermissionMode::Edit)));
        assert!(!may_put(&crate::server::rtc::UserContext::pairing(), &home(PermissionMode::Admin)));
        let room = crate::server::rtc::UserContext::consumer(
            "u".into(),
            "browser".into(),
            PermissionMode::Edit,
            None,
            None,
        );
        assert!(!may_put(&room, &home(PermissionMode::Edit)));
    }

    /// The greeting says the level the peer stands at.
    #[test]
    fn the_greeting_says_the_level() {
        let read = crate::server::person::for_test("u-friend", PermissionMode::Read);
        let msg = super::user_info_msg(&crate::server::rtc::UserContext::paired(), true, (&read, crate::server::person::Unvouched::No));
        assert_eq!(msg["kind"], "user_info");
        assert_eq!(msg["data"]["user"]["level"], "read");
        assert_eq!(msg["data"]["user"]["user_type"], "paired");
    }

    /// The greeting tells the channel's account (on the LAN, the owner's)
    /// only to the owner; another peer is told its own person, and whether
    /// its claim is this Mac's account unverified — never the account itself.
    #[test]
    fn the_greeting_tells_the_owners_account_only_to_the_owner() {
        let lan = crate::server::rtc::UserContext {
            user_name: Some("Owner Name".into()),
            ..crate::server::rtc::UserContext::owner(Some("u-owner".into()))
        };
        let lan = crate::server::rtc::UserContext {
            reached_by: crate::server::rtc::ReachedBy::Lan,
            ..lan
        };
        let below = crate::server::person::standing_of("not-paired");
        let msg = super::user_info_msg(&lan, true, (&below, crate::server::person::Unvouched::OwnersClaim));
        let told = msg.to_string();
        assert!(!told.contains("u-owner") && !told.contains("Owner Name"), "{told}");
        assert_eq!(msg["data"]["user"]["unverified_owner"], true);
        assert_eq!(msg["data"]["user"]["unverified"], true);
        let other = super::user_info_msg(&lan, true, (&below, crate::server::person::Unvouched::Claim));
        assert_eq!(other["data"]["user"]["unverified"], true);
        assert!(other["data"]["user"].get("unverified_owner").is_none(), "only the owner's claim");
        let owner = crate::server::person::unnamed(true);
        let msg = super::user_info_msg(&lan, true, (&owner, crate::server::person::Unvouched::No));
        assert_eq!(msg["data"]["user"]["user_id"], "u-owner");
        assert_eq!(msg["data"]["user"]["user_name"], "Owner Name");
        assert!(msg["data"]["user"].get("unverified_owner").is_none());
        assert!(msg["data"]["user"].get("unverified").is_none());
    }

    /// This Mac's account changed under a connected phone: one that takes
    /// another greeting is told; one from before is let go, to be greeted as
    /// it connects again; what did not change is not said twice.
    #[test]
    fn a_phone_is_told_when_it_is_another_person_here() {
        use super::{owed, Greeted, Owed};
        use crate::server::person::{for_test, Unvouched};
        let ctx = crate::server::rtc::UserContext::paired();
        let say = |s: &crate::server::person::Standing| super::user_info_msg(&ctx, true, (s, Unvouched::No));
        let own = crate::server::person::unnamed(true);
        let another = for_test("u-friend", PermissionMode::Chat);
        let raised = for_test("u-friend", PermissionMode::Read);
        let told = |s: &crate::server::person::Standing, contract| Greeted {
            person: s.person().clone(),
            greeting: say(s),
            contract,
        };
        for (was, is) in [(&own, &another), (&another, &own)] {
            assert_eq!(owed(&told(was, 3), &say(is), is.person()), Owed::Greeting);
            assert_eq!(owed(&told(was, 2), &say(is), is.person()), Owed::Reconnect);
            assert_eq!(owed(&told(was, 3), &say(was), was.person()), Owed::Nothing);
        }
        assert_eq!(owed(&told(&another, 3), &say(&raised), raised.person()), Owed::Greeting);
        assert_eq!(owed(&told(&another, 2), &say(&raised), raised.person()), Owed::Nothing);
    }

    /// The greeting carries this Mac's contract numbers.
    #[test]
    fn the_greeting_says_the_contract() {
        let read = crate::server::person::for_test("u-friend", PermissionMode::Read);
        let msg = super::user_info_msg(&crate::server::rtc::UserContext::paired(), true, (&read, crate::server::person::Unvouched::No));
        assert_eq!(msg["data"]["contract"], crate::server::rtc::contract::CONTRACT);
        assert_eq!(msg["data"]["oldest_peer"], crate::server::rtc::contract::OLDEST_PEER);
    }
}
