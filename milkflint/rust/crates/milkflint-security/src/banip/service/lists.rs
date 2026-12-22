//! The allowlist and blocklist: read, written whole or an entry at a time
//! (the file and the loaded sets at once), an address unblocked or always
//! allowed. Blocklist entries that would reach what the household needs
//! (this browser, the router's networks, its gateway, DNS and time servers,
//! its package feeds) are refused.

use std::sync::Arc;

use milkflint_core::inet::{self, Ip};
use milkflint_sys::dns_path::bootstrap_servers;
use milkflint_sys::uci::UciValue;
use milkflint_sys::{Cmd, Runner};
use milkflint_ubus::{Bus, Call};
use serde_json::{Value, json};

use super::{ALLOWLIST, BLOCKLIST, Banip, Conf, DIR, PROTECTED, REPLY, fail, ok, str_max};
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
        milkflint_core::names::parse_mac(m).map(|b| {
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
    if n.is_empty() || !n.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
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
    (hexu(laddr)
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
    if h.len() == 8 {
        return Some(format!(
            "{}.{}.{}.{}",
            hex2(h, 6)?,
            hex2(h, 4)?,
            hex2(h, 2)?,
            hex2(h, 0)?
        ));
    }
    let mut b = [0_u8; 16];
    let mut k = 0;
    for w in 0..4_usize {
        for i in (0..4_usize).rev() {
            let byte = hex2(h, w.saturating_mul(8).saturating_add(i.saturating_mul(2)))?;
            if let Some(slot) = b.get_mut(k) {
                *slot = byte;
            }
            k = k.saturating_add(1);
        }
    }
    if let ([0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xff, 0xff], [w, x, y, z]) = (b.get(..12)?, b.get(12..)?)
    {
        return Some(format!("{w}.{x}.{y}.{z}"));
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
                    .filter(|p| !p.is_empty() && p.bytes().all(|c| c.is_ascii_digit()))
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
            for l in self.read(f).unwrap_or_default().split('\n') {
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
    async fn macs_of(&self, addrs: &[String]) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = Vec::new();
        let mut set = |a: &str, m: &str| match out.iter_mut().find(|(x, _)| x == a) {
            Some(slot) => m.clone_into(&mut slot.1),
            None => out.push((a.to_owned(), m.to_owned())),
        };
        for l in self.read("/proc/net/arp").unwrap_or_default().split('\n') {
            let f = uc::split_blank(l);
            let (ip, mac) = (
                f.first().copied().unwrap_or_default(),
                f.get(3).copied().unwrap_or_default(),
            );
            let mac_ok = mac.len() == 17
                && mac
                    .bytes()
                    .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c) || c == b':');
            if addrs.iter().any(|a| a == ip) && mac_ok && mac != "00:00:00:00:00:00" {
                set(ip, mac);
            }
        }
        let neigh = self
            .cmd(Cmd::new("/sbin/ip").args(["-6", "neigh", "show"]))
            .await;
        for l in neigh.split('\n') {
            let l = uc::c_str(l);
            let n = l
                .bytes()
                .take_while(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(c) || *c == b':')
                .count();
            if n == 0 || l.as_bytes().get(n) != Some(&b' ') {
                continue;
            }
            let addr = l.get(..n).unwrap_or_default();
            // the last " lladdr <17 characters>" after the address
            let rest = l.get(n..).unwrap_or_default();
            let mut found = None;
            // ` .* lladdr `: after the address's space, at least
            let mut from = 1;
            while let Some(i) = rest.get(from..).and_then(|r| r.find(" lladdr ")) {
                let at = from.saturating_add(i).saturating_add(8);
                let m = rest.get(at..at.saturating_add(17)).unwrap_or_default();
                if m.len() == 17
                    && m.bytes()
                        .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c) || c == b':')
                {
                    found = Some(m);
                }
                from = from.saturating_add(i).saturating_add(1);
            }
            if let Some(m) = found.filter(|_| addrs.iter().any(|a| a == addr)) {
                set(addr, m);
            }
        }
        out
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
            .map(|a| {
                let mac = macs
                    .iter()
                    .find(|(x, _)| x == a)
                    .map_or(Value::Null, |(_, m)| json!(m));
                json!({ "address": a, "what": "browser", "mac": mac })
            })
            .collect();
        if let Some(cached) = self.read_json(PROTECTED) {
            #[allow(clippy::cast_precision_loss, reason = "seconds since 1970")]
            let fresh = uc::plus(cached.get("until")).as_f64() > self.now() as f64;
            if let (true, Some(Value::Array(list))) = (fresh, cached.get("list")) {
                out.extend(list.iter().cloned());
                return out;
            }
        }
        let dump = Self::dump(bus).await;
        let mut list = Self::networks_around(&conf, &dump);
        let names = self.servers(&conf, &mut list);
        let wanted: Vec<String> = names.iter().map(|(n, _)| n.clone()).collect();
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
        for (n, whats) in &names {
            let mut kinds: Vec<&str> = Vec::new();
            for w in whats {
                if !kinds.contains(w) {
                    kinds.push(w);
                }
            }
            for a in uc::uniq(resolved.remove(n).unwrap_or_default()) {
                for w in &kinds {
                    list.push(json!({ "address": a, "what": w, "name": n }));
                }
            }
        }
        self.mkdir(DIR);
        let cache = json!({ "until": self.now().saturating_add(600), "list": list });
        let _: bool = self.write(PROTECTED, &milkflint_core::ucjson::to_string(&cache), 0o600);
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
    fn servers(&self, conf: &Conf, list: &mut Vec<Value>) -> Vec<(String, Vec<&'static str>)> {
        let mut names: Vec<(String, Vec<&'static str>)> = Vec::new();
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
                match names.iter_mut().find(|(n, _)| *n == host) {
                    Some(slot) => slot.1.push(what),
                    None => names.push((host, vec![what])),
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
            for l in self.read(&f).unwrap_or_default().split('\n') {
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
                    let mut ips = Vec::new();
                    if let Some(ip4) = &e.ip4 {
                        ips.push(ip4.clone());
                    }
                    if let Some(ip6) = &e.ip6 {
                        ips.push(ip6.clone());
                    }
                    ips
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
        let before = lists::parse_list(&self.read(path).unwrap_or_default());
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
    async fn unblock_addr(&self, addr: &str) -> Value {
        let n = lists::cidr(addr);
        let before = lists::parse_list(&self.read(BLOCKLIST).unwrap_or_default());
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
        let mut r = json!({ "applied": false });
        if !gone.is_empty() {
            let lines: Vec<String> = before
                .iter()
                .enumerate()
                .filter(|(i, _)| !gone.contains(i))
                .map(|(_, e)| e.text.clone())
                .collect();
            if let Some(x) = self.write_list("blocklist", &before, &lines).await {
                r = x;
            }
        }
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
            let _: bool = self.remove_element(&own, &uc::template(Some(e))).await;
        }
        let still = uc::uniq(
            hits.iter()
                .map(|h| uc::template(h.get("set")))
                .filter(|s| !s.starts_with("allowlist.") && !s.starts_with("blocklist.")),
        );
        let mut out = json!({
            "removed_lines": gone.iter().filter_map(|i| before.get(*i)).map(|e| e.value.clone()).collect::<Vec<_>>(),
            "removed_element": element.unwrap_or(Value::Null),
            "still": still,
        });
        if let (Some(o), Value::Object(extra)) = (out.as_object_mut(), r) {
            o.extend(extra);
        }
        out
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
    let before = lists::parse_list(&s.read(p).unwrap_or_default());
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
    ok(s.unblock_addr(addr).await)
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
    let out = s.unblock_addr(addr).await;
    let given = a
        .comment
        .as_deref()
        .filter(|c| c.len() <= 120 && !uc::trim(c).is_empty() && !c.contains(['\r', '\n', '#']));
    let comment = given.map_or_else(
        || format!("allowed on the banIP page {}", cmd_date(&s)),
        str::to_owned,
    );
    let r = s
        .entry_of(
            call.bus(),
            &wire::EntryArgs {
                list: Some("allowlist".into()),
                op: Some("add".into()),
                value: Some(addr.to_owned()),
                comment: Some(comment),
            },
        )
        .await;
    if r.get("error").is_some() {
        return r;
    }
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
    reason = "tests"
)]
mod tests {
    use super::*;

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
}
