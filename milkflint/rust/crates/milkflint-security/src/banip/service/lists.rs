//! The allowlist and blocklist: read, written whole or an entry at a time
//! (the file and the loaded sets at once), an address unblocked or always
//! allowed. Blocklist entries that would reach what the household needs
//! (this browser, the router's networks, its gateway, DNS and time servers,
//! its package feeds) are refused.

use std::collections::HashMap;
use std::sync::Arc;

use indexmap::IndexMap;
use milkflint_core::inet::{self, Ip};
use milkflint_core::names;
use milkflint_sys::dns_path::bootstrap_servers;
use milkflint_sys::uci::UciValue;
use milkflint_sys::{Cmd, Runner};
use milkflint_ubus::{Bus, Call};
use serde_json::{Value, json};

use super::{ALLOWLIST, BLOCKLIST, Banip, Conf, DIR, PROTECTED, REPLY, fail, ok, str_max, with};
use crate::banip::model::lists::{self, Entry, Kind};
use crate::banip::model::uc;
use crate::banip::wire;

const REASONS_MAX: usize = 50;

/// Whether a MAC (with optional `/0`-`/48` prefix) covers `target`.
fn mac_matches(spec: &str, target: &str) -> bool {
    let (base, bits) = match spec.split_once('/') {
        Some((m, b)) => (m, b.parse::<u32>().unwrap_or(48).min(48)),
        None => (spec, 48),
    };
    let to_u64 = |m: &str| {
        names::parse_mac(m).map(|b| {
            b.into_iter()
                .fold(0_u64, |acc, byte| (acc << 8) | u64::from(byte))
        })
    };
    let (Some(a), Some(b)) = (to_u64(base), to_u64(target)) else {
        return base == target;
    };
    let shift = 48_u32.saturating_sub(bits);
    (a >> shift) == (b >> shift)
}

/// The file of `allowlist` or `blocklist`.
pub(super) fn list_path(list: Option<&str>) -> Option<&'static str> {
    match list {
        Some("allowlist") => Some(ALLOWLIST),
        Some("blocklist") => Some(BLOCKLIST),
        _ => None,
    }
}

/// `host_of(u)`: the host of a server's address (`9.9.9.9:53`,
/// `https://dns.quad9.net/dns-query`, `[2620:fe::fe]`).
pub(super) fn host_of(u: &str) -> Option<String> {
    let scheme = u.find("://").filter(|i| {
        *i > 0
            && u.get(..*i).is_some_and(|s| {
                s.bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'+')
            })
    });
    let s = scheme.map_or(u, |i| u.get(i.saturating_add(3)..).unwrap_or_default());
    if let Some(rest) = s.strip_prefix('[') {
        let n = rest
            .bytes()
            .take_while(|c| c.is_ascii_hexdigit() || *c == b':')
            .count();
        return (n > 0 && rest.as_bytes().get(n) == Some(&b']'))
            .then(|| rest.get(..n).unwrap_or_default().to_owned());
    }
    let host = s.split('/').next().unwrap_or_default();
    let mut host = host.rsplit('@').next().unwrap_or_default();
    if host.contains(':') && inet::pton(host).is_none() {
        host = host.split(':').next().unwrap_or_default();
    }
    Some(host.to_owned())
}

/// `^ *[0-9]+: ([0-9A-F]+):([0-9A-F]{4}) ([0-9A-F]+):[0-9A-F]{4} 01 `: an
/// established connection's local port (hex) and remote address (hex).
fn tcp_line(l: &str) -> Option<(&str, &str)> {
    let l = uc::c_str(l).trim_start_matches(' ');
    let (n, rest) = l.split_once(": ")?;
    let hexu = |s: &str| {
        !s.is_empty()
            && s.bytes()
                .all(|c| c.is_ascii_digit() || (b'A'..=b'F').contains(&c))
    };
    let (local, rest) = rest.split_once(' ')?;
    let (laddr, lport) = local.split_once(':')?;
    let (remote, rest) = rest.split_once(' ')?;
    let (raddr, rport) = remote.split_once(':')?;
    let state = rest.strip_prefix("01 ");
    (names::digits(n)
        && hexu(laddr)
        && hexu(lport)
        && lport.len() == 4
        && hexu(raddr)
        && hexu(rport)
        && rport.len() == 4
        && state.is_some())
    .then_some((lport, raddr))
}

fn hex2(h: &str, at: usize) -> Option<u8> {
    u8::from_str_radix(h.get(at..at.saturating_add(2))?, 16).ok()
}

/// A remote address from `/proc/net/tcp{,6}` (an IPv4-mapped one as IPv4).
fn hex_addr(h: &str) -> Option<String> {
    // each 32-bit word's bytes the other way around
    let bytes = |words: usize| -> Option<Vec<u8>> {
        (0..words)
            .flat_map(|w| [6, 4, 2, 0].map(|at| w.saturating_mul(8).saturating_add(at)))
            .map(|at| hex2(h, at))
            .collect()
    };
    if h.len() == 8 {
        let b = <[u8; 4]>::try_from(bytes(1)?).ok()?;
        return Some(inet::ntop(&Ip::V4(b)));
    }
    let b = <[u8; 16]>::try_from(bytes(4)?).ok()?;
    if let [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xff, 0xff, w, x, y, z] = b {
        return Some(inet::ntop(&Ip::V4([w, x, y, z])));
    }
    Some(inet::ntop(&Ip::V6(b)))
}

impl<R: Runner + 'static> Banip<R> {
    /// `web_clients(c)`: the devices with the router's pages open now.
    fn web_clients(&self, conf: &Conf) -> Vec<String> {
        let mut ports: Vec<String> = Vec::new();
        for o in ["listen_http", "listen_https"] {
            for l in conf.list("uhttpd", "main", o) {
                let Some(p) = l
                    .rsplit_once(':')
                    .map(|(_, p)| p)
                    .filter(|p| names::digits(p))
                else {
                    continue;
                };
                let n = milkflint_core::uc::to_number(p).as_i64().unwrap_or(0);
                ports.push(format!("{n:04X}"));
            }
        }
        if ports.is_empty() {
            ports = vec!["0050".into(), "01BB".into()];
        }
        let mut out = Vec::new();
        for f in ["/proc/net/tcp", "/proc/net/tcp6"] {
            for l in self.root.read_lossy(f).unwrap_or_default().split('\n') {
                let Some((port, raddr)) = tcp_line(l) else {
                    continue;
                };
                if !ports.iter().any(|p| p == port) {
                    continue;
                }
                if let Some(a) = hex_addr(raddr).filter(|a| !a.starts_with("127.") && a != "::1") {
                    out.push(a);
                }
            }
        }
        uc::uniq(out)
    }

    /// `macs_of(addrs)`: their MACs, from the neighbour tables.
    async fn macs_of(&self, addrs: &[String]) -> HashMap<String, String> {
        let arp = self.root.read_lossy("/proc/net/arp").unwrap_or_default();
        let neigh = self
            .cmd(Cmd::new("/sbin/ip").args(["-6", "neigh", "show"]))
            .await;
        let v4 = arp.lines().filter_map(|l| {
            let f = uc::split_blank(l);
            Some((*f.first()?, *f.get(3)?))
        });
        let v6 = neigh.lines().filter_map(|l| {
            let mut words = l.split_ascii_whitespace();
            let addr = words.next()?;
            let _: &str = words.find(|w| *w == "lladdr")?;
            Some((addr, words.next()?))
        });
        v4.chain(v6)
            .filter(|(ip, mac)| {
                addrs.iter().any(|a| a == ip)
                    && lists::mac_shape(mac) == Some(mac)
                    && *mac != "00:00:00:00:00:00"
            })
            .map(|(ip, mac)| (ip.to_owned(), mac.to_owned()))
            .collect()
    }

    /// `protected_addresses(c)`: what blocking mustn't reach.
    pub async fn protected_addresses(&self, bus: &Bus) -> Vec<Value> {
        let conf = Conf::load(
            &self.root,
            &[
                "uhttpd",
                "firewall",
                "dhcp",
                "milkflint",
                "dnsproxy",
                "system",
            ],
        );
        let clients = self.web_clients(&conf);
        let macs = self.macs_of(&clients).await;
        let mut out: Vec<Value> = clients
            .iter()
            .map(|a| json!({ "address": a, "what": "browser", "mac": macs.get(a) }))
            .collect();
        let cached = self.read_json(PROTECTED).filter(|c| {
            #[allow(clippy::cast_precision_loss, reason = "seconds since 1970")]
            let now = self.now() as f64;
            uc::plus(c.get("until")).as_f64() > now
        });
        if let Some(Value::Array(list)) = cached.as_ref().and_then(|c| c.get("list")) {
            out.extend(list.iter().cloned());
            return out;
        }
        let dump = crate::redirect::interfaces(bus).await;
        let mut list = Self::networks_around(&conf, dump.as_deref().unwrap_or_default());
        let names = self.servers(&conf, &mut list);
        let wanted: Vec<String> = names.keys().cloned().collect();
        // the DNS servers where dnsproxy finds them too: an upstream that
        // filters may refuse the router's own DNS their names
        let dns: Vec<String> = names
            .iter()
            .filter(|(_, whats)| whats.contains(&"dns"))
            .map(|(n, _)| n.clone())
            .collect();
        let bootstrap = conf
            .pkg("dnsproxy")
            .filter(|p| p.get("global", "enabled").and_then(UciValue::as_str) == Some("1"))
            .map_or_else(Vec::new, bootstrap_servers);
        let (mut resolved, bootstrapped) = tokio::join!(
            self.resolve(&wanted),
            Self::resolve_at_each(&bootstrap, &dns)
        );
        for (n, more) in bootstrapped {
            resolved.entry(n).or_default().extend(more);
        }
        // without netifd's answer the networks aren't in it, nor a server
        // whose name got none: asked again
        let mut whole = dump.is_some();
        for (n, whats) in &names {
            let addresses = uc::uniq(resolved.remove(n).unwrap_or_default());
            whole &= !addresses.is_empty();
            for a in addresses {
                for w in whats {
                    list.push(json!({ "address": a, "what": w, "name": n }));
                }
            }
        }
        if whole {
            self.mkdir(DIR);
            let cache = json!({ "until": self.now().saturating_add(600), "list": list });
            let _: bool = self.write(PROTECTED, &milkflint_core::ucjson::to_string(&cache), 0o600);
        }
        out.extend(list);
        out
    }

    /// The inside networks, and each internet interface's addresses,
    /// gateway and DNS servers.
    fn networks_around(conf: &Conf, dump: &[Value]) -> Vec<Value> {
        let mut list: Vec<Value> = Vec::new();
        for n in Self::inside_networks(conf.pkg("firewall"), dump) {
            list.push(json!({ "address": uc::field(Some(&n), "net"), "what": "inside", "name": uc::field(Some(&n), "iface") }));
        }
        let zones = Self::inside_zones(conf.pkg("firewall"));
        for i in dump {
            let inside = i
                .get("interface")
                .and_then(Value::as_str)
                .and_then(|n| zones.get(n))
                .is_some_and(|z| z.1);
            if !uc::truthy(i.get("up")) || inside {
                continue;
            }
            let name = uc::field(Some(i), "interface");
            for key in ["ipv4-address", "ipv6-address"] {
                for a in i.get(key).and_then(Value::as_array).into_iter().flatten() {
                    list.push(json!({ "address": uc::field(Some(a), "address"), "what": "wan", "name": name }));
                }
            }
            for r in i
                .get("route")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let hop = r.get("nexthop");
                let hop_s = hop.and_then(Value::as_str);
                // `r.mask == 0` (null isn't 0; a string or false compares as a number)
                let default = match r.get("mask") {
                    Some(m @ (Value::Number(_) | Value::String(_))) => {
                        uc::plus(Some(m)).as_f64().abs() < f64::MIN_POSITIVE
                    }
                    Some(Value::Bool(b)) => !*b,
                    _ => false,
                };
                if default && uc::truthy(hop) && hop_s != Some("0.0.0.0") && hop_s != Some("::") {
                    list.push(json!({ "address": hop.cloned().unwrap_or(Value::Null), "what": "gateway", "name": name }));
                }
            }
            for d in i
                .get("dns-server")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                list.push(json!({ "address": d, "what": "dns", "name": name }));
            }
        }
        list
    }

    /// The DNS and time servers and the package feeds: those given as
    /// addresses into `list`, the names (to look up) returned with what
    /// they are.
    fn servers(&self, conf: &Conf, list: &mut Vec<Value>) -> IndexMap<String, Vec<&'static str>> {
        let mut names: IndexMap<String, Vec<&'static str>> = IndexMap::new();
        let mut add = |v: &str, what: &'static str| {
            let Some(host) = host_of(v).filter(|h| !h.is_empty()) else {
                return;
            };
            if inet::pton(&host).is_some() {
                if !host.starts_with("127.") && host != "::1" {
                    list.push(json!({ "address": host, "what": what, "name": host }));
                }
            } else if (1..=253).contains(&host.len())
                && host
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'.' || c == b'-')
                && host.find('.').is_some_and(|at| at > 0)
            {
                let whats = names.entry(host).or_default();
                if !whats.contains(&what) {
                    whats.push(what);
                }
            }
        };
        for (_, sec) in conf
            .pkg("dhcp")
            .into_iter()
            .flat_map(|p| p.of_type("dnsmasq"))
        {
            for v in uc::as_list(sec.get("server")) {
                // "/domain/1.2.3.4#53", "1.2.3.4#53"
                let server = v.rsplit('/').next().unwrap_or_default();
                add(server.split('#').next().unwrap_or_default(), "dns");
            }
        }
        for v in conf.list("milkflint", "dns", "managed") {
            add(v.split('#').next().unwrap_or_default(), "dns");
        }
        for o in ["upstream", "fallback", "bootstrap"] {
            for v in conf.list("dnsproxy", "servers", o) {
                if !v.starts_with("sdns:") {
                    add(&v, "dns");
                }
            }
        }
        for (_, sec) in conf
            .pkg("system")
            .into_iter()
            .flat_map(|p| p.of_type("timeserver"))
        {
            for v in uc::as_list(sec.get("server")) {
                add(&v, "ntp");
            }
        }
        // `glob('/etc/apk/repositories.d/*.list')`: sorted, no dot files
        let mut repos: Vec<String> = self
            .root
            .list("/etc/apk/repositories.d")
            .into_iter()
            .filter(|n| {
                std::path::Path::new(n)
                    .extension()
                    .is_some_and(|e| e == "list")
                    && !n.starts_with('.')
            })
            .map(|n| format!("/etc/apk/repositories.d/{n}"))
            .collect();
        repos.push("/etc/apk/repositories".into());
        for f in repos {
            for l in self.root.read_lossy(&f).unwrap_or_default().split('\n') {
                if let Some(base) = feed_base(l) {
                    add(base, "feed");
                }
            }
        }
        names
    }

    /// `lockouts(entries, prot)`: the entries that would block something
    /// protected.
    pub async fn lockouts(&self, entries: &[Entry], prot: &[Value]) -> Vec<Value> {
        let names: Vec<String> = entries
            .iter()
            .filter(|e| e.kind == Kind::Domain)
            .filter_map(|e| e.value.clone())
            .collect();
        let resolved = self.resolve(&uc::uniq(names)).await;
        let nets: Vec<Option<lists::Net>> = prot
            .iter()
            .map(|p| {
                p.get("address")
                    .and_then(Value::as_str)
                    .and_then(lists::cidr)
            })
            .collect();
        let mut out = Vec::new();
        for e in entries {
            let line = if e.line == 0 {
                Value::Null
            } else {
                json!(e.line)
            };
            let value = e.value.clone().unwrap_or_default();
            let targets: Vec<String> = match e.kind {
                Kind::V4 | Kind::V6 => vec![value.clone()],
                // one of the protected names itself is what was found for it,
                // which the router's own DNS may not know
                Kind::Domain => {
                    let known = prot
                        .iter()
                        .filter(|p| p.get("name").and_then(Value::as_str) == Some(&value))
                        .filter_map(|p| p.get("address")?.as_str().map(str::to_owned));
                    let found = resolved.get(&value).cloned().unwrap_or_default();
                    uc::uniq(found.into_iter().chain(known))
                }
                Kind::Mac => {
                    let mac_spec = value.split(' ').next().unwrap_or_default();
                    for p in prot {
                        let mac = p.get("mac").filter(|m| uc::truthy(*m));
                        let hit = p.get("what").and_then(Value::as_str) == Some("browser")
                            && mac.is_some_and(|m| {
                                mac_matches(mac_spec, &uc::template(Some(m)).to_ascii_lowercase())
                            });
                        if hit {
                            out.push(json!({
                                "entry": value, "line": line, "what": "browser",
                                "name": uc::field(Some(p), "address"), "address": uc::field(Some(p), "mac"),
                            }));
                        }
                    }
                    e.ip4.iter().chain(&e.ip6).cloned().collect()
                }
                _ => Vec::new(),
            };
            for t in targets {
                let n = lists::cidr(&t);
                for (p, net) in prot.iter().zip(&nets) {
                    if lists::overlaps(n.as_ref(), net.as_ref()) {
                        let name = match p.get("name") {
                            None | Some(Value::Null) => uc::field(Some(p), "address"),
                            Some(x) => x.clone(),
                        };
                        out.push(json!({
                            "entry": value, "line": line, "what": uc::field(Some(p), "what"),
                            "name": name, "address": uc::field(Some(p), "address"),
                        }));
                        break;
                    }
                }
            }
        }
        out
    }

    /// `lockout_check(entries)`: a refusal when new blocklist entries would
    /// block what mustn't be.
    async fn lockout_check(&self, bus: &Bus, entries: &[Entry]) -> Option<Value> {
        if entries.is_empty() {
            return None;
        }
        let prot = self.protected_addresses(bus).await;
        let hits = self.lockouts(entries, &prot).await;
        (!hits.is_empty()).then(|| {
            fail(
                "lockout",
                json!({ "lockouts": hits.into_iter().take(REASONS_MAX).collect::<Vec<_>>() }),
            )
        })
    }

    /// `write_list(list, before, lines)`: the file, then the loaded sets.
    pub async fn write_list(
        &self,
        list: &str,
        before: &[Entry],
        lines: &[String],
    ) -> Option<Value> {
        let path = list_path(Some(list))?;
        let text = if lines.is_empty() {
            String::new()
        } else {
            let mut t = lines.join("\n");
            t.push('\n');
            t
        };
        if !self.write(path, &text, 0o644) {
            return None;
        }
        Some(
            self.apply_list(list, before, &lists::parse_list(&text), true)
                .await,
        )
    }

    /// `entry` (the one-click actions), also used by `allow`.
    pub async fn entry_of(&self, bus: &Bus, a: &wire::EntryArgs) -> Value {
        let list = a.list.as_deref();
        let Some(path) = list_path(list) else {
            return fail("list", json!({}));
        };
        let list = list.unwrap_or_default();
        let op = a.op.as_deref();
        if op != Some("add") && op != Some("remove") {
            return fail("op", json!({}));
        }
        let comment_bad = a
            .comment
            .as_deref()
            .is_some_and(|c| str_max(Some(c), 120).is_none() || c.contains(['\r', '\n', '#']));
        let Some(value) = str_max(a.value.as_deref(), 200).filter(|_| !comment_bad) else {
            return fail("value", json!({}));
        };
        let e = lists::parse_entry(value);
        if !e.kind.is_address() {
            let reason = e.reason.unwrap_or_else(|| e.kind.name());
            return fail("value", json!({ "reason": reason }));
        }
        let before = lists::parse_list(&self.root.read_lossy(path).unwrap_or_default());
        let present = |x: &Entry| x.kind == e.kind && x.value == e.value;
        if op == Some("add") {
            if before.iter().any(present) {
                return ok(json!({ "applied": false, "already": true }));
            }
            if list == "blocklist"
                && let Some(err) = self.lockout_check(bus, std::slice::from_ref(&e)).await
            {
                return err;
            }
            let mut lines: Vec<String> = before.iter().map(|x| x.text.clone()).collect();
            lines.push(lists::format_entry(
                e.value.as_deref().unwrap_or_default(),
                a.comment.as_deref(),
            ));
            return self
                .write_list(list, &before, &lines)
                .await
                .map_or_else(|| fail("write", json!({})), ok);
        }
        if !before.iter().any(present) {
            return ok(json!({ "applied": false, "missing": true }));
        }
        let lines: Vec<String> = before
            .iter()
            .filter(|x| !present(x))
            .map(|x| x.text.clone())
            .collect();
        self.write_list(list, &before, &lines)
            .await
            .map_or_else(|| fail("write", json!({})), ok)
    }

    /// `unblock_addr(addr)`: an address out of the blocklist: its lines and
    /// the loaded element that holds it; the feeds that still have it.
    /// `None`, and nothing done, when its lines can't be taken out.
    async fn unblock_addr(&self, addr: &str) -> Option<Value> {
        let n = lists::cidr(addr);
        let before = lists::parse_list(&self.root.read_lossy(BLOCKLIST).unwrap_or_default());
        let gone: Vec<usize> = before
            .iter()
            .enumerate()
            .filter(|(_, e)| {
                matches!(e.kind, Kind::V4 | Kind::V6)
                    && lists::overlaps(
                        e.value.as_deref().and_then(lists::cidr).as_ref(),
                        n.as_ref(),
                    )
            })
            .map(|(i, _)| i)
            .collect();
        let r = if gone.is_empty() {
            json!({ "applied": false })
        } else {
            let lines: Vec<String> = before
                .iter()
                .enumerate()
                .filter(|(i, _)| !gone.contains(i))
                .map(|(_, e)| e.text.clone())
                .collect();
            self.write_list("blocklist", &before, &lines).await?
        };
        let fam = if n.as_ref().is_some_and(|x| x.fam == 4) {
            "v4"
        } else {
            "v6"
        };
        let hits = self.find(addr).await;
        let own = format!("blocklist.{fam}");
        let el = hits
            .iter()
            .find(|h| h.get("set").and_then(Value::as_str) == Some(own.as_str()));
        let element = el.map(|h| uc::field(Some(h), "element"));
        if let Some(e) = &element {
            self.remove_element(&own, &uc::template(Some(e))).await;
        }
        let still = uc::uniq(
            hits.iter()
                .map(|h| uc::template(h.get("set")))
                .filter(|s| !s.starts_with("allowlist.") && !s.starts_with("blocklist.")),
        );
        let done = json!({
            "removed_lines": gone.iter().filter_map(|i| before.get(*i)).map(|e| e.value.clone()).collect::<Vec<_>>(),
            "removed_element": element.unwrap_or(Value::Null),
            "still": still,
        });
        Some(with(done, r))
    }
}

/// `(https?:\/\/[^ \/]+)`: a feed line's first web address's start.
fn feed_base(l: &str) -> Option<&str> {
    let l = uc::c_str(l);
    let mut from = 0;
    while let Some(i) = l.get(from..).and_then(|r| r.find("http")) {
        let at = from.saturating_add(i);
        let rest = l.get(at..).unwrap_or_default();
        let after = rest
            .strip_prefix("https://")
            .map(|r| (r, 8_usize))
            .or_else(|| rest.strip_prefix("http://").map(|r| (r, 7)));
        if let Some((r, scheme)) = after {
            let n = r.bytes().take_while(|c| *c != b' ' && *c != b'/').count();
            if n > 0 {
                return rest.get(..scheme.saturating_add(n));
            }
        }
        from = at.saturating_add(1);
    }
    None
}

pub(super) async fn list_get<R: Runner + 'static>(
    s: Arc<Banip<R>>,
    _call: Call,
    a: wire::ListGetArgs,
) -> Value {
    let Some(p) = list_path(a.list.as_deref()) else {
        return fail("list", json!({}));
    };
    let bytes = s.root.read_bytes(p).ok().flatten().unwrap_or_default();
    let size = bytes.len();
    if size > REPLY {
        return ok(json!({ "text": "", "size": size, "too_big": true }));
    }
    ok(json!({ "text": String::from_utf8_lossy(&bytes), "size": size, "too_big": false }))
}

pub(super) async fn list_set<R: Runner + 'static>(
    s: Arc<Banip<R>>,
    call: Call,
    a: wire::ListArgs,
) -> Value {
    let _guard = s.mutating.lock().await;
    let Some(p) = list_path(a.list.as_deref()) else {
        return fail("list", json!({}));
    };
    let list = a.list.as_deref().unwrap_or_default();
    let Some(text) = str_max(a.text.as_deref(), 4 * 1024 * 1024) else {
        return fail("text", json!({}));
    };
    let before = lists::parse_list(&s.root.read_lossy(p).unwrap_or_default());
    let after = lists::parse_list(text);
    let problems: Vec<Value> = after
        .iter()
        .filter(|e| e.kind == Kind::Invalid)
        .map(|e| json!({ "line": e.line, "reason": e.reason, "text": milkflint_core::uc::substr(&e.text, 0, Some(80)) }))
        .collect();
    if !problems.is_empty() {
        let count = problems.len();
        return fail(
            "invalid",
            json!({ "problems": problems.into_iter().take(REASONS_MAX).collect::<Vec<_>>(), "count": count }),
        );
    }
    if list == "blocklist" {
        let had: Vec<String> = before.iter().map(Entry::key).collect();
        let new: Vec<Entry> = after
            .iter()
            .filter(|e| e.kind.is_address() && !had.contains(&e.key()))
            .cloned()
            .collect();
        if let Some(err) = s.lockout_check(call.bus(), &new).await {
            return err;
        }
    }
    // banIP reads a line from its first column, the entry first
    let mut lines: Vec<String> = after
        .iter()
        .map(|e| {
            if e.kind == Kind::Blank {
                String::new()
            } else {
                uc::rtrim(&e.text).to_owned()
            }
        })
        .collect();
    while lines.last().is_some_and(String::is_empty) {
        let _: Option<String> = lines.pop();
    }
    s.write_list(list, &before, &lines)
        .await
        .map_or_else(|| fail("write", json!({})), ok)
}

pub(super) async fn entry<R: Runner + 'static>(
    s: Arc<Banip<R>>,
    call: Call,
    a: wire::EntryArgs,
) -> Value {
    let _guard = s.mutating.lock().await;
    s.entry_of(call.bus(), &a).await
}

fn address_text(address: Option<&str>) -> Option<&str> {
    str_max(address, 64).filter(|x| lists::cidr(x).is_some())
}

pub(super) async fn unblock<R: Runner + 'static>(
    s: Arc<Banip<R>>,
    _call: Call,
    a: wire::AddressArgs,
) -> Value {
    let _guard = s.mutating.lock().await;
    let Some(addr) = address_text(a.address.as_deref()) else {
        return fail("address", json!({}));
    };
    s.unblock_addr(addr)
        .await
        .map_or_else(|| fail("write", json!({})), ok)
}

/// `cmd_date()`: `YYYY-MM-DD HH:MM`, the router's time.
fn cmd_date<R: Runner + 'static>(s: &Banip<R>) -> String {
    let t = s.tz().local(s.now());
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}",
        t.year, t.mon, t.mday, t.hour, t.min
    )
}

pub(super) async fn allow<R: Runner + 'static>(
    s: Arc<Banip<R>>,
    call: Call,
    a: wire::AllowArgs,
) -> Value {
    let _guard = s.mutating.lock().await;
    let Some(addr) = address_text(a.address.as_deref()) else {
        return fail("address", json!({}));
    };
    let given = a
        .comment
        .as_deref()
        .filter(|c| c.len() <= 120 && !uc::trim(c).is_empty() && !c.contains(['\r', '\n', '#']));
    let comment = given.map_or_else(
        || format!("allowed on the banIP page {}", cmd_date(&s)),
        str::to_owned,
    );
    let mut line = wire::EntryArgs {
        list: Some("allowlist".into()),
        op: Some("add".into()),
        value: Some(addr.to_owned()),
        comment: Some(comment),
    };
    let r = s.entry_of(call.bus(), &line).await;
    if r.get("error").is_some() {
        return r;
    }
    let Some(out) = s.unblock_addr(addr).await else {
        if r.get("already").is_none() {
            line.op = Some("remove".into());
            drop(s.entry_of(call.bus(), &line).await);
        }
        return fail("write", json!({}));
    };
    let mut m = out.as_object().cloned().unwrap_or_default();
    drop(m.insert("allowed".into(), json!(true)));
    ok(Value::Object(m))
}

#[cfg(test)]
#[allow(
    clippy::panic_in_result_fn,
    clippy::let_underscore_must_use,
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    clippy::indexing_slicing,
    clippy::unwrap_used,
    reason = "tests"
)]
mod tests {
    use std::time::Duration;

    use milkflint_sys::{FakeClock, FakeRunner, Host, Output, Root};
    use milkflint_ubus::testing::FakeUbusd;
    use milkflint_ubus::{HandlerError, NO_ARGS, Object};

    use super::super::RUNTIME;
    use super::super::tests::{NOW, call, dns_server, put, read, router, seen, served};
    use super::*;
    use crate::tests::full_flash;

    const TABLE: &str = "/usr/sbin/nft -t list chain inet banIP _reject";
    const SETS: &str = "/usr/sbin/nft -tj list sets table inet banIP";

    fn sets(names: &[&str]) -> Output {
        let sets: Value = names
            .iter()
            .map(|n| json!({ "set": { "name": n, "table": "banIP" } }))
            .collect();
        Output::ok(json!({ "nftables": sets }).to_string())
    }

    /// The home, an internet connection and one that is down.
    fn networks() -> Object {
        Object::new("network.interface").method("dump", NO_ARGS, |_: Call, (): ()| async move {
            Ok::<Value, HandlerError>(json!({ "interface": [
                { "interface": "lan", "up": true,
                  "ipv4-address": [ { "address": "192.168.1.1", "mask": 24 } ],
                  "dns-server": [ "192.168.1.1" ] },
                { "interface": "wan", "up": true,
                  "ipv4-address": [ { "address": "203.0.113.9", "mask": 24 } ],
                  "ipv6-address": [ { "address": "2001:db8:9::1", "mask": 64 } ],
                  "route": [
                    { "target": "0.0.0.0", "mask": 0, "nexthop": "203.0.113.1" },
                    { "target": "::", "mask": false, "nexthop": "fe80::1" },
                    { "target": "0.0.0.0", "mask": 0, "nexthop": "0.0.0.0" },
                    { "target": "10.0.0.0", "mask": 8, "nexthop": "203.0.113.2" },
                    { "target": "10.1.0.0", "nexthop": "203.0.113.3" },
                  ],
                  "dns-server": [ "203.0.113.53" ] },
                { "interface": "wan2", "up": false, "dns-server": [ "198.51.100.53" ] },
            ] }))
        })
    }

    /// A household as it is while its settings are open in two browsers.
    fn household(d: &std::path::Path) {
        put(
            d,
            "/etc/config/firewall",
            "config zone\n\toption name 'lan'\n\tlist network 'lan'\n\
             config zone\n\toption name 'wan'\n\toption masq '1'\n\tlist network 'wan'\n",
        );
        put(
            d,
            "/etc/config/uhttpd",
            "config uhttpd 'main'\n\tlist listen_http '0.0.0.0:8080'\n\tlist listen_http 'bad:port'\n\
             \tlist listen_https '[::]:443'\n",
        );
        let connection = |local: &str, remote: &str, state: &str| {
            format!(
                "   3: {local} {remote} {state} 00000000:00000000 00:00000000 00000000     0        0 1\n"
            )
        };
        put(
            d,
            "/proc/net/tcp",
            &(connection("0101A8C0:1F90", "1401A8C0:D0C1", "01")
                + &connection("0101A8C0:1F90", "1401A8C0:D0C2", "01")
                // another service, one that is closing, the router itself
                + &connection("0101A8C0:0016", "1501A8C0:D0C1", "01")
                + &connection("0101A8C0:1F90", "1601A8C0:D0C1", "06")
                + &connection("0100007F:1F90", "0100007F:D0C1", "01")),
        );
        put(
            d,
            "/proc/net/tcp6",
            &connection(
                "B80D0120000000000000000001000000:01BB",
                "B80D0120000000000000000020000000:D0C1",
                "01",
            ),
        );
        put(
            d,
            "/proc/net/arp",
            "IP address       HW type     Flags       HW address            Mask     Device\n\
             192.168.1.20     0x1         0x2         aa:bb:cc:00:00:20     *        br-lan\n\
             192.168.1.21     0x1         0x0         00:00:00:00:00:00     *        br-lan\n",
        );
    }

    const NEIGH: &str = "/sbin/ip -6 neigh show";

    fn neigh() -> Output {
        Output::ok(
            "2001:db8::21 dev br-lan  FAILED\n\
             2001:db8::20 dev br-lan lladdr aa:bb:cc:00:00:21 router REACHABLE\n",
        )
    }

    async fn protected(banip: &Banip<FakeRunner>) -> Vec<String> {
        let fake = FakeUbusd::start().unwrap();
        let bus = Bus::start_at(fake.path(), vec![networks()]);
        bus.connected(Duration::from_secs(5)).await.unwrap();
        banip
            .protected_addresses(&bus)
            .await
            .iter()
            .map(|p| {
                let of = |k: &str| uc::template(p.get(k).or_else(|| p.get("mac")));
                format!("{} {} {}", of("what"), of("address"), of("name"))
            })
            .collect()
    }

    /// Everything a blocklist entry must not reach, found in the router's
    /// own settings and connections.
    #[tokio::test]
    async fn what_blocking_must_not_reach() {
        let dir = router();
        let d = dir.path();
        household(d);
        put(
            d,
            "/etc/config/dhcp",
            "config dnsmasq\n\tlist server '/lan.example/10.0.0.53#53'\n\tlist server '127.0.0.1#5353'\n\
             \tlist server '/local/'\n",
        );
        put(
            d,
            "/etc/config/milkflint",
            "config dns 'dns'\n\tlist managed '9.9.9.9'\n\tlist managed 'ns.example#53'\n",
        );
        put(
            d,
            "/etc/config/dnsproxy",
            "config dnsproxy 'servers'\n\tlist upstream 'https://ns.example/dns-query'\n\
             \tlist upstream 'sdns://AgcAAAA'\n\tlist fallback 'tls://[2620:fe::fe]'\n",
        );
        put(
            d,
            "/etc/config/system",
            "config timeserver 'ntp'\n\tlist server 'ns.example'\n\tlist server 'not_a_name'\n",
        );
        put(
            d,
            "/etc/apk/repositories.d/distfeeds.list",
            "https://feed.example/x/packages.adb\n",
        );
        put(
            d,
            "/etc/apk/repositories.d/.old.list",
            "https://old.example/\n",
        );
        put(
            d,
            "/etc/apk/repositories.d/notes.txt",
            "https://txt.example/\n",
        );
        let runner = FakeRunner::new().answer(NEIGH, neigh());
        let host = Host::new(Root::at(d), runner, FakeClock::new(NOW));
        let mut banip = Banip::new(host);
        banip.dns = Some(vec![dns_server(Some([192, 0, 2, 53])).await]);
        assert_eq!(
            protected(&banip).await,
            [
                "browser 192.168.1.20 aa:bb:cc:00:00:20",
                "browser 2001:db8::20 aa:bb:cc:00:00:21",
                "inside 192.168.1.0/24 lan",
                "wan 203.0.113.9 wan",
                "wan 2001:db8:9::1 wan",
                "gateway 203.0.113.1 wan",
                "gateway fe80::1 wan",
                "dns 203.0.113.53 wan",
                "dns 10.0.0.53 10.0.0.53",
                "dns 9.9.9.9 9.9.9.9",
                "dns 2620:fe::fe 2620:fe::fe",
                // one name that is two things
                "dns 192.0.2.53 ns.example",
                "ntp 192.0.2.53 ns.example",
                "feed 192.0.2.53 feed.example",
            ]
        );
        // kept ten minutes, but the browsers are looked at each time
        std::fs::remove_file(d.join("proc/net/tcp6")).unwrap();
        let again = protected(&banip).await;
        assert_eq!(again.len(), 13);
        assert_eq!(again[0], "browser 192.168.1.20 aa:bb:cc:00:00:20");
        assert_eq!(again[1], "inside 192.168.1.0/24 lan");
    }

    /// A device's MAC address blocks it whatever its address: this browser's,
    /// or a range it is in, is refused, and so is the address given with one.
    #[tokio::test]
    async fn the_browsers_own_mac_address_is_a_lockout() {
        let dir = router();
        household(dir.path());
        let mut runner = FakeRunner::new();
        for _ in 0..7 {
            runner = runner.answer(NEIGH, neigh());
        }
        let (_u, _s, client) = served(dir.path(), runner).await;
        let block = |value: &str| {
            let args = json!({ "list": "blocklist", "op": "add", "value": value });
            call(&client, "entry", args)
        };
        let browser = json!({ "line": null, "what": "browser", "name": "192.168.1.20",
                              "address": "aa:bb:cc:00:00:20" });
        for mac in ["aa:bb:cc:00:00:20", "AA:BB:CC:00:00:2F/44"] {
            let mut hit = browser.clone();
            hit["entry"] = json!(mac.to_ascii_lowercase());
            let r = block(mac).await;
            assert_eq!(r["error"], "lockout", "{r}");
            assert_eq!(r["lockouts"][0], hit);
        }
        let r = block("aa:bb:cc:00:00:99 192.168.1.20").await;
        assert_eq!(
            r["lockouts"],
            json!([{ "entry": "aa:bb:cc:00:00:99 192.168.1.20", "line": null, "what": "browser",
                     "name": "192.168.1.20", "address": "192.168.1.20" }])
        );
        for other in ["aa:bb:cc:00:00:99", "aa:bb:cc:00:00:3f/44"] {
            assert_eq!(block(other).await["ok"], true, "{other}");
        }
        // a whole list checks its new lines
        let list = |text: &str| {
            let args = json!({ "list": "blocklist", "text": text });
            call(&client, "list_set", args)
        };
        let r = list("aa:bb:cc:00:00:99\n192.168.0.0/16\n").await;
        assert_eq!(
            (&r["error"], &r["lockouts"][0]["line"]),
            (&json!("lockout"), &json!(2))
        );
        let before = read(dir.path(), BLOCKLIST);
        assert_eq!(before.lines().count(), 2, "{before}");
        assert_eq!(list("aa:bb:cc:00:00:99\n").await["ok"], true);
        assert_eq!(read(dir.path(), BLOCKLIST), "aa:bb:cc:00:00:99\n");
    }

    #[test]
    fn mac_addresses_and_ranges() {
        for (spec, target, covered) in [
            ("aa:bb:cc:dd:ee:ff", "aa:bb:cc:dd:ee:ff", true),
            ("aa:bb:cc:dd:ee:ff", "aa:bb:cc:dd:ee:fe", false),
            ("aa:bb:cc:00:00:00/24", "aa:bb:cc:dd:ee:ff", true),
            ("aa:bb:cc:00:00:00/25", "aa:bb:cc:dd:ee:ff", false),
            ("aa:bb:cc:00:00:00/0", "11:22:33:44:55:66", true),
            ("aa:bb:cc:dd:ee:ff/99", "aa:bb:cc:dd:ee:ff", true),
            ("odd", "odd", true),
            ("odd", "aa:bb:cc:dd:ee:ff", false),
        ] {
            assert_eq!(mac_matches(spec, target), covered, "{spec} {target}");
        }
    }

    #[tokio::test]
    async fn lists_and_entries_that_are_refused() {
        let dir = router();
        let d = dir.path();
        let (_u, _s, client) = served(d, FakeRunner::new()).await;
        let error = |why: &str| json!({ "error": why });
        let long = "1".repeat(201);
        for (method, args, why) in [
            ("list_get", json!({ "list": "other" }), error("list")),
            (
                "list_set",
                json!({ "list": "other", "text": "" }),
                error("list"),
            ),
            ("list_set", json!({ "list": "allowlist" }), error("text")),
            (
                "entry",
                json!({ "op": "add", "value": "192.0.2.1" }),
                error("list"),
            ),
            (
                "entry",
                json!({ "list": "allowlist", "op": "put", "value": "192.0.2.1" }),
                error("op"),
            ),
            (
                "entry",
                json!({ "list": "allowlist", "op": "add", "value": long }),
                error("value"),
            ),
            (
                "entry",
                json!({ "list": "allowlist", "op": "add", "value": "127.0.0.1" }),
                json!({ "error": "value", "reason": "address" }),
            ),
            (
                "entry",
                json!({ "list": "allowlist", "op": "add", "value": "# a comment" }),
                json!({ "error": "value", "reason": "comment" }),
            ),
            (
                "unblock",
                json!({ "address": "x.example" }),
                error("address"),
            ),
            ("allow", json!({}), error("address")),
        ] {
            assert_eq!(
                call(&client, method, args.clone()).await,
                why,
                "{method} {args}"
            );
        }
        assert_eq!(read(d, ALLOWLIST), "");
        assert_eq!(
            call(
                &client,
                "entry",
                json!({ "list": "allowlist", "op": "remove", "value": "192.0.2.1" })
            )
            .await,
            json!({ "ok": true, "applied": false, "missing": true })
        );
        // not saved
        for op in ["add", "remove"] {
            put(d, ALLOWLIST, "192.0.2.1\n");
            full_flash(&Root::at(d), ALLOWLIST);
            let value = if op == "add" {
                "192.0.2.2"
            } else {
                "192.0.2.1"
            };
            assert_eq!(
                call(
                    &client,
                    "entry",
                    json!({ "list": "allowlist", "op": op, "value": value })
                )
                .await,
                error("write"),
                "{op}"
            );
        }
        let text = json!({ "list": "allowlist", "text": "192.0.2.3" });
        assert_eq!(call(&client, "list_set", text).await, error("write"));
        assert_eq!(read(d, ALLOWLIST), "192.0.2.1\n");
    }

    #[tokio::test]
    async fn a_list_read() {
        let dir = router();
        let d = dir.path();
        let (_u, _s, client) = served(d, FakeRunner::new()).await;
        let get = || call(&client, "list_get", json!({ "list": "blocklist" }));
        assert_eq!(
            get().await,
            json!({ "ok": true, "text": "", "size": 0, "too_big": false })
        );
        std::fs::write(d.join(&BLOCKLIST[1..]), b"192.0.2.1 # caf\xe9\n").unwrap();
        assert_eq!(
            get().await,
            json!({ "ok": true, "text": "192.0.2.1 # caf\u{fffd}\n", "size": 17, "too_big": false })
        );
        put(d, BLOCKLIST, &"#".repeat(REPLY + 1));
        assert_eq!(
            get().await,
            json!({ "ok": true, "text": "", "size": REPLY + 1, "too_big": true })
        );
    }

    /// Unblocked: out of the file and out of the loaded set, with the feeds
    /// that still have it named; allowed: on the allowlist too.
    #[tokio::test]
    async fn an_address_unblocked_and_always_allowed() {
        let dir = router();
        let d = dir.path();
        put(d, RUNTIME, r#"{ "status": "active", "last_run": "one" }"#);
        put(d, "/tmp/milkflint-banip/sets/.stamp", r#"{ "run": "one" }"#);
        put(
            d,
            "/tmp/milkflint-banip/sets/debl.v4.tsv",
            "192.0.2.0/24\t0\t\n",
        );
        let was = "192.0.2.7  # bad\n192.0.2.0/28\n198.51.100.1\n";
        put(d, BLOCKLIST, was);
        let set = "/usr/sbin/nft list set inet banIP blocklist.v4";
        let listing = [
            "table inet banIP {",
            "\tset blocklist.v4 {",
            "\t\telements = { 192.0.2.0/28 }",
            "\t}",
            "}",
        ];
        let batch = "/usr/sbin/nft -f -";
        let mut runner = FakeRunner::new();
        for _ in 0..2 {
            runner = runner
                .answer(TABLE, Output::ok(""))
                .answer(SETS, sets(&["blocklist.v4", "allowlist.v4"]))
                .answer(batch, Output::ok(""))
                .answer(batch, Output::ok(""))
                .stream("/usr/sbin/nft list set inet banIP allowlist.v4", &[])
                .stream(set, &listing)
                .answer(TABLE, Output::ok(""))
                .answer(SETS, sets(&["blocklist.v4", "allowlist.v4"]));
        }
        let (_u, _s, client) = served(d, runner.clone()).await;
        let unblocked = json!({
            "ok": true, "applied": true, "added": 0, "removed": 2, "failed": 0,
            "removed_lines": ["192.0.2.7", "192.0.2.0/28"], "removed_element": "192.0.2.0/28",
            "still": ["debl.v4"],
        });
        let address = json!({ "address": "192.0.2.7" });
        assert_eq!(call(&client, "unblock", address.clone()).await, unblocked);
        assert_eq!(read(d, BLOCKLIST), "198.51.100.1\n");
        let batches = |r: &FakeRunner| -> Vec<String> {
            r.seen()
                .iter()
                .map(Cmd::stdin_text)
                .filter(|t| !t.is_empty())
                .collect()
        };
        assert_eq!(
            batches(&runner),
            [
                "destroy element inet banIP blocklist.v4 { 192.0.2.7 }\n\
                 destroy element inet banIP blocklist.v4 { 192.0.2.0/28 }\n",
                "destroy element inet banIP blocklist.v4 { 192.0.2.0/28 }\n",
            ]
        );
        // one that is in no list
        let r = call(&client, "unblock", json!({ "address": "2001:db8::7" })).await;
        assert_eq!(
            r,
            json!({ "ok": true, "removed_lines": [], "removed_element": null, "still": [],
                    "applied": false })
        );

        put(d, BLOCKLIST, was);
        let mut allowed = unblocked;
        allowed["allowed"] = json!(true);
        assert_eq!(call(&client, "allow", address.clone()).await, allowed);
        let line = format!(
            "192.0.2.7{}# allowed on the banIP page 2026-11-29 ",
            " ".repeat(36)
        );
        assert!(
            read(d, ALLOWLIST).starts_with(&line),
            "{}",
            read(d, ALLOWLIST)
        );
        assert!(
            batches(&runner)
                .contains(&"add element inet banIP allowlist.v4 { 192.0.2.7 }\n".to_owned()),
            "{:?}",
            seen(&runner)
        );

        // with a comment of your own; and when it can't be put on the list
        std::fs::remove_file(d.join(&ALLOWLIST[1..])).unwrap();
        let args = json!({ "address": "192.0.2.7", "comment": "my server" });
        assert_eq!(call(&client, "allow", args).await["allowed"], true);
        assert!(read(d, ALLOWLIST).ends_with("# my server\n"));
        std::fs::remove_file(d.join(&ALLOWLIST[1..])).unwrap();
        full_flash(&Root::at(d), ALLOWLIST);
        assert_eq!(
            call(&client, "allow", address).await,
            json!({ "error": "write" })
        );
    }

    /// Refused, it is as if it hadn't been asked: neither unblocked and not
    /// allowed, nor allowed and still blocked.
    #[tokio::test]
    async fn an_address_that_cannot_be_allowed_stays_blocked() {
        let dir = router();
        let d = dir.path();
        put(d, BLOCKLIST, "192.0.2.7\n");
        full_flash(&Root::at(d), ALLOWLIST);
        let runner = FakeRunner::new();
        let (_u, _s, client) = served(d, runner.clone()).await;
        let r = call(&client, "allow", json!({ "address": "192.0.2.7" })).await;
        assert_eq!(r, json!({ "error": "write" }));
        assert_eq!(read(d, BLOCKLIST), "192.0.2.7\n");
        assert_eq!(seen(&runner), Vec::<String>::new());

        // in the list from before: it stays there
        let dir = router();
        let d = dir.path();
        put(d, BLOCKLIST, "192.0.2.7\n");
        put(d, ALLOWLIST, "192.0.2.7 # mine\n");
        full_flash(&Root::at(d), BLOCKLIST);
        let (_u, _s, client) = served(d, FakeRunner::new()).await;
        let r = call(&client, "allow", json!({ "address": "192.0.2.7" })).await;
        assert_eq!(r, json!({ "error": "write" }));
        assert_eq!(read(d, ALLOWLIST), "192.0.2.7 # mine\n");
    }

    /// Unblocked in the firewall but not in the file, an address is blocked
    /// again at the next start: said now, instead of "unblocked".
    #[tokio::test]
    async fn an_address_that_stays_in_the_file_is_not_said_to_be_unblocked() {
        let dir = router();
        put(dir.path(), BLOCKLIST, "192.0.2.7\n");
        full_flash(&Root::at(dir.path()), BLOCKLIST);
        let (_u, _s, client) = served(dir.path(), FakeRunner::new()).await;
        for method in ["unblock", "allow"] {
            let r = call(&client, method, json!({ "address": "192.0.2.7" })).await;
            assert_eq!(r, json!({ "error": "write" }), "{method}");
        }
        assert_eq!(read(dir.path(), BLOCKLIST), "192.0.2.7\n");
        assert_eq!(
            read(dir.path(), ALLOWLIST),
            "",
            "allowed only once unblocked"
        );
    }

    #[test]
    fn hosts_of_servers() {
        let h = |s: &str| host_of(s);
        assert_eq!(h("9.9.9.9").as_deref(), Some("9.9.9.9"));
        assert_eq!(h("9.9.9.9:53").as_deref(), Some("9.9.9.9"));
        assert_eq!(
            h("https://dns.quad9.net/dns-query").as_deref(),
            Some("dns.quad9.net")
        );
        assert_eq!(
            h("tls://dns.quad9.net:853").as_deref(),
            Some("dns.quad9.net")
        );
        assert_eq!(h("[2620:fe::fe]:853").as_deref(), Some("2620:fe::fe"));
        assert_eq!(h("[zz]"), None);
        assert_eq!(h("2620:fe::fe").as_deref(), Some("2620:fe::fe"));
        assert_eq!(h("user@host.example").as_deref(), Some("host.example"));
        assert_eq!(h("").as_deref(), Some(""));
        assert_eq!(
            feed_base("https://downloads.openwrt.org/releases/x"),
            Some("https://downloads.openwrt.org")
        );
        assert_eq!(
            feed_base("# http://www.example.com/path"),
            Some("http://www.example.com")
        );
        assert_eq!(feed_base("httpx https://a.b"), Some("https://a.b"));
        assert_eq!(feed_base("https:// x"), None);
    }

    #[test]
    fn connections_to_the_router() {
        let l = "   3: 0101A8C0:0050 1401A8C0:D0C1 01 00000000:00000000 00:00000000 00000000     0        0 1";
        assert_eq!(tcp_line(l), Some(("0050", "1401A8C0")));
        assert_eq!(tcp_line("   3: 0101A8C0:0050 1401A8C0:D0C1 0A 0"), None);
        assert_eq!(hex_addr("1401A8C0").as_deref(), Some("192.168.1.20"));
        assert_eq!(
            hex_addr("0000000000000000FFFF00001401A8C0").as_deref(),
            Some("192.168.1.20")
        );
        assert_eq!(
            hex_addr("B80D0120000000000000000001000000").as_deref(),
            Some("2001:db8::1")
        );
        assert_eq!(hex_addr("zz"), None);
    }

    /// What was found counts for ten minutes, then it's looked for again; a
    /// file that isn't ours to read counts for nothing.
    #[tokio::test]
    async fn protected_addresses_kept_for_a_while() {
        let kept = |until: u64| {
            json!({ "until": until, "list": [
                { "address": "10.9.9.9", "what": "dns", "name": "dns.example" },
            ] })
            .to_string()
        };
        for (cached, first) in [
            (kept(NOW + 1), "dns 10.9.9.9 dns.example"),
            (kept(NOW), "inside 192.168.1.0/24 lan"),
            ("[]".to_owned(), "inside 192.168.1.0/24 lan"),
        ] {
            let dir = router();
            household(dir.path());
            std::fs::remove_file(dir.path().join("proc/net/tcp")).unwrap();
            std::fs::remove_file(dir.path().join("proc/net/tcp6")).unwrap();
            put(dir.path(), PROTECTED, &cached);
            let banip = Banip::new(Host::new(
                Root::at(dir.path()),
                FakeRunner::new(),
                FakeClock::new(NOW),
            ));
            assert_eq!(protected(&banip).await[0], first, "{cached}");
        }
    }

    /// A line out of a list leaves the others as they were written, notes
    /// and all; the list saved whole checks only addresses.
    #[tokio::test]
    async fn a_line_taken_out() {
        let dir = router();
        let d = dir.path();
        put(
            d,
            BLOCKLIST,
            "# mine\n192.0.2.7   # bad\n\n198.51.100.1 # keep\n",
        );
        let (_u, _s, client) = served(d, FakeRunner::new()).await;
        let out = json!({ "list": "blocklist", "op": "remove", "value": "192.0.2.7" });
        let r = call(&client, "entry", out.clone()).await;
        assert_eq!(r, json!({ "ok": true, "applied": false }));
        assert_eq!(read(d, BLOCKLIST), "# mine\n\n198.51.100.1 # keep\n");
        let r = call(&client, "entry", out).await;
        assert_eq!(r, json!({ "ok": true, "applied": false, "missing": true }));
        let text = json!({ "list": "blocklist", "text": "# yours\n\n192.0.2.9\n" });
        assert_eq!(call(&client, "list_set", text).await["ok"], true);
    }
}
