//! Helping a tunnel that stays down back up, where it can't do so itself.
//!
//! WireGuard keeps trying its server for as long as there's traffic (the
//! watcher's own probes are enough), and OpenVPN connects again when it
//! notices a drop; procd starts it again, for ever, when it ends. That
//! leaves three cases:
//!
//! - WireGuard looks a server's name up once, when the interface starts. A
//!   server that moved (a home server on dynamic DNS) is never found again:
//!   the name is looked up every [`EVERY`] and the peer given its address
//!   ([`Watcher::follow_server`]). `wg set` and not netifd's `renew`: with
//!   the internet down the lookup fails, and a renewal that fails takes the
//!   interface away.
//! - An OpenVPN server that went away without a word: a client notices after
//!   2 minutes, and with `ping-restart 0` in the provider's file never. It's
//!   told to connect again (`SIGUSR1`), less often each time.
//! - OpenVPN doubles its wait between tries up to 5 minutes, so after a long
//!   outage the tunnel would stay down that long once the internet is back.
//!   Past [`LONG_PAUSE`] it's ended (`SIGTERM`), and procd starts it afresh 5
//!   seconds later, with its tries from the start. While it waits, OpenVPN
//!   ignores `SIGHUP` and `SIGUSR1`.
//!
//! An interface that netifd has down is left alone: netifd starts one that
//! failed itself, and one stopped by hand (the Interfaces page) stays so.

use milkflint_sys::uci::Section;

use super::super::model::is_key;
use super::{AWG, Cmd, Kind, Prober, Runner, WG, Watcher, passed};
use crate::openvpn::{names::LOGREAD, service as openvpn, status};

/// Seconds between two times a tunnel is helped.
const EVERY: i64 = 60;
/// How often the wait between two `SIGUSR1` doubles (60 s to 16 minutes).
const DOUBLINGS: u32 = 4;
/// The longest wait between OpenVPN's tries that's left alone, in seconds.
const LONG_PAUSE: i64 = 60;
/// OpenVPN's soft restart: connects again, its server's name looked up.
const SIGUSR1: i32 = 10;
/// Ends OpenVPN, also while it waits.
const SIGTERM: i32 = 15;

/// What was done for a tunnel since it went down.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Helped {
    /// When it was last looked at.
    at: Option<i64>,
    /// When OpenVPN was last told to connect again, and how many times.
    told: Option<i64>,
    times: u32,
}

/// `host:port` as `wg` takes it (an IPv6 address in brackets).
fn endpoint(peer: &Section) -> Option<String> {
    let host = peer.get_str("endpoint_host").map(str::trim)?;
    let port = peer.get_str("endpoint_port").unwrap_or("51820");
    if host.is_empty() {
        return None;
    }
    Some(if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    })
}

/// The endpoint `key` has in a `wg show <interface> dump`; `None` when the
/// interface doesn't have that peer.
fn endpoint_in<'a>(dump: &'a str, key: &str) -> Option<&'a str> {
    dump.lines().find_map(|line| {
        let mut f = line.split('\t');
        (f.next() == Some(key)).then(|| f.nth(1)).flatten()
    })
}

impl<R: Runner, P: Prober> Watcher<R, P> {
    /// One look at a tunnel that's down and didn't answer, at most every
    /// [`EVERY`].
    pub(super) async fn help_back(&mut self, now: i64) {
        if !self.cfg.on(&self.tun) || self.helped.at.is_some_and(|at| !passed(at, EVERY, now)) {
            return;
        }
        self.helped.at = Some(now);
        match self.tun.kind {
            Kind::WireGuard => self.follow_server().await,
            Kind::OpenVpn => self.wake_openvpn(now).await,
        }
    }

    /// The server's name looked up again, and its peer given the address.
    async fn follow_server(&self) {
        let name = &self.tun.name;
        let before = zeroize::Zeroizing::new(self.wg_dump().await);
        let of_this = format!("wireguard_{name}");
        let peers: Vec<(String, String)> = self
            .cfg
            .network
            .iter()
            .flat_map(|n| n.of_type(&of_this))
            .map(|(_, p)| p)
            .filter(|p| p.get_str("disabled") != Some("1"))
            .filter_map(|p| Some((p.get_str("public_key")?.to_owned(), endpoint(p)?)))
            // `wg set` would add a peer the interface doesn't have
            .filter(|(key, _)| is_key(key) && endpoint_in(&before, key).is_some())
            .collect();
        if peers.is_empty() {
            return;
        }
        let tool = if self.cfg.amneziawg(name) { AWG } else { WG };
        for (key, to) in &peers {
            // one lookup: with no DNS it would try for minutes
            let set = Cmd::new(tool)
                .args(["set", name, "peer", key, "endpoint", to])
                .env("WG_ENDPOINT_RESOLUTION_RETRIES", "0")
                .keep_on_drop();
            drop(self.env.run(set).await);
        }
        let after = zeroize::Zeroizing::new(self.wg_dump().await);
        let moved = |key: &str| {
            endpoint_in(&after, key).is_some_and(|new| Some(new) != endpoint_in(&before, key))
        };
        if peers.iter().any(|(key, _)| moved(key)) {
            self.env
                .log(&format!(
                    "the VPN tunnel {name} is still down and its server has a new address: trying that one"
                ))
                .await;
        }
    }

    /// OpenVPN told to connect, when it thinks it's connected or waits long
    /// before its next try.
    async fn wake_openvpn(&mut self, now: i64) {
        let name = self.tun.name.clone();
        let instances = openvpn::instances(&self.bus).await;
        if !openvpn::running(instances.get(&name)) {
            return; // procd starts it again by itself
        }
        let log = self
            .env
            .output(Cmd::new(LOGREAD).args(["-t", "-e", "openvpn"]))
            .await;
        if let Some(wait) = status::pause(&log, &name) {
            if wait > LONG_PAUSE && openvpn::signal(&self.bus, &name, SIGTERM).await {
                self.env
                    .log(&format!(
                        "OpenVPN waits {wait} s before it tries the VPN tunnel {name} again: starting it afresh"
                    ))
                    .await;
            }
            return;
        }
        // a connection made long ago has left the log: its state file says
        let connected = status::connection(&log, &name).map_or_else(
            || {
                self.cfg
                    .runtime(&self.tun)
                    .is_some_and(|v| milkflint_core::uc::truthy(v.get("up")))
            },
            |(up, since)| up && passed(since, EVERY, now),
        );
        let gap = EVERY.saturating_mul(1_i64 << self.helped.times.min(DOUBLINGS));
        if !connected || self.helped.told.is_some_and(|at| !passed(at, gap, now)) {
            return;
        }
        if openvpn::signal(&self.bus, &name, SIGUSR1).await {
            self.helped.told = Some(now);
            self.helped.times = self.helped.times.saturating_add(1);
            self.env
                .log(&format!(
                    "nothing comes back through the VPN tunnel {name}, though OpenVPN has it connected: connecting again"
                ))
                .await;
        }
    }
}
