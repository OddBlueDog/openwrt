//! The VPN feature's pure logic: the tunnel watchers' rules
//! (`bin/vpn-watch.uc`) and what the page's object reads (`rpcd.uc`).
//!
//! Interface state can't see a dead server: a WireGuard tunnel stays up in
//! netifd while nothing comes back, and an OpenVPN one can too. So each
//! client tunnel's watcher, every [`INTERVAL`]:
//!
//! - samples the tunnel: WireGuard's `wg show <tunnel> dump`, or an
//!   OpenVPN device's byte counters, and netifd's up flag ([`sample`],
//!   [`sample_dev`]);
//! - suspects the server ([`judge`]) when netifd has the interface down
//!   (`interface`), when data went out with nothing back for [`NO_RX`]
//!   (`no-answer`: keepalives alone aren't data waiting for an answer),
//!   and for WireGuard when the latest handshake is over [`HS_MAX`] old
//!   with persistent keepalive set (`no-answer`), or with no handshake at
//!   all [`NO_HS`] after the interface came up (`no-handshake`);
//! - confirms a suspicion, and checks every time while down, with a probe:
//!   a DNS query through the tunnel only, which counts as answered if the
//!   DNS answers, the peer's rx grows or a newer handshake appears in its
//!   window ([`answered`]);
//! - counts ([`step`]): [`FAILS`] failed probes in a row go down, [`OKS`]
//!   answered ones up again;
//! - on a change ([`plan`]) loads or deletes the down table
//!   ([`down_ruleset`]), reloads the forwarder and cuts the devices'
//!   connections as ruled.
//!
//! Same rules, names and texts as the ucode.

use std::fmt::Write as _;

use milkflint_core::uc::{self, Num, plus};
use serde_json::{Map, Value};

pub use milkflint_sys::vpn::{
    IFACE, Kind, LEGACY_DOWN_TABLE, LEGACY_STATE_FILE, Tunnel, VPN_DNS_PORT, VPN_MASK,
};
/// Seconds between checks.
pub const INTERVAL: i64 = 10;
/// Data out with nothing back this long is suspect.
pub const NO_RX: i64 = 15;
/// A handshake older than this (with keepalive set) is suspect.
pub const HS_MAX: i64 = 180;
/// No handshake this long after the interface came up is suspect.
pub const NO_HS: i64 = 30;
/// A probe's wait, in seconds.
pub const PROBE_TIMEOUT: u64 = 2;
/// Failed probes in a row that go down.
pub const FAILS: i64 = 3;
/// Answered probes in a row that go up again.
pub const OKS: i64 = 3;
/// How often a working tunnel's DNS is checked, for `dns_ok`.
pub const DNS_CHECK: i64 = 300;
/// How far back [`judge`] keeps samples.
pub const HISTORY: i64 = 120;
/// A step's tx growth this size or under is keepalives, not data.
pub const KEEPALIVE_BYTES: i64 = 64;
/// The probe's question.
pub const PROBE_NAME: &str = "a.root-servers.net";
/// The probe's servers without the VPN's own DNS.
pub const PROBE_SERVERS: [&str; 2] = ["1.1.1.1", "9.9.9.9"];

// ---- ucode's values ----------------------------------------------------------

/// A number's truth (`n || x`): neither 0 nor NaN.
pub const fn num_truthy(n: Num) -> bool {
    match n {
        Num::Int(i) => i != 0,
        Num::UInt(u) => u != 0,
        Num::Double(f) => f.is_normal() || f.is_subnormal(),
        Num::NaN => false,
    }
}

/// A number as JSON (NaN, which JSON can't hold, as `null`).
pub fn num_json(n: Num) -> Value {
    n.to_json().unwrap_or(Value::Null)
}

/// `v == false` as ucode compares (`0`, `""` and `"0"` too; never `null`).
pub fn loose_false(v: Option<&Value>) -> bool {
    match v {
        Some(Value::Bool(b)) => !*b,
        Some(Value::Number(_) | Value::String(_)) => {
            let n = plus(v);
            !matches!(n, Num::NaN) && !num_truthy(n)
        }
        _ => false,
    }
}

/// `v == true` as ucode compares (`1` and `"1"` too).
pub fn loose_true(v: Option<&Value>) -> bool {
    match v {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(_) | Value::String(_)) => match plus(v) {
            Num::Int(i) => i == 1,
            Num::UInt(_) | Num::NaN => false,
            Num::Double(f) => f.total_cmp(&1.0).is_eq(),
        },
        _ => false,
    }
}

/// `+text` as an integer: a double cut toward zero, NaN as `None` (whose
/// comparisons are all false).
fn int_of(text: &str) -> Option<i64> {
    uc::to_number(text).as_i64()
}

// ---- the page's object (rpcd.uc) -------------------------------------------

/// A WireGuard key: 32 bytes in base64, 43 characters (the last one of
/// 16) and `=`.
pub fn is_key(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 44
        && b.get(..42).is_some_and(|k| {
            k.iter()
                .all(|c| c.is_ascii_alphanumeric() || *c == b'+' || *c == b'/')
        })
        && b.get(42).is_some_and(|c| b"AEIMQUYcgkosw048".contains(c))
        && b.get(43) == Some(&b'=')
}

/// `wg show all dump`'s interfaces and their peers, as the page shows them
/// (no private or preshared keys).
pub fn interfaces(dump: &str) -> Vec<Value> {
    let mut by_name: std::collections::HashMap<String, Map<String, Value>> =
        std::collections::HashMap::new();
    let mut order: Vec<String> = Vec::new();
    for line in dump.split('\n') {
        let f: Vec<&str> = line.split('\t').collect();
        let at = |i: usize| f.get(i).copied().unwrap_or_default();
        if f.len() == 5 {
            let port = uc::to_number(at(3));
            let mut i = Map::new();
            for (k, v) in [
                ("name", Value::String(at(0).to_owned())),
                ("public_key", Value::String(at(2).to_owned())),
                (
                    "listen_port",
                    if port.as_f64() > 0.0 {
                        num_json(port)
                    } else {
                        Value::Null
                    },
                ),
                (
                    "fwmark",
                    if at(4) == "off" {
                        Value::Null
                    } else {
                        Value::String(at(4).to_owned())
                    },
                ),
                ("peers", Value::Array(Vec::new())),
            ] {
                drop(i.insert(k.to_owned(), v));
            }
            drop(by_name.insert(at(0).to_owned(), i));
            order.push(at(0).to_owned());
        } else if f.len() == 9
            && let Some(Value::Array(peers)) =
                by_name.get_mut(at(0)).and_then(|i| i.get_mut("peers"))
        {
            let mut p = Map::new();
            for (k, v) in [
                ("public_key", Value::String(at(1).to_owned())),
                (
                    "endpoint",
                    if at(3) == "(none)" {
                        Value::Null
                    } else {
                        Value::String(at(3).to_owned())
                    },
                ),
                (
                    "allowed_ips",
                    if at(4) == "(none)" {
                        Value::Array(Vec::new())
                    } else {
                        Value::Array(
                            at(4)
                                .split(',')
                                .map(|a| Value::String(a.to_owned()))
                                .collect(),
                        )
                    },
                ),
                ("latest_handshake", num_json(uc::to_number(at(5)))),
                ("rx_bytes", num_json(uc::to_number(at(6)))),
                ("tx_bytes", num_json(uc::to_number(at(7)))),
                (
                    "keepalive",
                    if at(8) == "off" {
                        Value::Null
                    } else {
                        num_json(uc::to_number(at(8)))
                    },
                ),
            ] {
                drop(p.insert(k.to_owned(), v));
            }
            peers.push(Value::Object(p));
        }
    }
    order
        .iter()
        .map(|n| by_name.get(n).cloned().map_or(Value::Null, Value::Object))
        .collect()
}

/// The local ports in `/proc/net/udp`, `tcp` and their `6` tables (in hex
/// after the local address's colon), each once, in order; with `state`,
/// only the sockets in that state (the fourth column).
fn local_ports(tables: &[&str], state: Option<&str>) -> Vec<u16> {
    let mut seen: Vec<u16> = Vec::new();
    for text in tables {
        for line in text.split('\n') {
            let mut words = uc::trim(line)
                .split([' ', '\t'])
                .filter(|w| !w.is_empty())
                .skip(1);
            let local = words.next();
            if state.is_some_and(|want| words.nth(1) != Some(want)) {
                continue;
            }
            let port = local
                .and_then(|l| l.len().checked_sub(5).and_then(|at| l.get(at..)))
                .and_then(|tail| tail.strip_prefix(':'))
                .filter(|h| h.bytes().all(|c| c.is_ascii_hexdigit()))
                .and_then(|h| u16::from_str_radix(h, 16).ok());
            if let Some(p) = port
                && !seen.contains(&p)
            {
                seen.push(p);
            }
        }
    }
    seen.sort_unstable();
    seen
}

/// The UDP ports in use, from `/proc/net/udp` and `udp6`.
pub fn udp_ports(tables: &[&str]) -> Vec<u16> {
    local_ports(tables, None)
}

/// The TCP ports something listens on, from `/proc/net/tcp` and `tcp6`
/// (state `0A`, listening): a connection's own port isn't in use.
pub fn tcp_ports(tables: &[&str]) -> Vec<u16> {
    local_ports(tables, Some("0A"))
}

/// The watcher's verdict as the page reads it: `null` without a state
/// file, or with one that doesn't parse or isn't the watcher's.
pub fn tunnel_state(raw: Option<&str>) -> Value {
    let Some(t) = raw.and_then(|r| milkflint_core::ucjson::parse(r).ok()) else {
        return Value::Null;
    };
    let Some(o) = t.as_object() else {
        return Value::Null;
    };
    let Some(up) = o.get("up").and_then(Value::as_bool) else {
        return Value::Null;
    };
    let since = plus(o.get("since"));
    let reason = o
        .get("reason")
        .and_then(Value::as_str)
        .filter(|r| matches!(*r, "interface" | "no-answer" | "no-handshake"));
    let mut out = Map::new();
    for (k, v) in [
        ("up", Value::Bool(up)),
        (
            "since",
            if num_truthy(since) {
                num_json(since)
            } else {
                Value::from(0)
            },
        ),
        (
            "reason",
            reason.map_or(Value::Null, |r| Value::String(r.to_owned())),
        ),
        (
            "dns_ok",
            o.get("dns_ok")
                .and_then(Value::as_bool)
                .map_or(Value::Null, Value::Bool),
        ),
    ] {
        drop(out.insert(k.to_owned(), v));
    }
    Value::Object(out)
}

// ---- the watcher (vpn-watch.uc) --------------------------------------------

/// One check's look at the tunnel: its peers' counters summed and their
/// newest handshake (WireGuard), or its device's counters (OpenVPN).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sample {
    /// The tunnel is in the kernel and netifd has it up.
    pub up_if: bool,
    /// Handshakes count (WireGuard; OpenVPN has none to see).
    pub handshakes: bool,
    /// The newest handshake (0: none).
    pub hs: i64,
    /// Bytes received.
    pub rx: i64,
    /// Bytes sent.
    pub tx: i64,
    /// The shortest persistent keepalive, if any is set.
    pub keepalive: Option<i64>,
    /// When.
    pub at: i64,
}

/// A WireGuard tunnel's sample, at `now`.
///
/// From `wg show <name> dump` (an interface line of 4 fields, a peer's 8)
/// or `wg show all dump` (each with the interface's name first: 5 and 9)
/// and netifd's up flag. No such interface in the kernel is down.
pub fn sample(name: &str, dump: Option<&str>, iface_up: bool, now: i64) -> Sample {
    let mut s = Sample {
        up_if: false,
        handshakes: true,
        hs: 0,
        rx: 0,
        tx: 0,
        keepalive: None,
        at: now,
    };
    let mut found = false;
    for line in dump.unwrap_or_default().split('\n') {
        let all: Vec<&str> = line.split('\t').collect();
        let f: &[&str] = match all.len() {
            5 | 9 => {
                if all.first() != Some(&name) {
                    continue;
                }
                all.get(1..).unwrap_or_default()
            }
            4 | 8 => &all,
            _ => continue,
        };
        if f.len() == 4 {
            found = true;
            continue;
        }
        let field = |i: usize| f.get(i).copied().unwrap_or_default();
        let (hs, rx, tx) = (int_of(field(4)), int_of(field(5)), int_of(field(6)));
        if let Some(hs) = hs
            && hs > s.hs
        {
            s.hs = hs;
        }
        s.rx = s.rx.saturating_add(rx.filter(|v| *v >= 0).unwrap_or(0));
        s.tx = s.tx.saturating_add(tx.filter(|v| *v >= 0).unwrap_or(0));
        let ka = if field(7) == "off" {
            None
        } else {
            int_of(field(7))
        };
        if let Some(ka) = ka
            && ka > 0
            && s.keepalive.is_none_or(|k| ka < k)
        {
            s.keepalive = Some(ka);
        }
    }
    s.up_if = found && iface_up;
    s
}

/// An OpenVPN tunnel's sample: its device's byte counters (`None`: no such
/// device, which is down) and netifd's up flag, at `now`. No handshakes.
pub const fn sample_dev(counters: Option<(i64, i64)>, iface_up: bool, now: i64) -> Sample {
    let (up_if, rx, tx) = match counters {
        Some((rx, tx)) => (iface_up, rx, tx),
        None => (false, 0, 0),
    };
    Sample {
        up_if,
        handshakes: false,
        hs: 0,
        rx,
        tx,
        keepalive: None,
        at: now,
    }
}

/// Why the server is suspect, if it is: `interface`, `no-handshake` or
/// `no-answer`.
///
/// `hist` holds the recent samples, newest last; it's kept
/// bounded in place: samples older than [`HISTORY`] go, and so does
/// everything before a counter reset (netifd made `wg_out` again), so the
/// new interface's empty counters are judged on their own.
pub fn judge(hist: &mut Vec<Sample>, now: i64) -> Option<&'static str> {
    let n = hist.len();
    if n == 0 {
        return None;
    }
    for i in (1..n).rev() {
        let (Some(a), Some(b)) = (hist.get(i.wrapping_sub(1)), hist.get(i)) else {
            continue;
        };
        if b.rx < a.rx || b.tx < a.tx {
            drop(hist.drain(..i));
            break;
        }
    }
    let mut old = 0_usize;
    while old.saturating_add(1) < hist.len()
        && hist
            .get(old)
            .is_some_and(|s| s.at < now.saturating_sub(HISTORY))
    {
        old = old.saturating_add(1);
    }
    if old > 0 {
        drop(hist.drain(..old));
    }
    let len = hist.len();
    let last = len.saturating_sub(1);
    let cur = hist.get(last)?.clone();
    if !cur.up_if {
        return Some("interface");
    }

    // since the interface came up, as far as the history goes back
    let mut first = last;
    while first > 0 && hist.get(first.saturating_sub(1)).is_some_and(|s| s.up_if) {
        first = first.saturating_sub(1);
    }
    let first_at = hist.get(first).map_or(now, |s| s.at);
    if cur.handshakes && cur.hs == 0 && now.saturating_sub(first_at) >= NO_HS {
        return Some("no-handshake");
    }

    // rx unchanged since hist[j]; the first data sent after that, sent
    // after hist[i - 1] was taken
    let mut j = last;
    while j > first
        && hist
            .get(j.saturating_sub(1))
            .is_some_and(|s| s.rx == cur.rx)
    {
        j = j.saturating_sub(1);
    }
    for i in j.saturating_add(1)..len {
        let (Some(a), Some(b)) = (hist.get(i.saturating_sub(1)), hist.get(i)) else {
            continue;
        };
        if b.tx.saturating_sub(a.tx) > KEEPALIVE_BYTES {
            if now.saturating_sub(a.at) >= NO_RX {
                return Some("no-answer");
            }
            break;
        }
    }

    if cur.keepalive.is_some() && cur.hs > 0 && now.saturating_sub(cur.hs) > HS_MAX {
        return Some("no-answer");
    }
    None
}

/// A probe's window, from the sample before it to the one after: answered
/// if the DNS answered, the peer's rx grew or a newer handshake appeared.
pub const fn answered(before: Option<&Sample>, after: Option<&Sample>, dns_ok: bool) -> bool {
    if dns_ok {
        return true;
    }
    let (Some(b), Some(a)) = (before, after) else {
        return false;
    };
    a.rx > b.rx || a.hs > b.hs
}

/// The watcher's state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct State {
    /// The tunnel works.
    pub up: bool,
    /// Failed probes in a row (while up).
    pub fails: i64,
    /// Answered probes in a row (while down).
    pub oks: i64,
    /// Since when (a number; a state file's, as it read).
    pub since: Value,
    /// Why it's down (a state file's value, as it read).
    pub reason: Value,
}

/// The state at the watcher's start: up, with no table, until probes say
/// not.
pub fn start(now: i64) -> State {
    State {
        up: true,
        fails: 0,
        oks: 0,
        since: Value::from(now),
        reason: Value::Null,
    }
}

/// What a check saw, for [`step`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Event {
    /// [`judge`]'s suspicion.
    pub suspect: Option<&'static str>,
    /// A probe was counted.
    pub probed: bool,
    /// ... and answered.
    pub answered: bool,
    /// The check's time.
    pub now: i64,
}

/// The new state after a check (`st` isn't changed).
///
/// Up: a failed probe
/// counts, an answered one or a check with nothing suspect starts again,
/// and the third failure in a row goes down, the suspicion its reason
/// (the interface down too: no shortcut, as netifd can lag behind a VPN
/// just turned on). Down: answered probes in a row count, a failed one
/// starts again, and [`OKS`] of them go up.
pub fn step(st: &State, ev: &Event) -> State {
    let mut s = st.clone();
    if s.up {
        if ev.probed && !ev.answered {
            s.fails = s.fails.saturating_add(1);
            if s.fails >= FAILS {
                s.up = false;
                s.since = Value::from(ev.now);
                s.reason = Value::String(ev.suspect.unwrap_or("no-answer").to_owned());
                s.fails = 0;
                s.oks = 0;
            }
        } else if ev.probed || ev.suspect.is_none() {
            s.fails = 0;
        }
    } else if ev.probed {
        s.oks = if ev.answered {
            s.oks.saturating_add(1)
        } else {
            0
        };
        if s.oks >= OKS {
            s.up = true;
            s.since = Value::from(ev.now);
            s.reason = Value::Null;
            s.fails = 0;
            s.oks = 0;
        }
    }
    s
}

/// What a change does to the down table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TableAction {
    /// Load the table with the kill switch on.
    On,
    /// ... off.
    Off,
    /// Delete it.
    Delete,
}

/// What a check's change does ([`plan`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Plan {
    /// The down table.
    pub table: Option<TableAction>,
    /// Cut the VPN devices' connections.
    pub cut: bool,
    /// Reload milkflint-vpn, for the forwarder's mode.
    pub reload: bool,
}

/// The tunnel's state and the kill switch, at a check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Side {
    /// The tunnel works.
    pub up: bool,
    /// The kill switch is on.
    pub ks: bool,
}

/// What a check's change does, from the state and kill switch at the last
/// check to now.
///
/// A masqueraded connection keeps the source address it started with, so
/// one that changes way hangs until it's cut and starts again:
///
/// - down: the table for the kill switch; cut with it off;
/// - back up: the table goes; cut unless the kill switch was on all along;
/// - the kill switch changed while down: the other table, and a cut.
pub const fn plan(was: Side, now: Side) -> Plan {
    let (was_up, was_ks, up, ks) = (was.up, was.ks, now.up, now.ks);
    let (table, cut) = if was_up && !up {
        (
            Some(if ks {
                TableAction::On
            } else {
                TableAction::Off
            }),
            !ks,
        )
    } else if !was_up && up {
        (Some(TableAction::Delete), !was_ks || !ks)
    } else if !up && was_ks != ks {
        (
            Some(if ks {
                TableAction::On
            } else {
                TableAction::Off
            }),
            true,
        )
    } else {
        (None, false)
    };
    Plan {
        table,
        cut,
        reload: table.is_some(),
    }
}

/// `dns_ok` after a check: `None` without the VPN's own DNS to ask.
///
/// Else, when a probe went to it (`replied`), whether it answered, a
/// failure counting only while the tunnel worked (else it says nothing
/// about the DNS: unchanged).
pub const fn dns_state(
    prev: Option<bool>,
    vpn_dns: bool,
    replied: Option<bool>,
    working: bool,
) -> Option<bool> {
    if !vpn_dns {
        return None;
    }
    match replied {
        Some(true) => Some(true),
        Some(false) if working => Some(false),
        _ => prev,
    }
}

/// An interface name nft can take in quotes.
pub(super) fn ifname_ok(d: &Value) -> Option<&str> {
    d.as_str().filter(|s| {
        !s.is_empty() && s.len() < 16 && !s.contains('"') && !s.contains('\\') && !s.contains('\n')
    })
}

/// A tunnel's down table, replacing any loaded one in the same
/// transaction; it matches only that tunnel's mark, and sends lookups to
/// its forwarder's port.
///
/// `ifaces`: the inside interfaces the VPN's devices come in on;
/// `direct`: how many sites go direct (only counted in a comment: the
/// forwarder's refuse mode answers them).
pub fn down_ruleset(tun: &Tunnel, killswitch: bool, ifaces: &[Value], direct: usize) -> String {
    let names: Vec<&str> = ifaces.iter().filter_map(ifname_ok).collect();
    let mark = tun.mark_match();
    let table = tun.down_table();
    let port = tun.dns_port();
    let mut t = format!("table inet {table}\ndelete table inet {table}\ntable inet {table} {{\n");
    t.push_str("\tset ifaces {\n\t\ttype ifname\n");
    if !names.is_empty() {
        let list: Vec<String> = names.iter().map(|d| format!("\"{d}\"")).collect();
        // writing to a String can't fail
        writeln!(t, "\t\telements = {{ {} }}", list.join(", ")).unwrap_or(());
    }
    t.push_str("\t}\n");
    if killswitch {
        let sites = match direct {
            0 => "nothing".to_owned(),
            1 => "only the 1 direct site".to_owned(),
            n => format!("only the {n} direct sites"),
        };
        t.push_str(
            "\tchain dstnat {\n\t\ttype nat hook prerouting priority dstnat - 6; policy accept;\n",
        );
        writeln!(t, "\t\tiifname @ifaces {mark} meta l4proto {{ tcp, udp }} th dport 53 counter redirect to :{port} comment \"MilkFlint: VPN down, kill switch on: lookups go to the forwarder, which answers {sites}\"").unwrap_or(());
        t.push_str("\t}\n\tchain input {\n\t\ttype filter hook input priority filter - 1; policy accept;\n");
        writeln!(t, "\t\tiifname @ifaces {mark} meta l4proto {{ tcp, udp }} th dport != {port} ct original proto-dst 53 counter drop comment \"MilkFlint: VPN down, kill switch on: no lookups on connections opened before\"").unwrap_or(());
        writeln!(t, "\t\t{mark} meta l4proto {{ tcp, udp }} th dport 853 counter reject comment \"MilkFlint: VPN down, kill switch on: no DNS over TLS to the router\"").unwrap_or(());
        t.push_str("\t}\n\tchain forward {\n\t\ttype filter hook forward priority filter - 1; policy accept;\n");
        writeln!(t, "\t\t{mark} meta l4proto {{ tcp, udp }} th dport {{ 53, 853 }} counter drop comment \"MilkFlint: VPN down, kill switch on: no DNS to other networks\"").unwrap_or(());
    } else {
        t.push_str("\tchain prerouting {\n\t\ttype filter hook prerouting priority mangle + 1; policy accept;\n");
        writeln!(t, "\t\tiifname @ifaces {mark} meta mark set meta mark & 0x0fffffff counter comment \"MilkFlint: VPN down, no kill switch: its devices go out directly\"").unwrap_or(());
    }
    t.push_str("\t}\n}\n");
    t
}

/// The probe: an A query for [`PROBE_NAME`] with recursion desired.
pub fn probe_query(id: u16) -> Vec<u8> {
    let [hi, lo] = id.to_be_bytes();
    let mut q = vec![hi, lo, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0];
    for label in PROBE_NAME.split('.') {
        q.push(u8::try_from(label.len()).unwrap_or(u8::MAX));
        q.extend_from_slice(label.as_bytes());
    }
    q.extend_from_slice(&[0, 0, 1, 0, 1]);
    q
}

/// Whether `d` is a reply to the probe `id`, whatever its rcode: any
/// answer is the server answering.
pub fn probe_reply(d: &[u8], id: u16) -> bool {
    d.len() >= 12
        && d.get(..2) == Some(&id.to_be_bytes()[..])
        && d.get(2).is_some_and(|f| f & 0x80 != 0)
}

/// The `n`-th probe's server: the VPN's DNS servers in turn, else
/// [`PROBE_SERVERS`]'.
pub fn probe_server(servers: Option<&[String]>, n: u64) -> String {
    let own = servers.filter(|s| !s.is_empty());
    let len = own.map_or(PROBE_SERVERS.len(), <[String]>::len);
    let at = u64::try_from(len)
        .ok()
        .and_then(|l| n.checked_rem(l))
        .and_then(|i| usize::try_from(i).ok())
        .unwrap_or(0);
    own.map_or_else(
        || {
            PROBE_SERVERS
                .get(at)
                .copied()
                .unwrap_or_default()
                .to_owned()
        },
        |s| s.get(at).cloned().unwrap_or_default(),
    )
}

/// The state file's text for a state and `dns_ok` (`%J`).
pub fn state_text(st: &State, dns_ok: Option<bool>) -> String {
    let mut m = Map::new();
    for (k, v) in [
        ("up", Value::Bool(st.up)),
        ("since", st.since.clone()),
        ("reason", st.reason.clone()),
        ("dns_ok", dns_ok.map_or(Value::Null, Value::Bool)),
    ] {
        drop(m.insert(k.to_owned(), v));
    }
    milkflint_core::ucjson::to_string(&Value::Object(m))
}

/// The state the watcher resumes from a state file: down when the file
/// says down or the table is there (a respawn), with the file's `since`,
/// `reason` and `dns_ok`; `None` to start up.
pub fn resumed(saved: &Value, has_table: bool, now: i64) -> Option<(State, Option<bool>)> {
    let obj = saved.as_object();
    if !(obj.is_some_and(|o| loose_false(o.get("up"))) || has_table) {
        return None;
    }
    let since = plus(obj.and_then(|o| o.get("since")).filter(|v| !v.is_null()));
    let reason = obj
        .and_then(|o| o.get("reason"))
        .filter(|v| !v.is_null())
        .cloned()
        .unwrap_or_else(|| Value::String("no-answer".to_owned()));
    let st = State {
        up: false,
        fails: 0,
        oks: 0,
        since: if num_truthy(since) {
            num_json(since)
        } else {
            Value::from(now)
        },
        reason,
    };
    let dns_ok = obj.and_then(|o| o.get("dns_ok")).and_then(Value::as_bool);
    Some((st, dns_ok))
}

/// `now - since` as ucode writes it in a template.
pub fn seconds_since(now: i64, since: &Value) -> String {
    let d = match plus(Some(since)) {
        Num::Int(i) => Value::from(now.saturating_sub(i)),
        n => num_json(Num::Double(Num::Int(now).as_f64() - n.as_f64())),
    };
    uc::template(Some(&d))
}

#[cfg(test)]
#[allow(
    clippy::panic_in_result_fn,
    clippy::let_underscore_must_use,
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::too_many_lines,
    reason = "tests"
)]
mod tests;
