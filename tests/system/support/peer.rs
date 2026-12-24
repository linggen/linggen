//! A peer on this Mac's channel, as a phone or a page holds one: a WebRTC
//! connection over WHIP, presenting a device token when it has one, with
//! the `control` and `media` data channels open.

use std::time::{Duration, Instant};

use serde_json::Value;
use str0m::change::SdpAnswer;
use str0m::channel::ChannelId;
use str0m::net::{Protocol, Receive};
use str0m::{Candidate, Event, Input, Output, Rtc};
use tokio::net::UdpSocket;

pub struct Peer {
    rtc: Rtc,
    udp: UdpSocket,
    control: ChannelId,
    media: ChannelId,
}

impl Peer {
    /// A peer of the engine at `base`, the phone holding `token` when given.
    pub async fn connect(base: &str, token: Option<&str>) -> Self {
        let http = reqwest::Client::new();
        let device = |req: reqwest::RequestBuilder| match token {
            Some(token) => req.header("x-linggen-device", token),
            None => req,
        };
        let grant: Value = device(http.get(format!("{base}/api/rtc/token")))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        let udp = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let mut rtc = Rtc::new(Instant::now());
        rtc.add_local_candidate(Candidate::host(udp.local_addr().unwrap(), "udp").unwrap())
            .unwrap();
        let mut sdp = rtc.sdp_api();
        let control = sdp.add_channel("control".into());
        let media = sdp.add_channel("media".into());
        let (offer, pending) = sdp.apply().unwrap();
        let answer = device(http.post(format!("{base}/api/rtc/whip")))
            .bearer_auth(grant["token"].as_str().unwrap())
            .body(offer.to_sdp_string())
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .text()
            .await
            .unwrap();
        rtc.sdp_api()
            .accept_answer(pending, SdpAnswer::from_sdp_string(&answer).unwrap())
            .unwrap();
        let mut peer = Self {
            rtc,
            udp,
            control,
            media,
        };
        let mut open = Vec::new();
        tokio::time::timeout(
            Duration::from_secs(10),
            peer.until(|e| {
                if let Event::ChannelOpen(_, label) = e {
                    open.push(label);
                }
                (open.iter().any(|l| l == "control") && open.iter().any(|l| l == "media"))
                    .then_some(())
            }),
        )
        .await
        .expect("control and media channels opened");
        peer
    }

    async fn until<T>(&mut self, mut read: impl FnMut(Event) -> Option<T>) -> T {
        let mut buf = [0; 65536];
        loop {
            match self.rtc.poll_output().unwrap() {
                Output::Transmit(t) => {
                    self.udp.send_to(&t.contents, t.destination).await.unwrap();
                }
                Output::Timeout(at) => tokio::select! {
                    packet = self.udp.recv_from(&mut buf) => {
                        let (n, source) = packet.unwrap();
                        let input = Receive::new(Protocol::Udp, source, self.udp.local_addr().unwrap(), &buf[..n]).unwrap();
                        self.rtc.handle_input(Input::Receive(Instant::now(), input)).unwrap();
                    }
                    _ = tokio::time::sleep(at.saturating_duration_since(Instant::now())) => {
                        self.rtc.handle_input(Input::Timeout(Instant::now())).unwrap();
                    }
                },
                Output::Event(e) => {
                    if let Some(value) = read(e) {
                        return value;
                    }
                }
            }
        }
    }

    /// The first JSON message on any channel that `matching` takes.
    pub async fn message(&mut self, matching: impl Fn(&Value) -> bool) -> Value {
        tokio::time::timeout(
            Duration::from_secs(10),
            self.until(|e| {
                let Event::ChannelData(data) = e else {
                    return None;
                };
                let value = serde_json::from_slice(&data.data).ok()?;
                matching(&value).then_some(value)
            }),
        )
        .await
        .expect("matching message")
    }

    /// The file `get` asks for on the media channel: its `get_begin`, the
    /// bytes, and what ended it. Given up (`get_stop`) once `enough` bytes
    /// are here.
    pub async fn media_file(
        &mut self,
        get: Value,
        enough: Option<usize>,
    ) -> (Value, Vec<u8>, Value) {
        let id = get["id"].clone();
        self.send_media(get);
        let (mut begin, mut bytes, mut stopped) = (Value::Null, Vec::new(), false);
        loop {
            let (is_bytes, data) = tokio::time::timeout(
                Duration::from_secs(20),
                self.until(|e| match e {
                    Event::ChannelData(d) => Some((d.binary, d.data)),
                    _ => None,
                }),
            )
            .await
            .expect("the file goes on");
            if is_bytes {
                bytes.extend_from_slice(&data);
                if !stopped && enough.is_some_and(|n| bytes.len() >= n) {
                    stopped = true;
                    self.send_media(serde_json::json!({"type": "get_stop", "id": id}));
                }
                continue;
            }
            let Ok(said) = serde_json::from_slice::<Value>(&data) else {
                continue;
            };
            match said["type"].as_str() {
                _ if said["id"] != id => {}
                Some("get_begin") => begin = said,
                Some("get_end" | "get_err") => return (begin, bytes, said),
                _ => {}
            }
        }
    }

    /// Whether a message `matching` comes within `wait`.
    pub async fn heard_within(
        &mut self,
        wait: Duration,
        matching: impl Fn(&Value) -> bool,
    ) -> bool {
        tokio::time::timeout(
            wait,
            self.until(|e| {
                let Event::ChannelData(data) = e else {
                    return None;
                };
                let value: Value = serde_json::from_slice(&data.data).ok()?;
                matching(&value).then_some(())
            }),
        )
        .await
        .is_ok()
    }

    /// Open session `sid`'s own channel, as a chat on screen does.
    pub async fn open_session(&mut self, sid: &str) {
        let label = format!("sess-{sid}");
        let mut sdp = self.rtc.sdp_api();
        sdp.add_channel(label.clone());
        assert!(sdp.apply().is_none(), "a second channel needs no new offer");
        tokio::time::timeout(
            Duration::from_secs(10),
            self.until(|e| matches!(e, Event::ChannelOpen(_, l) if l == label).then_some(())),
        )
        .await
        .expect("the session's channel opened");
    }

    /// `msg` on the control channel.
    pub fn send(&mut self, msg: Value) {
        let channel = self.control;
        self.write(channel, false, msg.to_string().as_bytes());
    }

    /// `msg` on the media channel.
    pub fn send_media(&mut self, msg: Value) {
        let channel = self.media;
        self.write(channel, false, msg.to_string().as_bytes());
    }

    /// `bytes` on the media channel, as an upload's chunk.
    pub fn send_media_bytes(&mut self, bytes: &[u8]) {
        let channel = self.media;
        self.write(channel, true, bytes);
    }

    fn write(&mut self, channel: ChannelId, binary: bool, bytes: &[u8]) {
        assert!(self
            .rtc
            .channel(channel)
            .unwrap()
            .write(binary, bytes)
            .unwrap());
    }
}
