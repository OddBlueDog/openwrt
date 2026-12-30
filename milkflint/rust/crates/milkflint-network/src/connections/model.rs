//! conntrack.uc's reader and the plugin's filters, without input or output.
//!
//! Ownership is decided by the original source, as before:
//! - a router address: the router, outbound;
//! - inside the LAN (an inside prefix): that address, outbound, remote = the
//!   original destination;
//! - otherwise inbound: the owner is the reply source when it is inside and
//!   not the router (a port forward), else the router; remote = the
//!   original source.
//!
//! Loopback-to-loopback lines are counted but not listed. The kernel's
//! fixed layout is read the way conntrack.uc read it (split at `" src="`
//! and `" bytes="`, the original tuple at its first spaces), so a line the
//! kernel never writes still comes out as it did.
//!
//! Two differences, neither reachable from the kernel's text: a byte count
//! that isn't a number counts as 0 (ucode added NaN), and a port that isn't
//! one is null (ucode sent NaN).

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

use milkflint_core::inet::{self, Ip};
use milkflint_core::uc;
use milkflint_sys::uci::{Package, UciValue};
use serde::Serialize;
use serde_json::Value;

/// Lines read at most (then `partial`).
pub const MAX_LINES: usize = 16_384;
/// Rows when none are asked for.
pub const DEFAULT_ROWS: usize = 200;
/// Rows at most.
pub const MAX_ROWS: usize = 500;
/// The plugin sorted rows by `bytes × MAX_LINES + index` in a 64-bit
/// integer, so bytes were capped at `i64::MAX / MAX_LINES - 1`; rows past
/// the cap tie on it and go by index, as they did.
const KEY_CAP: i64 = 562_949_953_421_310;

/// `a.b.c.d/N` or `x::/N`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prefix {
    net: Ip,
    bits: usize,
}

impl Prefix {
    /// conntrack.uc's `prefix()`: `None` when either half isn't one (the
    /// length in plain digits, as `'' + int(n) == n` checked).
    pub fn parse(cidr: &str) -> Option<Self> {
        let mut parts = cidr.split('/');
        let (addr, len) = (parts.next()?, parts.next()?);
        if parts.next().is_some() {
            return None;
        }
        let net = inet::pton(addr)?;
        let plain = !len.is_empty()
            && len.bytes().all(|c| c.is_ascii_digit())
            && (len == "0" || !len.starts_with('0'));
        let bits: usize = plain.then(|| len.parse().ok()).flatten()?;
        (bits <= net.bytes().len().saturating_mul(8)).then_some(Self { net, bits })
    }

    fn holds(&self, a: &Ip) -> bool {
        let (net, a) = (self.net.bytes(), a.bytes());
        if net.len() != a.len() {
            return false;
        }
        let whole = self.bits / 8;
        if net.get(..whole) != a.get(..whole) {
            return false;
        }
        let left = u32::try_from(self.bits % 8).unwrap_or(0);
        if left == 0 {
            return true;
        }
        let mask = 0xff_u8.wrapping_shl(8_u32.saturating_sub(left));
        matches!((net.get(whole), a.get(whole)), (Some(n), Some(b)) if n & mask == b & mask)
    }
}

/// conntrack.uc's `inside()`: `addr` is in one of `list`.
pub fn inside(addr: &str, list: &[Prefix]) -> bool {
    inet::pton(addr).is_some_and(|a| list.iter().any(|p| p.holds(&a)))
}

/// Who is who: the router's addresses (canonical) and the inside prefixes.
#[derive(Debug, Clone, Default)]
pub struct Where {
    /// The router's own addresses, as [`inet::canonical`] writes them.
    pub router: HashSet<String>,
    /// The networks of the zones that don't masquerade, and `fe80::/10`.
    pub inside: Vec<Prefix>,
}

/// One connection, as the page lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Entry {
    /// `ipv4` or `ipv6`.
    pub l3: &'static str,
    /// The protocol's name.
    pub l4: String,
    /// TCP's (and others') state; none for UDP.
    pub state: Option<String>,
    /// The device's address, or `router`.
    pub owner: String,
    /// The other end.
    pub remote: Option<String>,
    /// The other end's port.
    pub rport: Option<i64>,
    /// The owner's port.
    pub lport: Option<i64>,
    /// What the owner sent.
    pub out_bytes: i64,
    /// What it received.
    pub in_bytes: i64,
    /// Sped past the firewall by the flow table.
    pub offloaded: bool,
    /// Started from outside.
    pub inbound: bool,
}

/// One owner's sums over every listed line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Owner {
    /// The device's address, or `router`.
    pub addr: String,
    /// Its connections.
    pub n: i64,
    /// `out + in`.
    pub bytes: i64,
    /// What it sent.
    pub out: i64,
    /// What it received.
    #[serde(rename = "in")]
    pub received: i64,
}

/// conntrack.uc's `parse()` result.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Parsed {
    /// Lines read (not empty ones).
    pub total: i64,
    /// Offloaded lines.
    pub offloaded: i64,
    /// IPv6 lines (the rest are IPv4).
    pub ipv6: i64,
    /// TCP lines.
    pub tcp: i64,
    /// UDP lines.
    pub udp: i64,
    /// The table had more than [`MAX_LINES`].
    pub partial: bool,
    /// The listed connections (none when not asked for).
    pub entries: Vec<Entry>,
    /// The owners, in the order they first appeared.
    pub owners: Vec<Owner>,
}

/// Bytes `start..start + len` of `s` (ucode's `substr`, clamped).
fn substr(s: &str, start: usize, len: Option<usize>) -> Cow<'_, str> {
    let b = s.as_bytes();
    let from = start.min(b.len());
    let to = len.map_or(b.len(), |l| from.saturating_add(l).min(b.len()));
    String::from_utf8_lossy(b.get(from..to).unwrap_or_default())
}

/// ucode's `+substr(field, 6)` for a `sport=`/`dport=` field (none is 0).
fn port(field: Option<&str>) -> Option<i64> {
    uc::to_number(&substr(field.unwrap_or_default(), 6, None)).as_i64()
}

/// ucode's `int(b)` for a `bytes=` piece: none is 0.
fn bytes(piece: Option<&str>) -> i64 {
    piece.map_or(0, |p| uc::int_text(p).unwrap_or(0))
}

fn is_loopback(a: &str, v6: bool) -> bool {
    if v6 {
        a == "::1"
    } else {
        a.as_bytes().starts_with(b"127.")
    }
}

/// Reads the table a line at a time.
#[derive(Debug)]
pub struct Reader<'w> {
    place: &'w Where,
    build: bool,
    out: Parsed,
    lines: usize,
    owner_at: HashMap<String, usize>,
    /// Per address text: its canonical form (IPv6 only).
    canon: HashMap<String, String>,
    /// Per address: 1 the router's, 2 inside, 0 outside, + 4 for loopback
    /// (worked out once, on the first line it was on).
    kind: HashMap<String, u8>,
}

impl<'w> Reader<'w> {
    /// A reader; with `build` false no entries are kept (the summary and
    /// owners are the same).
    pub fn new(place: &'w Where, build: bool) -> Self {
        Self {
            place,
            build,
            out: Parsed::default(),
            lines: 0,
            owner_at: HashMap::new(),
            canon: HashMap::new(),
            kind: HashMap::new(),
        }
    }

    fn canonical(&mut self, a: &str) -> String {
        if let Some(c) = self.canon.get(a) {
            return c.clone();
        }
        let c = inet::canonical(a);
        drop(self.canon.insert(a.to_owned(), c.clone()));
        c
    }

    /// The original destination from its `dst=B` field (canonical for
    /// IPv6); none without one.
    fn destination(&mut self, field: Option<&str>, v6: bool) -> Option<String> {
        let d = substr(field?, 4, None).into_owned();
        Some(if v6 { self.canonical(&d) } else { d })
    }

    /// The owner's place in the list, added when new.
    fn owner_index(&mut self, owner: &str) -> usize {
        if let Some(at) = self.owner_at.get(owner) {
            return *at;
        }
        let at = self.out.owners.len();
        self.out.owners.push(Owner {
            addr: owner.to_owned(),
            n: 0,
            bytes: 0,
            out: 0,
            received: 0,
        });
        let _: Option<usize> = self.owner_at.insert(owner.to_owned(), at);
        at
    }

    fn kind_of(&mut self, a: &str, v6: bool) -> u8 {
        if let Some(k) = self.kind.get(a) {
            return *k;
        }
        let place = if self.place.router.contains(a) {
            1
        } else if inside(a, &self.place.inside) {
            2
        } else {
            0
        };
        let k = place | if is_loopback(a, v6) { 4 } else { 0 };
        let _: Option<u8> = self.kind.insert(a.to_owned(), k);
        k
    }

    /// Takes the next line of `/proc/net/nf_conntrack` (without its
    /// newline). Returns `false` once [`MAX_LINES`] have been read: the
    /// table is partial if another line that isn't empty follows.
    pub fn line(&mut self, l: &str) -> bool {
        if l.is_empty() {
            return true;
        }
        if self.lines >= MAX_LINES {
            self.out.partial = true;
            return false;
        }
        self.lines = self.lines.saturating_add(1);
        self.read(l);
        true
    }

    #[allow(
        clippy::too_many_lines,
        clippy::many_single_char_names,
        reason = "conntrack.uc's loop body, kept in its order and names to compare"
    )]
    fn read(&mut self, l: &str) {
        let sums = &mut self.out;
        // the head with the l4 name: tcp and udp are most lines
        let (v6, mut l4): (bool, Option<&'static str>) = if l.starts_with("ipv4     2 udp  ") {
            (false, Some("udp"))
        } else if l.starts_with("ipv4     2 tcp  ") {
            (false, Some("tcp"))
        } else if l.starts_with("ipv6     10 udp ") {
            (true, Some("udp"))
        } else if l.starts_with("ipv6     10 tcp ") {
            (true, Some("tcp"))
        } else {
            // "ipv6 ..." sorts after "ipv5" and "ipv4 ..." before it
            (l > "ipv5", None)
        };
        match l4 {
            Some("udp") => sums.udp = sums.udp.saturating_add(1),
            Some(_) => sums.tcp = sums.tcp.saturating_add(1),
            None => {}
        }
        if v6 {
            sums.ipv6 = sums.ipv6.saturating_add(1);
        }
        let off = l.contains("OFFLOAD]");
        if off {
            sums.offloaded = sums.offloaded.saturating_add(1);
        }
        // [ head, original tuple, reply tuple ]; one tuple only: not listed
        let mut p = l.split(" src=");
        let (Some(head), Some(original), Some(reply)) = (p.next(), p.next(), p.next()) else {
            return;
        };
        let q: Vec<&str> = original
            .splitn(if self.build { 5 } else { 3 }, ' ')
            .collect();
        let raw_src = q.first().copied().unwrap_or_default();
        let s0 = if v6 {
            self.canonical(raw_src)
        } else {
            raw_src.to_owned()
        };
        let mut k = self.kind_of(&s0, v6);
        let mut d0: Option<String> = None;
        if k >= 4 {
            let d = self.destination(q.get(1).copied(), v6);
            if d.as_deref().is_some_and(|d| is_loopback(d, v6)) {
                return;
            }
            d0 = d;
            k = k.saturating_sub(4);
        }
        // int() reads the number up to the space; none without accounting
        let mut b = l.split(" bytes=").skip(1);
        let (mut ob, mut ib) = (bytes(b.next()), bytes(b.next()));
        let mut r: Vec<&str> = Vec::new();
        let mut inbound = false;
        let owner = if k == 1 {
            "router".to_owned()
        } else if k != 0 {
            s0.clone()
        } else {
            // from outside: a port forward's device, else the router's
            inbound = true;
            r = reply.splitn(4, ' ').collect();
            let raw_rs = r.first().copied().unwrap_or_default();
            let rs = if v6 {
                self.canonical(raw_rs)
            } else {
                raw_rs.to_owned()
            };
            let kr = self.kind_of(&rs, v6);
            std::mem::swap(&mut ob, &mut ib);
            if kr & 3 == 2 { rs } else { "router".to_owned() }
        };
        let at = self.owner_index(&owner);
        if let Some(d) = self.out.owners.get_mut(at) {
            d.n = d.n.saturating_add(1);
            d.out = d.out.saturating_add(ob);
            d.received = d.received.saturating_add(ib);
        }
        if !self.build {
            return;
        }

        // ports: tcp and udp always, sctp/dccp/udplite when the tuple has them
        let ports = l4.is_some() || q.get(2).is_some_and(|f| f.starts_with("sport="));
        let l4_name: String = l4.take().map_or_else(
            || uc::rtrim(&substr(l, if v6 { 12 } else { 11 }, Some(8))).to_owned(),
            str::to_owned,
        );
        let (remote, rport, lport) = if inbound {
            let (rport, lport) = if ports {
                (port(q.get(2).copied()), port(r.get(2).copied()))
            } else {
                (None, None)
            };
            (Some(s0), rport, lport)
        } else {
            let remote = d0.or_else(|| self.destination(q.get(1).copied(), v6));
            let (rport, lport) = if ports {
                (port(q.get(3).copied()), port(q.get(2).copied()))
            } else {
                (None, None)
            };
            (remote, rport, lport)
        };
        // the state: the upper-case word just before the first src= (udp has none)
        let state = (l4_name != "udp")
            .then(|| {
                let w = head.rfind(' ').map_or(0, |i| i.saturating_add(1));
                let upper = head.as_bytes().get(w).is_some_and(u8::is_ascii_uppercase);
                upper.then(|| head.get(w..).unwrap_or_default().to_owned())
            })
            .flatten();
        self.out.entries.push(Entry {
            l3: if v6 { "ipv6" } else { "ipv4" },
            l4: l4_name,
            state,
            owner,
            remote,
            rport,
            lport,
            out_bytes: ob,
            in_bytes: ib,
            offloaded: off,
            inbound,
        });
    }

    /// The result.
    pub fn finish(mut self) -> Parsed {
        for d in &mut self.out.owners {
            d.bytes = d.out.saturating_add(d.received);
        }
        self.out.total = i64::try_from(self.lines).unwrap_or(i64::MAX);
        self.out
    }
}

/// conntrack.uc's `parse(text, where, { entries: build })`.
pub fn parse(text: &str, place: &Where, build: bool) -> Parsed {
    let mut reader = Reader::new(place, build);
    for l in text.split('\n') {
        if !reader.line(l) {
            break;
        }
    }
    reader.finish()
}

/// IPv6 relay (`ra`, `ndp` or `dhcpv6` `'relay'` on a dhcp section): the
/// relay masters' interfaces, and whether any section relays. A master
/// section (`master '1'` with an interface) doesn't count as relaying.
pub fn relay_masters(dhcp: Option<&Package>) -> (HashSet<String>, bool) {
    let mut masters = HashSet::new();
    let mut relay = false;
    for (_, d) in dhcp.into_iter().flat_map(|p| p.of_type("dhcp")) {
        // ucode's `d.interface` is true for a list too (which then names
        // no master)
        let interface = match d.get("interface") {
            Some(UciValue::Single(s)) if !s.is_empty() => Some(Some(s.as_str())),
            Some(UciValue::List(_)) => Some(None),
            _ => None,
        };
        if let (Some("1"), Some(name)) = (d.get_str("master"), interface) {
            masters.extend(name.map(str::to_owned));
        } else if ["ra", "ndp", "dhcpv6"]
            .iter()
            .any(|o| d.get_str(o) == Some("relay"))
        {
            relay = true;
        }
    }
    (masters, relay)
}

/// The plugin's `inside_prefixes()` from `network.interface dump`.
///
/// The addresses and prefix assignments of the inside networks (`nets`),
/// with relay the masters' IPv6 addresses (the devices are on-link there),
/// and `fe80::/10`. A prefix that doesn't parse is left out.
pub fn inside_prefixes<S: std::hash::BuildHasher>(
    nets: &HashSet<String, S>,
    masters: &HashSet<String, S>,
    relay: bool,
    dump: Option<&Value>,
) -> Vec<Prefix> {
    let mut out: Vec<Option<Prefix>> = vec![Prefix::parse("fe80::/10")];
    let interfaces = dump
        .and_then(|d| d.get("interface"))
        .and_then(Value::as_array);
    let of = |list: Option<&Value>| -> Vec<Option<Prefix>> {
        list.and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|a| a.is_object())
            .map(|a| {
                Prefix::parse(&format!(
                    "{}/{}",
                    uc::template(a.get("address")),
                    uc::template(a.get("mask"))
                ))
            })
            .collect()
    };
    for i in interfaces.into_iter().flatten() {
        let name = i.get("interface").and_then(Value::as_str).unwrap_or("null");
        if relay && masters.contains(name) {
            out.extend(of(i.get("ipv6-address")));
        }
        if !nets.contains(name) {
            continue;
        }
        for list in ["ipv4-address", "ipv6-address", "ipv6-prefix-assignment"] {
            out.extend(of(i.get(list)));
        }
    }
    out.into_iter().flatten().collect()
}

/// A search word: its text (lower case, as bytes: cut at 64 bytes like
/// ucode's `substr`) and the owners it names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Term {
    text: Vec<u8>,
    owners: HashSet<String>,
}

/// An owner from the page: `router`, or a valid address (canonical);
/// `None` for anything else.
fn owner_arg(v: &Value) -> Option<String> {
    match v.as_str()? {
        "router" => Some("router".to_owned()),
        a => inet::pton(a).map(|ip| inet::ntop(&ip)),
    }
}

/// The plugin's `search_terms()`: up to 8 words, each with up to 64
/// owners; a word that isn't `{ text: string }` or is blank is left out;
/// `None` for no search.
pub fn search_terms(v: Option<&Value>) -> Option<Vec<Term>> {
    let mut out = Vec::new();
    for w in v?.as_array()? {
        if out.len() >= 8 {
            break;
        }
        let Some(text) = w
            .as_object()
            .and_then(|o| o.get("text"))
            .and_then(Value::as_str)
        else {
            continue;
        };
        let cut = text.as_bytes().get(..64).unwrap_or(text.as_bytes());
        let mut word: &[u8] = cut;
        while let [first, rest @ ..] = word
            && matches!(first, b' ' | b'\t' | b'\r' | b'\n')
        {
            word = rest;
        }
        while let [rest @ .., last] = word
            && matches!(last, b' ' | b'\t' | b'\r' | b'\n')
        {
            word = rest;
        }
        if word.is_empty() {
            continue;
        }
        let mut owners = HashSet::new();
        // up to 64 accepted, repeats counted (as the plugin's n)
        let mut n = 0_usize;
        let list = w.get("owners").and_then(Value::as_array);
        for a in list.into_iter().flatten() {
            if n >= 64 {
                break;
            }
            if let Some(o) = owner_arg(a) {
                let _: bool = owners.insert(o);
                n = n.saturating_add(1);
            }
        }
        out.push(Term {
            text: word.to_ascii_lowercase(),
            owners,
        });
    }
    (!out.is_empty()).then_some(out)
}

/// The plugin's `wanted()`: the owners to keep, `None` for no filter.
pub fn wanted(v: Option<&Value>) -> Option<HashSet<String>> {
    Some(v?.as_array()?.iter().filter_map(owner_arg).collect())
}

/// The plugin's `clamp_rows()`.
pub fn clamp_rows(v: Option<i64>) -> usize {
    v.map_or(DEFAULT_ROWS, |n| {
        usize::try_from(n.clamp(0, 500)).unwrap_or(DEFAULT_ROWS)
    })
}

/// A connection as the page's search reads it, lower case: the same text as
/// `connSearchText()` in `ui/src/features/lan/connections.ts`.
pub fn search_text(e: &Entry) -> Vec<u8> {
    let state = e
        .state
        .as_deref()
        .map_or_else(String::new, |s| s.to_ascii_lowercase().replace('_', " "));
    let remote = e.remote.as_deref().unwrap_or("null");
    let remote = match e.rport {
        None => remote.to_owned(),
        Some(p) if e.l3 == "ipv6" => format!("[{remote}]:{p}"),
        Some(p) => format!("{remote}:{p}"),
    };
    format!(
        "{} {} {} {} {} {} {} {}",
        e.l3,
        e.l4,
        state,
        if e.inbound { "inbound" } else { "" },
        if e.offloaded { "offloaded" } else { "" },
        e.owner,
        remote,
        e.lport.map_or_else(String::new, |p| p.to_string()),
    )
    .into_bytes()
    .to_ascii_lowercase()
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    needle.is_empty() || hay.windows(needle.len()).any(|w| w == needle)
}

/// The plugin's `found()`: every word is in the text or names the owner.
pub fn found(e: &Entry, terms: &[Term]) -> bool {
    let t = search_text(e);
    terms
        .iter()
        .all(|w| contains(&t, &w.text) || w.owners.contains(&e.owner))
}

/// The rows to show: the entries kept by the filters, busiest first (ties:
/// the later line first), at most `rows`; and how many were kept.
pub fn pick(entries: &[Entry], keep: impl Fn(&Entry) -> bool, rows: usize) -> (Vec<&Entry>, usize) {
    let mut keys: Vec<(i64, usize)> = entries
        .iter()
        .enumerate()
        .filter(|(_, e)| keep(e))
        .map(|(i, e)| (e.out_bytes.saturating_add(e.in_bytes).min(KEY_CAP), i))
        .collect();
    let matched = keys.len();
    keys.sort_unstable_by(|a, b| b.cmp(a));
    keys.truncate(rows);
    let shown = keys.iter().filter_map(|(_, i)| entries.get(*i)).collect();
    (shown, matched)
}

#[cfg(test)]
#[allow(
    clippy::panic_in_result_fn,
    clippy::let_underscore_must_use,
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    reason = "tests"
)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use serde_json::json;

    /// The fixture the connections check reads (every line
    /// shape the kernel writes).
    const FIXTURE: &str = include_str!("testdata/conntrack-fixture.txt");

    fn place() -> Where {
        Where {
            router: ["198.51.100.2", "192.168.1.1"]
                .into_iter()
                .map(str::to_owned)
                .collect(),
            inside: [
                "192.168.1.0/24",
                "192.168.2.0/24",
                "2001:db8::/32",
                "fe80::/10",
            ]
            .into_iter()
            .filter_map(Prefix::parse)
            .collect(),
        }
    }

    fn one(line: &str) -> Entry {
        parse(line, &place(), true).entries.remove(0)
    }

    fn ports(e: &Entry) -> String {
        let p = |v: Option<i64>| v.map_or_else(|| "null".to_owned(), |n| n.to_string());
        format!("{}>{}", p(e.lport), p(e.rport))
    }

    // the checks of conntrack.uc's
    // parse(), prefix() and canonical() (inet's tests): all of them, here
    // since the ucode went
    #[test]
    #[allow(clippy::many_single_char_names, reason = "the shell test's names")]
    fn the_fixture() {
        let r = parse(FIXTURE, &place(), true);
        let e = &r.entries;
        assert_eq!(r.total, 12);
        assert_eq!(e.len(), 11, "the loopback line is left out");
        assert_eq!((r.total - r.ipv6, r.ipv6), (10, 2));
        assert_eq!(r.offloaded, 2);
        assert!(!r.partial);
        assert_eq!((r.tcp, r.udp, r.total - r.tcp - r.udp), (6, 5, 1));

        assert_eq!(e[0].owner, "192.168.1.37");
        assert_eq!(e[0].remote.as_deref(), Some("142.250.180.14"));
        assert_eq!(ports(&e[0]), "51234>443");
        assert_eq!((e[0].out_bytes, e[0].in_bytes), (1500, 9000));
        assert_eq!(e[0].state.as_deref(), Some("ESTABLISHED"));
        assert!(!e[0].inbound);

        assert_eq!(e[1].owner, "192.168.1.37");
        assert_eq!(e[1].remote.as_deref(), Some("151.101.1.1"));
        assert_eq!(e[1].rport, Some(443));
        assert!(e[1].offloaded);
        assert_eq!(
            e[1].state, None,
            "an offloaded line has no timeout or state"
        );
        assert_eq!((e[1].out_bytes, e[1].in_bytes), (600, 3000));

        assert_eq!(
            (e[2].owner.as_str(), e[2].l4.as_str()),
            ("192.168.1.37", "udp")
        );
        assert!(e[2].offloaded);
        assert_eq!(e[2].remote.as_deref(), Some("1.1.1.1"));

        assert_eq!(e[3].owner, "2001:db8::5");
        assert_eq!(e[3].remote.as_deref(), Some("2a00:1450:4009:820::200e"));
        assert_eq!(
            (e[3].l3, e[3].state.as_deref()),
            ("ipv6", Some("ESTABLISHED"))
        );

        assert_eq!(
            (e[4].owner.as_str(), e[4].l4.as_str()),
            ("192.168.1.37", "icmp")
        );
        assert_eq!(ports(&e[4]), "null>null");

        assert_eq!(e[5].owner, "192.168.1.50", "a port forward's device");
        assert_eq!(e[5].remote.as_deref(), Some("203.0.113.9"));
        assert!(e[5].inbound);
        assert_eq!((e[5].out_bytes, e[5].in_bytes), (8100, 700));
        assert_eq!(ports(&e[5]), "80>40000");

        assert_eq!(e[6].owner, "router");
        assert!(!e[6].inbound);
        assert_eq!(
            (e[6].remote.as_deref(), e[6].rport),
            (Some("9.9.9.9"), Some(853))
        );

        assert_eq!(
            (e[7].owner.as_str(), e[7].inbound),
            ("router", true),
            "WireGuard"
        );
        assert_eq!(e[7].remote.as_deref(), Some("203.0.113.9"));

        assert_eq!(e[8].owner, "192.168.1.37", "intercepted DNS");
        assert_eq!(
            (e[8].remote.as_deref(), e[8].rport),
            (Some("8.8.8.8"), Some(53))
        );
        assert!(!e[8].inbound);

        assert_eq!(e[9].owner, "192.168.1.37", "LAN to guest");
        assert_eq!(e[9].remote.as_deref(), Some("192.168.2.10"), "LAN to guest");

        assert_eq!(e[10].owner, "fe80::1");
        assert_eq!(e[10].remote.as_deref(), Some("ff02::fb"));
        assert_eq!(ports(&e[10]), "5353>5353");

        let o = |a: &str| r.owners.iter().find(|d| d.addr == a).unwrap();
        assert_eq!(r.owners.len(), 5);
        let d = o("192.168.1.37");
        assert_eq!((d.n, d.out, d.received, d.bytes), (6, 6654, 16204, 22858));
        let d = o("router");
        assert_eq!((d.n, d.out, d.received), (2, 900, 1200));
        let d = o("192.168.1.50");
        assert_eq!((d.n, d.out, d.received), (1, 8100, 700));
        assert_eq!(o("2001:db8::5").n, 1);
        assert_eq!(r.owners.iter().map(|d| d.n).sum::<i64>(), 11);
        let order: Vec<&str> = r.owners.iter().map(|d| d.addr.as_str()).collect();
        assert_eq!(
            order,
            [
                "192.168.1.37",
                "2001:db8::5",
                "192.168.1.50",
                "router",
                "fe80::1"
            ],
            "first seen first"
        );

        let s = parse(FIXTURE, &place(), false);
        assert_eq!(s.entries, []);
        let mut summary = r.clone();
        summary.entries.clear();
        assert_eq!(s, summary, "entries false: the same summary and owners");
    }

    #[test]
    fn other_line_shapes() {
        let syn2 = one(
            "ipv4     2 tcp      6 119 SYN_SENT2 src=192.168.1.37 dst=1.2.3.4 sport=1000 dport=80 packets=1 bytes=60 src=1.2.3.4 dst=198.51.100.2 sport=80 dport=1000 packets=0 bytes=0 mark=0 zone=0 use=2",
        );
        assert_eq!(syn2.state.as_deref(), Some("SYN_SENT2"));
        let close = one(
            "ipv4     2 tcp      6 9 CLOSE src=192.168.1.37 dst=1.2.3.4 sport=1001 dport=80 packets=5 bytes=300 src=1.2.3.4 dst=198.51.100.2 sport=80 dport=1001 packets=4 bytes=400 [ASSURED] mark=0 zone=0 use=2",
        );
        assert_eq!(close.state.as_deref(), Some("CLOSE"));
        let hw = parse(
            "ipv4     2 tcp      6 src=192.168.1.37 dst=1.2.3.4 sport=1002 dport=443 packets=4 bytes=600 src=1.2.3.4 dst=198.51.100.2 sport=443 dport=1002 packets=5 bytes=3000 [HW_OFFLOAD] mark=0 zone=0 use=3",
            &place(),
            true,
        );
        assert_eq!(hw.offloaded, 1);
        assert!(hw.entries[0].offloaded);
        assert_eq!(hw.entries[0].state, None, "[HW_OFFLOAD]: no state");
        let gre = one(
            "ipv4     2 gre      47 179 src=192.168.1.37 dst=5.6.7.8 srckey=0x0 dstkey=0x0 packets=3 bytes=200 src=5.6.7.8 dst=198.51.100.2 srckey=0x0 dstkey=0x0 packets=2 bytes=100 [ASSURED] mark=0 zone=0 use=2",
        );
        assert_eq!(
            (
                gre.l4.as_str(),
                gre.remote.as_deref(),
                ports(&gre),
                gre.out_bytes,
                gre.in_bytes
            ),
            ("gre", Some("5.6.7.8"), "null>null".to_owned(), 200, 100)
        );
        let icmp6 = one(
            "ipv6     10 icmpv6   58 29 src=2001:0db8:0000:0000:0000:0000:0000:0005 dst=2a00:1450:4009:0820:0000:0000:0000:200e type=128 code=0 id=7 packets=1 bytes=104 src=2a00:1450:4009:0820:0000:0000:0000:200e dst=2001:0db8:0000:0000:0000:0000:0000:0005 type=129 code=0 id=7 packets=1 bytes=104 mark=0 zone=0 use=2",
        );
        assert_eq!(
            (icmp6.l4.as_str(), icmp6.owner.as_str(), ports(&icmp6)),
            ("icmpv6", "2001:db8::5", "null>null".to_owned())
        );
        assert_eq!(icmp6.remote.as_deref(), Some("2a00:1450:4009:820::200e"));
        let noacct = one(
            "ipv4     2 udp      17 29 src=192.168.1.37 dst=8.8.4.4 sport=5000 dport=53 src=8.8.4.4 dst=198.51.100.2 sport=53 dport=5000 mark=0 zone=0 use=2",
        );
        assert_eq!(
            (noacct.out_bytes, noacct.in_bytes, ports(&noacct)),
            (0, 0, "5000>53".to_owned())
        );
        let big = one(
            "ipv4     2 tcp      6 7407 ESTABLISHED src=192.168.1.37 dst=1.2.3.4 sport=1003 dport=443 packets=9 bytes=123456789012 src=1.2.3.4 dst=198.51.100.2 sport=443 dport=1003 packets=9 bytes=98765432109876 [ASSURED] mark=0 zone=0 use=2",
        );
        assert_eq!(
            (big.out_bytes, big.in_bytes),
            (123_456_789_012, 98_765_432_109_876)
        );
        let half = parse(
            "ipv4     2 udp      17 29 src=192.168.1.37 dst=8.8.4.4 sport=5000 dport=53 packets=1 bytes=70 mark=0 zone=0 use=2",
            &place(),
            true,
        );
        assert_eq!(
            (half.total, half.entries.len(), half.owners.len()),
            (1, 0, 0)
        );
        let lo6 = "ipv6     10 udp      17 29 src=0000:0000:0000:0000:0000:0000:0000:0001 dst=0000:0000:0000:0000:0000:0000:0000:0001 sport=4000 dport=53 packets=1 bytes=70 src=0000:0000:0000:0000:0000:0000:0000:0001 dst=0000:0000:0000:0000:0000:0000:0000:0001 sport=53 dport=4000 packets=1 bytes=90 mark=0 zone=0 use=2";
        let p = parse(lo6, &place(), true);
        assert_eq!((p.total, p.ipv6, p.entries.len()), (1, 1, 0));
        let p = parse(lo6, &place(), false);
        assert_eq!(
            (p.total, p.owners.len()),
            (1, 0),
            "ipv6 loopback, entries false: no owner either"
        );
        let lo4 = parse(
            "ipv4     2 udp      17 29 src=127.0.0.1 dst=127.0.0.1 sport=40000 dport=53 packets=1 bytes=70 src=127.0.0.1 dst=127.0.0.1 sport=53 dport=40000 packets=1 bytes=90 mark=0 zone=0 use=2",
            &place(),
            false,
        );
        assert_eq!(
            (lo4.total, lo4.owners.len()),
            (1, 0),
            "ipv4 loopback, entries false: no owner either"
        );
        let lo_out = one(
            "ipv4     2 tcp      6 7407 ESTABLISHED src=127.0.0.1 dst=192.168.1.37 sport=1004 dport=22 packets=1 bytes=60 src=192.168.1.37 dst=127.0.0.1 sport=22 dport=1004 packets=1 bytes=60 [ASSURED] mark=0 zone=0 use=2",
        );
        assert_eq!(
            (lo_out.owner.as_str(), lo_out.remote.as_deref()),
            ("192.168.1.37", Some("127.0.0.1")),
            "127.x to a device is listed"
        );
        assert_eq!(parse("", &place(), true), Parsed::default());
    }

    #[test]
    fn the_line_limit() {
        assert_eq!(MAX_LINES, 16_384, "the plugin's row sort keys on it");
        let first = FIXTURE.lines().next().unwrap();
        let big = vec![first; 16_400].join("\n");
        let r = parse(&big, &place(), true);
        assert!(r.partial);
        assert_eq!((r.total, r.entries.len()), (16_384, 16_384));
        let exact = format!("{}\n", vec![first; 16_384].join("\n"));
        assert!(!parse(&exact, &place(), false).partial);
        let gaps = format!("{}\n\n\n", vec![first; 16_384].join("\n\n"));
        let r = parse(&gaps, &place(), false);
        assert_eq!(
            (r.partial, r.total),
            (false, 16_384),
            "empty lines don't count"
        );
    }

    #[test]
    fn prefixes() {
        assert_eq!(Prefix::parse("nonsense"), None);
        for bad in [
            "192.168.1.0/33",
            "192.168.1.0/",
            "192.168.1.0/ 24",
            "192.168.1.0/NaN",
            "192.168.1.0/024",
            "192.168.1.0/+24",
            "192.168.1.0/24/1",
            "fd00::/129",
        ] {
            assert_eq!(Prefix::parse(bad), None, "{bad}");
        }
        for (good, bits) in [
            ("192.168.1.0/24", 24),
            ("10.0.0.0/0", 0),
            ("10.0.0.0/8", 8),
            ("fd00::/128", 128),
        ] {
            assert_eq!(Prefix::parse(good).map(|p| p.bits), Some(bits), "{good}");
        }
        let list: Vec<Prefix> = ["10.1.0.0/17", "fe80::/10"]
            .into_iter()
            .filter_map(Prefix::parse)
            .collect();
        assert!(inside("10.1.127.255", &list));
        assert!(!inside("10.1.128.0", &list));
        assert!(inside("febf::1", &list));
        assert!(!inside("fec0::1", &list));
        assert!(!inside("junk", &list));
        assert!(inside("1.2.3.4", &[Prefix::parse("0.0.0.0/0").unwrap()]));
        assert!(!inside("::1", &[Prefix::parse("0.0.0.0/0").unwrap()]));
    }

    #[test]
    fn arguments() {
        assert_eq!(clamp_rows(None), 200);
        assert_eq!(clamp_rows(Some(-5)), 0);
        assert_eq!(clamp_rows(Some(9999)), 500);
        assert_eq!(clamp_rows(Some(1)), 1);
        let w = wanted(Some(&json!([
            "router",
            "192.168.1.999",
            "x",
            5,
            "2001:0db8::5"
        ])))
        .unwrap();
        assert_eq!(
            w,
            ["router", "2001:db8::5"]
                .into_iter()
                .map(str::to_owned)
                .collect()
        );
        assert_eq!(wanted(None), None);
        assert_eq!(
            search_terms(Some(
                &json!([5, {"text": 7}, {"text": ""}, {"owners": ["router"]}])
            )),
            None
        );
        let t = search_terms(Some(&json!([{"text": "  UDP "}]))).unwrap();
        assert_eq!(t[0].text, b"udp");
        let nine = json!([{"text": "a"}, {"text": "b"}, {"text": "c"}, {"text": "d"}, {"text": "e"}, {"text": "f"}, {"text": "g"}, {"text": "h"}, {"text": "i"}]);
        assert_eq!(search_terms(Some(&nine)).unwrap().len(), 8);
        let long = "x".repeat(70) + "y";
        assert_eq!(
            search_terms(Some(&json!([{ "text": long }]))).unwrap()[0]
                .text
                .len(),
            64
        );
        let many: Vec<String> = (0..70).map(|i| format!("10.0.0.{i}")).collect();
        let t = search_terms(Some(&json!([{ "text": "z", "owners": many }]))).unwrap();
        assert_eq!(t[0].owners.len(), 64);
        let repeats: Vec<&str> = std::iter::repeat_n("router", 64)
            .chain(["10.0.0.1"])
            .collect();
        let t = search_terms(Some(&json!([{ "text": "z", "owners": repeats }]))).unwrap();
        assert_eq!(t[0].owners.len(), 1, "repeats count toward the 64");
        let some = json!([{ "text": "z", "owners": ["nobody", 5, "10.0.0.1"] }]);
        let t = search_terms(Some(&some)).unwrap();
        assert_eq!(t[0].owners, ["10.0.0.1".to_owned()].into());
    }

    #[test]
    fn who_relays_ipv6_and_from_where() {
        let of = |text: &str| relay_masters(Package::parse("dhcp", text).ok().as_ref());
        let (masters, relay) = of(
            "config dhcp 'wan6'\n\toption interface 'wan6'\n\toption master '1'\n\
             \toption ra 'relay'\nconfig dhcp 'lan'\n\toption interface 'lan'\n\toption ndp 'relay'\n",
        );
        assert_eq!((masters, relay), (["wan6".to_owned()].into(), true));
        // a master that names its networks as a list names none, but relays
        // for nobody by itself either
        let (masters, relay) = of(
            "config dhcp 'wan6'\n\tlist interface 'wan6'\n\toption master '1'\n\
             \toption ra 'relay'\n",
        );
        assert_eq!((masters.len(), relay), (0, false));
        // one of no network is no master
        for interface in ["", "\toption interface ''\n"] {
            let text =
                format!("config dhcp 'x'\n{interface}\toption master '1'\n\toption ra 'relay'\n");
            let (masters, relay) = of(&text);
            assert_eq!((masters.len(), relay), (0, true), "{interface}");
        }
        assert!(!relay_masters(None).1);
    }

    #[test]
    fn search_text_is_the_pages() {
        let r = parse(FIXTURE, &place(), true);
        let t = |i: usize| String::from_utf8(search_text(&r.entries[i])).unwrap();
        assert_eq!(
            t(0),
            "ipv4 tcp established   192.168.1.37 142.250.180.14:443 51234"
        );
        assert_eq!(
            t(1),
            "ipv4 tcp   offloaded 192.168.1.37 151.101.1.1:443 51300"
        );
        assert_eq!(
            t(3),
            "ipv6 tcp established   2001:db8::5 [2a00:1450:4009:820::200e]:443 63429"
        );
        assert_eq!(t(4), "ipv4 icmp    192.168.1.37 1.1.1.1 ");
        assert_eq!(
            t(5),
            "ipv4 tcp established inbound  192.168.1.50 203.0.113.9:40000 80"
        );
        let terms = search_terms(Some(&json!([{"text": "udp"}, {"text": "52009"}]))).unwrap();
        let hits: Vec<usize> = (0..r.entries.len())
            .filter(|i| found(&r.entries[*i], &terms))
            .collect();
        assert_eq!(hits, [2]);
        let named = search_terms(Some(
            &json!([{"text": "zzname", "owners": ["192.168.1.50"]}]),
        ))
        .unwrap();
        assert!(found(&r.entries[5], &named));
        assert!(!found(&r.entries[0], &named));
    }

    #[test]
    fn rows_busiest_first_later_lines_first_on_ties() {
        let r = parse(FIXTURE, &place(), true);
        let (shown, matched) = pick(&r.entries, |_| true, 3);
        assert_eq!(matched, 11);
        let sums: Vec<i64> = shown.iter().map(|e| e.out_bytes + e.in_bytes).collect();
        assert_eq!(sums, [10_500, 8800, 6000]);
        let twin = format!("{FIXTURE}\n{}", FIXTURE.lines().next().unwrap());
        let r = parse(&twin, &place(), true);
        let (shown, _) = pick(&r.entries, |_| true, 1);
        assert!(
            std::ptr::eq(shown[0], &raw const r.entries[11]),
            "of two equal rows the later is first"
        );
        let (none, matched) = pick(&r.entries, |e| e.l3 == "ipv6", 0);
        assert_eq!((none.len(), matched), (0, 2));
    }

    #[test]
    fn relay_and_the_dump() {
        let dhcp = Package::parse(
            "dhcp",
            "config dhcp 'lan'\n\toption interface 'lan'\n\toption ra 'relay'\n\
             config dhcp 'wan6'\n\toption interface 'wan6'\n\toption master '1'\n\toption ra 'relay'\n",
        )
        .unwrap();
        let (masters, relay) = relay_masters(Some(&dhcp));
        assert!(relay);
        assert_eq!(masters, std::iter::once("wan6".to_owned()).collect());
        let only_master = Package::parse(
            "dhcp",
            "config dhcp 'wan6'\n\toption interface 'wan6'\n\toption master '1'\n\toption ra 'relay'\n",
        )
        .unwrap();
        assert!(
            !relay_masters(Some(&only_master)).1,
            "a master doesn't relay itself"
        );
        assert_eq!(relay_masters(None), (HashSet::new(), false));

        let dump = json!({ "interface": [
            { "interface": "lan",
              "ipv4-address": [ { "address": "192.168.1.1", "mask": 24 } ],
              "ipv6-address": [],
              "ipv6-prefix-assignment": [ { "address": "fd00:1::", "mask": 64, "local-address": { "address": "fd00:1::1", "mask": 64 } } ] },
            { "interface": "wan", "ipv4-address": [ { "address": "10.0.2.15", "mask": 24 } ] },
            { "interface": "wan6", "ipv6-address": [ { "address": "fec0::15", "mask": 64 } ] },
            { "interface": "odd", "ipv4-address": [ "x", { "address": "10.9.0.1" }, { "address": "10.9.0.1", "mask": 24.0 } ] }
        ] });
        let nets: HashSet<String> = ["lan", "odd"].into_iter().map(str::to_owned).collect();
        let list = inside_prefixes(&nets, &masters, true, Some(&dump));
        assert!(inside("192.168.1.200", &list));
        assert!(inside("fd00:1::77", &list));
        assert!(inside("fec0::77", &list), "relay: the master's prefix");
        assert!(inside("fe80::1", &list));
        assert!(!inside("10.0.2.77", &list), "the WAN isn't inside");
        assert!(
            inside("10.9.0.77", &list),
            "a whole double mask reads as its integer"
        );
        assert_eq!(list.len(), 5);
        let no_relay = inside_prefixes(&nets, &masters, false, Some(&dump));
        assert!(!inside("fec0::77", &no_relay));
        assert_eq!(inside_prefixes(&nets, &masters, true, None).len(), 1);
    }

    proptest! {
        #[test]
        fn any_text_never_panics(lines in prop::collection::vec("[ -~]{0,120}", 0..20)) {
            let text = lines.join("\n");
            let _ = parse(&text, &place(), true);
            let _ = parse(&text, &place(), false);
        }

        #[test]
        fn shaped_lines_never_panic(
            head in "(ipv4     2 |ipv6     10 )(tcp|udp|icmp|gre)[ a-zA-Z0-9_]{0,20}",
            a in "[0-9a-f.:]{0,40}",
            b in "[0-9a-f.:]{0,40}",
            rest in "[ a-z=0-9]{0,40}",
        ) {
            let line = format!("{head} src={a} dst={b} {rest} src={b} dst={a} {rest}");
            let r = parse(&line, &place(), true);
            prop_assert_eq!(r.total, 1);
            prop_assert!(r.entries.len() <= 1);
        }
    }
}
