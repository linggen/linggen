//! The open-network switch: the one place that decides whether a caller from
//! this machine's own network is let in without pairing, and what it is then.
//!
//! Off by default. The machine's administrator turns it on (`ling open-lan
//! on`, or Settings at this machine); while it is on, a caller that is not
//! paired and is not on this machine is let in **as a caller on this machine
//! is** — the owner. A box with no screen and no account (a team's server) is
//! used this way. A paired device that presents its token is never touched
//! by it: the gate checks the token first and the device stays its own person
//! (`person::lan_request_as`).
//!
//! The decision is [`Gate::let_in`], called by `lan_gate` and nothing else
//! (`only_the_gate_asks_the_switch` holds that). It does not tell every handler
//! below to treat a LAN caller as the owner; it sends the request on *as a
//! request from this machine* ([`as_this_machine`]): a loopback socket, a
//! loopback `Host`, no `Origin`, no tunnel headers. Every place below that asks
//! "who is this" (`caller::resolve`, `is_at_this_mac`, `whip_reach`, memory's
//! own `require_local`) then answers as it does for the machine itself, with
//! no knowledge of this switch.
//!
//! What stays shut (the switch costs the people who use it nothing):
//! 1. only a source on a private network — loopback, RFC 1918, link-local, the
//!    IPv6 equivalents (not 100.64/10, which carrier-grade NAT and some VPNs
//!    use);
//! 2. a `Host` that is an IP address or this machine's own name — never a
//!    foreign domain (DNS rebinding); a browser `Origin` only when it is the
//!    address the caller reached this machine at; a cross-site request with
//!    no `Origin` only to load a page;
//! 3. the state is visible: `ling status` and the Settings page say so
//!    ([`WARNING`]).

use axum::extract::{ConnectInfo, Request};
use axum::http::{header, HeaderMap, HeaderValue, Uri};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;

/// The one sentence a person is told while the switch is on. `ling status`
/// and Settings show it; its Chinese is in `ui/src/lib/strings-zh.ts`
/// (`the_warning_has_a_chinese_entry` holds that).
pub(crate) const WARNING: &str =
    "Anyone on this network can use this Linggen. Turn it off with: ling open-lan off";

/// What a caller from the network that is not let in is told while the switch
/// is off. A browser cannot pair — pairing is a phone's — so it is told the one
/// way in. While the switch is on, a refused caller failed a check the switch
/// keeps (a public address, a foreign name or origin) and is told nothing more.
pub(crate) const HOW_TO_OPEN: &str =
    "Phones pair with this Linggen. To open it in a browser, run `ling open-lan on` on this machine.";
const HOW_TO_OPEN_ZH: &str =
    "手机请先配对。要在浏览器里打开，请在这台机器上运行 ling open-lan on。";

/// What the LAN gate holds for the switch.
#[derive(Clone)]
pub(crate) struct Gate {
    /// The port this engine listens on: what `Host` becomes for a request
    /// sent on as this machine's (memory's `require_local` wants it).
    port: u16,
    /// The names this machine answers to (see [`machine_names`]).
    names: Arc<Vec<String>>,
    /// Whether the switch is on, read at each request.
    on: Arc<dyn Fn() -> bool + Send + Sync>,
}

impl Gate {
    pub(crate) fn new(port: u16, on: impl Fn() -> bool + Send + Sync + 'static) -> Self {
        Self::with_names(port, machine_names(), on)
    }

    fn with_names(
        port: u16,
        names: Vec<String>,
        on: impl Fn() -> bool + Send + Sync + 'static,
    ) -> Self {
        Self {
            port,
            names: Arc::new(names),
            on: Arc::new(on),
        }
    }

    /// `Ok` with the request sent on as this machine's own when the switch
    /// lets this caller in; `Err` with it untouched when it does not.
    pub(crate) fn let_in(&self, req: Request, peer: IpAddr) -> Result<Request, Request> {
        if !(self.on)() || !self.admits(&req, peer) {
            return Err(req);
        }
        Ok(as_this_machine(req, self.port))
    }

    /// The answer to a caller from the network that is neither paired nor let
    /// in: `401 pairing_required`, with [`HOW_TO_OPEN`] while the switch is off
    /// — as a page when a browser asked for one, else in the JSON.
    pub(crate) fn refusal(&self, wants_page: bool) -> axum::response::Response {
        use axum::response::IntoResponse;
        let status = axum::http::StatusCode::UNAUTHORIZED;
        if (self.on)() {
            return (
                status,
                axum::Json(serde_json::json!({ "error": "pairing_required" })),
            )
                .into_response();
        }
        if wants_page {
            let page = format!(
                "<!doctype html><meta charset=\"utf-8\"><title>Linggen</title>\
                 <body style=\"font:16px system-ui;margin:3em\"><p>{HOW_TO_OPEN}</p><p>{HOW_TO_OPEN_ZH}</p></body>"
            );
            return (status, axum::response::Html(page)).into_response();
        }
        (
            status,
            axum::Json(serde_json::json!({ "error": "pairing_required", "hint": HOW_TO_OPEN })),
        )
            .into_response()
    }

    fn admits(&self, req: &Request, peer: IpAddr) -> bool {
        let headers = req.headers();
        let authority = req.uri().authority().map(|a| a.as_str());
        on_private_network(peer)
            && reached_by_own_name(headers, authority, &self.names)
            && origin_is_the_address_reached(headers)
            && !from_another_site(headers, req.method().as_str(), req.uri().path())
    }
}

/// A source address on a private network: loopback, RFC 1918, link-local,
/// IPv6 unique-local (`fc00::/7`) and link-local (`fe80::/10`). An IPv4
/// address mapped into IPv6 counts as the IPv4 address it is.
fn on_private_network(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(v4) => v4.is_loopback() || v4.is_private() || v4.is_link_local(),
        IpAddr::V6(v6) => {
            let first = v6.segments()[0];
            v6.is_loopback() || first & 0xfe00 == 0xfc00 || first & 0xffc0 == 0xfe80
        }
    }
}

/// This machine's own names, lowercase: its host name, that name's first
/// label, and `<label>.local`. A name from DNS that is none of these is
/// somebody else's — `box.evil.example` is how a rebinding page reaches a
/// private address.
fn machine_names() -> Vec<String> {
    let full = gethostname::gethostname()
        .to_string_lossy()
        .trim_end_matches('.')
        .to_ascii_lowercase();
    names_of(&full)
}

fn names_of(full: &str) -> Vec<String> {
    let label = full.split('.').next().unwrap_or(full);
    let mut names = vec![
        full.to_string(),
        label.to_string(),
        format!("{label}.local"),
    ];
    names.retain(|n| !n.is_empty() && n != ".local");
    names.sort();
    names.dedup();
    names
}

/// The caller reached this machine at an IP address or at its own name, in
/// the `Host` header (and in the request line's authority, when it has one).
/// A request with no `Host` is refused.
fn reached_by_own_name(headers: &HeaderMap, authority: Option<&str>, names: &[String]) -> bool {
    let Some(host) = headers.get(header::HOST).and_then(|v| v.to_str().ok()) else {
        return false;
    };
    let is_ours = |h: &str| names_this_machine(h, names);
    is_ours(host) && authority.is_none_or(|a| a.eq_ignore_ascii_case(host))
}

/// `host` (`name[:port]`, `[v6][:port]`) is an IP address or one of `names`.
fn names_this_machine(host: &str, names: &[String]) -> bool {
    let name = host_without_port(host.trim());
    if name.parse::<IpAddr>().is_ok() {
        return true;
    }
    let lower = name.trim_end_matches('.').to_ascii_lowercase();
    names.iter().any(|n| *n == lower)
}

/// The host part of `host`: an IPv6 literal without its brackets.
fn host_without_port(host: &str) -> &str {
    if let Some(inner) = host.strip_prefix('[') {
        return inner.split(']').next().unwrap_or(inner);
    }
    match host.rsplit_once(':') {
        Some((name, port)) if !name.contains(':') && port.chars().all(|c| c.is_ascii_digit()) => {
            name
        }
        _ => host,
    }
}

/// A browser's `Origin`, when there is one, is this very address
/// (`http(s)://<the Host the caller used>`): a page from another site, open
/// in a teammate's browser, carries its own.
fn origin_is_the_address_reached(headers: &HeaderMap) -> bool {
    let Some(origin) = headers.get(header::ORIGIN) else {
        return true;
    };
    let host = headers.get(header::HOST).and_then(|v| v.to_str().ok());
    let (Ok(origin), Some(host)) = (origin.to_str(), host) else {
        return false;
    };
    ["http://", "https://"]
        .iter()
        .filter_map(|scheme| origin.strip_prefix(scheme))
        .any(|rest| rest.eq_ignore_ascii_case(host))
}

/// A request another site made with no `Origin` to vouch for it (a
/// cross-site GET sends none) is let in only to load a page, as on loopback
/// (`loopback_guard::lands_from_elsewhere`).
fn from_another_site(headers: &HeaderMap, method: &str, path: &str) -> bool {
    let site = headers.get("sec-fetch-site").and_then(|v| v.to_str().ok());
    matches!(site, Some("cross-site" | "same-site"))
        && !headers.contains_key(header::ORIGIN)
        && !super::loopback_guard::lands_from_elsewhere(method, path)
}

/// The request as this machine's own caller would have made it: a loopback
/// socket, `Host: 127.0.0.1:<port>`, no `Origin` (the gate checked it was the
/// address reached), and none of the headers the tunnel and the gate stamp —
/// a caller sending one would otherwise start to be believed.
fn as_this_machine(mut req: Request, port: u16) -> Request {
    use crate::server::api::pair::{ACTOR_DEVICE_HEADER, LEVEL_HEADER, TUNNEL_HEADER};
    let source_port = req
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map_or(0, |c| c.0.port());
    req.extensions_mut().insert(ConnectInfo(SocketAddr::new(
        Ipv4Addr::LOCALHOST.into(),
        source_port,
    )));
    let headers = req.headers_mut();
    for stamped in [ACTOR_DEVICE_HEADER, LEVEL_HEADER, TUNNEL_HEADER] {
        headers.remove(stamped);
    }
    headers.remove(header::ORIGIN);
    if let Ok(host) = HeaderValue::from_str(&format!("127.0.0.1:{port}")) {
        headers.insert(header::HOST, host);
    }
    if req.uri().authority().is_some() {
        let path = req.uri().path_and_query().map_or("/", |pq| pq.as_str());
        if let Ok(uri) = path.parse::<Uri>() {
            *req.uri_mut() = uri;
        }
    }
    req
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::Method;

    fn gate(on: bool) -> Gate {
        Gate::with_names(9527, names_of("team-box.corp.example"), move || on)
    }

    fn request(method: Method, path: &str, headers: &[(&str, &str)]) -> Request {
        let mut req = Request::builder().method(method).uri(path);
        for (k, v) in headers {
            req = req.header(*k, *v);
        }
        req.body(axum::body::Body::empty()).unwrap()
    }

    fn from(on: bool, peer: &str, headers: &[(&str, &str)]) -> bool {
        gate(on)
            .let_in(
                request(Method::GET, "/api/status", headers),
                peer.parse().unwrap(),
            )
            .is_ok()
    }

    const LAN: &str = "192.168.1.5";
    const AT: [(&str, &str); 1] = [("host", "192.168.1.2:9527")];

    #[test]
    fn off_lets_no_one_in() {
        assert!(!from(false, LAN, &AT));
    }

    #[test]
    fn on_lets_a_private_network_in() {
        assert!(from(true, LAN, &AT));
        for peer in [
            "10.1.2.3",
            "172.16.0.9",
            "172.31.255.1",
            "169.254.7.7",
            "127.0.0.1",
            "fd12::1",
            "fe80::1",
            "::1",
            "::ffff:192.168.1.5",
        ] {
            assert!(from(true, peer, &AT), "{peer}");
        }
    }

    #[test]
    fn on_refuses_an_address_that_is_not_private() {
        for peer in [
            "8.8.8.8",
            "172.32.0.1",
            "100.64.0.1",
            "169.253.1.1",
            "2606:4700::1111",
            "::ffff:8.8.8.8",
        ] {
            assert!(!from(true, peer, &AT), "{peer}");
        }
    }

    #[test]
    fn on_refuses_a_host_that_is_a_foreign_domain() {
        assert!(!from(true, LAN, &[("host", "evil.example:9527")]));
        assert!(!from(true, LAN, &[("host", "team-box.evil.example:9527")]));
        assert!(!from(true, LAN, &[("host", "localhost.evil.example")]));
        assert!(!from(true, LAN, &[]), "no Host at all");
    }

    #[test]
    fn on_takes_an_ip_address_or_this_machines_own_name() {
        for host in [
            "192.168.1.2:9527",
            "10.0.0.4",
            "[fd12::2]:9527",
            "team-box.corp.example:9527",
            "team-box:9527",
            "TEAM-BOX.local",
            "team-box.local:9527",
        ] {
            assert!(from(true, LAN, &[("host", host)]), "{host}");
        }
    }

    #[test]
    fn on_refuses_a_foreign_origin() {
        let with = |origin| [("host", "192.168.1.2:9527"), ("origin", origin)];
        assert!(from(true, LAN, &with("http://192.168.1.2:9527")));
        assert!(!from(true, LAN, &with("http://evil.example")));
        assert!(!from(true, LAN, &with("https://evil.example:9527")));
        assert!(
            !from(true, LAN, &with("http://192.168.1.3:9527")),
            "another machine's page"
        );
        assert!(!from(true, LAN, &with("null")));
    }

    #[test]
    fn on_refuses_a_cross_site_request_that_only_acts() {
        let cross = [
            ("host", "192.168.1.2:9527"),
            ("sec-fetch-site", "cross-site"),
        ];
        let acts = request(Method::GET, "/api/sessions/day", &cross);
        assert!(gate(true).let_in(acts, LAN.parse().unwrap()).is_err());
        let page = request(Method::GET, "/", &cross);
        assert!(gate(true).let_in(page, LAN.parse().unwrap()).is_ok());
    }

    #[test]
    fn a_request_let_in_is_this_machines_own() {
        let req = Request::builder()
            .uri("http://192.168.1.2:9527/api/status")
            .header("host", "192.168.1.2:9527")
            .header("origin", "http://192.168.1.2:9527")
            .header("x-linggen-tunnel", "owner")
            .header("x-linggen-actor-device", "phone-1")
            .header("x-linggen-level", "chat")
            .header("authorization", "Bearer whip")
            .body(axum::body::Body::empty())
            .unwrap();
        let mut req = req;
        req.extensions_mut()
            .insert(ConnectInfo(SocketAddr::from(([192, 168, 1, 5], 5000))));
        let req = gate(true).let_in(req, LAN.parse().unwrap()).unwrap();
        assert_eq!(
            req.extensions()
                .get::<ConnectInfo<SocketAddr>>()
                .unwrap()
                .0
                .ip(),
            IpAddr::from([127, 0, 0, 1])
        );
        let h = req.headers();
        assert_eq!(h.get("host").unwrap(), "127.0.0.1:9527");
        for gone in [
            "origin",
            "x-linggen-tunnel",
            "x-linggen-actor-device",
            "x-linggen-level",
        ] {
            assert!(h.get(gone).is_none(), "{gone}");
        }
        assert_eq!(
            h.get("authorization").unwrap(),
            "Bearer whip",
            "the WHIP token rides through"
        );
        assert_eq!(req.uri().to_string(), "/api/status");
    }

    /// Only `lan_gate` (src/server/mod.rs) asks the switch, and only this file
    /// holds its rules: a second place that let a LAN caller in would be a
    /// second rule to keep in step. The manager's flag is read by the gate and
    /// by the settings route that shows it, nowhere else.
    #[test]
    fn only_the_gate_asks_the_switch() {
        let mut askers = Vec::new();
        let code = crate::server::lock_scan::production_code(&["src", "crates/linggen-engine/src"]);
        for (rel, code) in code.iter().filter(|(rel, _)| !is_test_file(rel)) {
            if rel == "src/server/open_lan.rs" {
                continue;
            }
            if code.contains(".let_in(") {
                askers.push(rel.as_str());
            }
            let reads_flag = code.contains(".open_lan()");
            let may_read = [
                "src/server/mod.rs",
                "src/server/api/open_lan.rs",
                "crates/linggen-engine/src/engine/agent/mod.rs",
            ];
            assert!(
                !reads_flag || may_read.contains(&rel.as_str()),
                "{rel}: reads the switch outside the gate"
            );
            assert!(
                !code.contains("on_private_network") && !code.contains("as_this_machine("),
                "{rel}: the switch's rules are src/server/open_lan.rs's alone"
            );
        }
        askers.sort();
        assert_eq!(
            askers,
            ["src/server/mod.rs"],
            "the places that let a caller in changed"
        );
    }

    /// A file that is wholly tests (its `#[cfg(test)]` is on its `mod` line).
    fn is_test_file(rel: &str) -> bool {
        rel.rsplit('/')
            .next()
            .is_some_and(|f| f.ends_with("tests.rs") || f.ends_with("_check.rs"))
            || rel.contains("/tests/")
    }

    #[test]
    fn the_warning_is_short_and_has_a_chinese_entry() {
        assert!(WARNING.split_whitespace().count() <= 20, "{WARNING}");
        let zh = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("ui/src/lib/strings-zh.ts"),
        )
        .unwrap();
        assert!(
            zh.contains(&format!("'{WARNING}'")),
            "no Chinese entry for the warning"
        );
    }
}
