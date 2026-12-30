//! Where devices' DNS lookups go on this router.
//!
//! A port of `features/dns/bin/dns-path.uc` (`lookups()`, `upstream()`,
//! `dns_targets()`), shared by the DNS page (`milkflint.dns`), Network
//! Quality's probe (`netquality`), and Test Bench (`bench-dns`). From
//! dnsmasq's running config with the files it includes, and the UDP
//! sockets in `/proc` for which program listens where. It only reads.
//!
//! The tests below are the pretend routers the ucode module was tested on
//! in a test VM, every check of theirs.

use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, SocketAddr};

use serde::Serialize;
use serde_json::Value;

use crate::Root;
use crate::uci::{Package, UciValue, values};

/// Hex-encoded little-endian IPv4 from `/proc/net/udp` (`0100007F` -> `127.0.0.1`).
fn v4_addr(h: &str) -> String {
    let byte = |off: usize| -> u8 {
        h.get(off..off.saturating_add(2))
            .and_then(|s| u8::from_str_radix(s, 16).ok())
            .unwrap_or(0)
    };
    format!("{}.{}.{}.{}", byte(6), byte(4), byte(2), byte(0))
}

/// The DNS page's dnsproxy (encrypted DNS) listens here.
pub const DNSPROXY_PORT: i64 = 5453;
const RESOLV_AUTO: &str = "/tmp/resolv.conf.d/resolv.conf.auto";
const MAX_TARGETS: usize = 4;
/// Socket owners remembered before the cache starts again.
const OWNERS_MAX: usize = 64;
/// How deep dnsmasq's included files are followed.
const MAX_DEPTH: usize = 4;

/// Encrypted DNS hosts whose addresses don't answer plain DNS, and a name
/// of the same resolver that does.
fn plain_host(host: &str) -> &str {
    match host {
        "cloudflare-dns.com" => "one.one.one.one",
        other => other,
    }
}

/// A server the probe times.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Target {
    /// The samples' and history's key.
    pub key: String,
    /// What the page shows.
    pub host: String,
    /// Where it's asked (`addr` or `addr#port`); `None` while a host name
    /// hasn't resolved.
    pub addr: Option<String>,
}

/// A `server=` of dnsmasq's for every domain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Server {
    addr: String,
    port: i64,
    file: String,
}

/// The running dnsmasq's DNS options.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dnsmasq {
    port: i64,
    noresolv: bool,
    resolvfile: String,
    servers: Vec<Server>,
}

/// A server dnsmasq forwards to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Forward {
    pub addr: String,
    pub port: i64,
    pub file: String,
    pub local: bool,
    pub program: Option<String>,
}

/// What answers on port 53 when dnsmasq doesn't.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Front {
    pub program: Option<String>,
    pub addr: String,
}

/// How an outside DNS program receives lookups.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum OutsideHow {
    /// Answers on port 53 in place of dnsmasq.
    Front,
    /// dnsmasq forwards lookups to it.
    Forward,
}

/// A DNS program on this router that MilkFlint didn't set up, which
/// devices' lookups reach (shown on the DNS page).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Outside {
    pub how: OutsideHow,
    pub program: Option<String>,
    pub addr: String,
    pub port: i64,
    pub file: Option<String>,
}

/// dnsmasq's upstream resolver, for `bench-dns` to ask directly.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Upstream {
    pub address: String,
    pub port: i64,
    pub kind: &'static str,
}

/// `lookups()`: dnsmasq, what's in front of it, where it forwards, and any
/// outside DNS program on the router.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lookups {
    pub dnsmasq: Option<Dnsmasq>,
    pub front: Option<Front>,
    pub forwards: Vec<Forward>,
    pub outside: Option<Outside>,
}

/// A UDP socket listening.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Sock {
    addr: Option<String>,
    port: i64,
    inode: String,
}

/// The module's caches, kept by a long-running caller: the dnsmasq
/// processes found last time, and which program owns which socket.
#[derive(Debug, Default)]
pub struct DnsPath {
    dnsmasq_pids: Vec<String>,
    owner_cache: HashMap<String, Option<String>>,
}

fn unquote(v: &str) -> &str {
    v.strip_prefix('"')
        .and_then(|x| x.strip_suffix('"'))
        .filter(|_| v.len() >= 2)
        .unwrap_or(v)
}

fn is_loopback(a: &str) -> bool {
    a.starts_with("127.") || a == "::1"
}

/// ucode's `int()` of a config value.
fn int(v: Option<&str>) -> Option<i64> {
    v.map_or(Some(0), milkflint_core::uc::int_text)
}

/// A `server=` value for every domain: (addr, port).
fn parse_server(v: Option<&str>) -> Option<(String, i64)> {
    let v = unquote(v.unwrap_or_default()).trim();
    if v.is_empty() || v.starts_with('/') {
        return None;
    }
    // @interface or @source address: not where the lookup goes
    let v = v.split('@').next().unwrap_or_default();
    let (addr, port) = match v.rsplit_once('#') {
        Some((a, p)) if (1..=5).contains(&p.len()) && p.bytes().all(|c| c.is_ascii_digit()) => {
            (a, int(Some(p))?)
        }
        _ => (v, 53),
    };
    let v4 = !addr.is_empty() && addr.bytes().all(|c| c.is_ascii_digit() || c == b'.');
    let v6 = addr.split_once(':').is_some_and(|(head, tail)| {
        head.bytes().all(|c| c.is_ascii_hexdigit())
            && tail
                .bytes()
                .all(|c| c.is_ascii_hexdigit() || c == b':' || c == b'.')
    });
    (v4 || v6).then(|| (addr.to_owned(), port))
}

/// The files of a `conf-dir=<dir>[,<extension>...]`, as dnsmasq picks
/// them.
fn conf_dir_files(root: &Root, arg: &str) -> Vec<String> {
    let mut parts = arg.split(',');
    let dir = parts.next().unwrap_or_default().trim();
    let (mut only, mut skip) = (Vec::new(), Vec::new());
    for e in parts.map(str::trim) {
        if let Some(ext) = e.strip_prefix('*') {
            only.push(ext);
        } else if !e.is_empty() {
            skip.push(e);
        }
    }
    root.list(dir)
        .into_iter()
        .filter(|f| {
            !(f.starts_with('.')
                || f.ends_with('~')
                || (f.len() > 1 && f.starts_with('#') && f.ends_with('#')))
        })
        .filter(|f| only.is_empty() || only.iter().any(|e| f.ends_with(e)))
        .filter(|f| !skip.iter().any(|e| f.ends_with(e)))
        .map(|f| format!("{dir}/{f}"))
        .collect()
}

/// A dnsmasq config file and the ones it includes.
fn read_conf(root: &Root, path: &str, conf: &mut Dnsmasq, seen: &mut Vec<String>, depth: usize) {
    if depth > MAX_DEPTH || seen.iter().any(|s| s == path) {
        return;
    }
    seen.push(path.to_owned());
    for line in root.read_or_empty(path).split('\n') {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (key, val) = match line.split_once('=') {
            Some((k, v)) => (k.trim(), Some(v.trim())),
            None => (line, None),
        };
        match key {
            "port" => {
                if let Some(p) = int(val).filter(|p| (0..=65_535).contains(p)) {
                    conf.port = p;
                }
            }
            "no-resolv" => conf.noresolv = true,
            "resolv-file" => {
                if let Some(v) = val.filter(|v| !v.is_empty()) {
                    unquote(v).clone_into(&mut conf.resolvfile);
                }
            }
            "server" => {
                if let Some((addr, port)) = parse_server(val) {
                    conf.servers.push(Server {
                        addr,
                        port,
                        file: path.to_owned(),
                    });
                }
            }
            "conf-file" | "servers-file" => {
                if let Some(v) = val.filter(|v| !v.is_empty()) {
                    read_conf(root, unquote(v), conf, seen, depth.saturating_add(1));
                }
            }
            "conf-dir" => {
                if let Some(v) = val.filter(|v| !v.is_empty()) {
                    for f in conf_dir_files(root, unquote(v)) {
                        read_conf(root, &f, conf, seen, depth.saturating_add(1));
                    }
                }
            }
            _ => {}
        }
    }
}

/// `/proc`'s processes, in its own order (by pid).
fn pids(root: &Root) -> Vec<String> {
    let mut p: Vec<String> = root
        .list("/proc")
        .into_iter()
        .filter(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        .collect();
    p.sort_by_key(|n| n.parse::<u64>().unwrap_or(u64::MAX));
    p
}

/// The UDP sockets listening on this router.
fn udp_sockets(root: &Root) -> Vec<Sock> {
    let mut out = Vec::new();
    for v6 in [false, true] {
        let file = if v6 {
            "/proc/net/udp6"
        } else {
            "/proc/net/udp"
        };
        for line in root.read_or_empty(file).split('\n') {
            let mut f = line.split_whitespace();
            let _slot = f.next();
            let (Some(local), Some(remote), Some(state), Some(inode)) =
                (f.next(), f.next(), f.next(), f.nth(5))
            else {
                continue;
            };
            // 07: unconnected, as a server's socket is; a query's is connected
            let remote_any = remote
                .strip_suffix(":0000")
                .is_some_and(|z| !z.is_empty() && z.bytes().all(|b| b == b'0'));
            if state != "07" || !remote_any {
                continue;
            }
            let Some((a, port)) = local
                .rsplit_once(':')
                .and_then(|(a, p)| Some((a, i64::from_str_radix(p, 16).ok()?)))
            else {
                continue;
            };
            let addr = if !v6 {
                (a.len() == 8).then(|| v4_addr(a))
            } else if a.bytes().all(|b| b == b'0') {
                Some("::".to_owned())
            } else if a == "00000000000000000000000001000000" {
                Some("::1".to_owned())
            } else {
                None
            };
            out.push(Sock {
                addr,
                port,
                inode: inode.to_owned(),
            });
        }
    }
    out
}

/// The socket on `port` a lookup to this router reaches: (program,
/// where to ask it). Loopback first, then any address, then an address
/// of its own.
fn listener(
    socks: &[Sock],
    progs: &HashMap<String, Option<String>>,
    port: i64,
    own_only: bool,
) -> Option<(Option<String>, String)> {
    let mut best = None;
    let mut rank = 9;
    for s in socks.iter().filter(|s| s.port == port) {
        let r = match s.addr.as_deref() {
            Some("127.0.0.1") => 0,
            Some("0.0.0.0" | "::") => 1,
            Some("::1") => 2,
            Some(_) if !own_only => 3,
            _ => 9,
        };
        if r < rank {
            rank = r;
            let program = progs
                .get(&s.inode)
                .cloned()
                .flatten()
                .filter(|p| !p.is_empty());
            let addr = if r <= 1 {
                "127.0.0.1".to_owned()
            } else {
                s.addr.clone().unwrap_or_default()
            };
            best = Some((program, addr));
        }
    }
    best
}

fn key_name(program: &str) -> String {
    program
        .bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-') {
                char::from(b)
            } else {
                '_'
            }
        })
        .take(32)
        .collect()
}

/// A DNS program on this router: keyed by its name and port.
fn local_target(addr: &str, port: i64, program: Option<&str>) -> Target {
    let name = program.filter(|p| !p.is_empty()).map(key_name);
    Target {
        key: name
            .as_ref()
            .map_or_else(|| format!("local:{port}"), |n| format!("local:{n}:{port}")),
        host: name.unwrap_or_else(|| format!("port {port}")),
        addr: Some(with_port(addr, port)),
    }
}

/// `addr#port`, or only the address on port 53.
fn with_port(addr: &str, port: i64) -> String {
    if port == 53 {
        addr.to_owned()
    } else {
        format!("{addr}#{port}")
    }
}

fn server_target(addr: &str, port: i64) -> Target {
    let a = with_port(addr, port);
    Target {
        key: a.clone(),
        host: addr.to_owned(),
        addr: Some(a),
    }
}

/// The `nameserver` addresses of a resolv.conf file.
fn nameservers(root: &Root, file: &str) -> Vec<IpAddr> {
    let blank = [' ', '\t'];
    root.read_or_empty(file)
        .split('\n')
        .filter_map(|line| line.strip_prefix("nameserver")?.strip_prefix(blank))
        .filter_map(|addr| addr.trim_matches(blank).parse().ok())
        .collect()
}

/// AdGuard Home filters in front (its monitor's state).
fn adguardhome_on(root: &Root) -> bool {
    root.read("/var/run/milkflint/adguardhome.json")
        .ok()
        .flatten()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .is_some_and(|v| v.get("state").and_then(Value::as_str) == Some("active"))
}

/// The DNS filter's front has the redirect (its monitor's state): the
/// lookups devices send the router go through it, on this port.
pub fn dnsfilter_port(root: &Root) -> Option<i64> {
    let state = root
        .read("/var/run/milkflint/dnsfilter.json")
        .ok()
        .flatten()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())?;
    if state.get("redirect").and_then(Value::as_bool) != Some(true) {
        return None;
    }
    state.get("port").and_then(Value::as_i64)
}

/// An encrypted DNS server's host: `(https|h3|tls|quic)://<[A-Za-z0-9.-]+>`
/// (`h3://` is dnsproxy's DNS over HTTPS on HTTP/3 only).
fn url_host(url: &str) -> Option<&str> {
    let rest = ["https://", "h3://", "tls://", "quic://"]
        .iter()
        .find_map(|p| url.strip_prefix(p))?;
    let n = rest
        .bytes()
        .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
        .count();
    rest.get(..n).filter(|h| !h.is_empty())
}

/// The plain DNS servers dnsproxy asks for its servers' own addresses.
///
/// `servers.bootstrap`: an address, a port and `udp://` optional. A server
/// it asks over TLS or HTTPS isn't among them: the names would go out
/// unencrypted, which whoever set it didn't want.
pub fn bootstrap_servers(dnsproxy: &Package) -> Vec<SocketAddr> {
    let mut out = Vec::new();
    for v in values(dnsproxy.get("servers", "bootstrap")) {
        let v = v.trim();
        let v = v.strip_prefix("udp://").unwrap_or(v);
        let server = v.parse::<SocketAddr>().ok().or_else(|| {
            let v6 = v.strip_prefix('[').and_then(|a| a.strip_suffix(']'));
            Some(SocketAddr::new(v6.unwrap_or(v).parse::<IpAddr>().ok()?, 53))
        });
        if let Some(s) = server.filter(|s| !out.contains(s)) {
            out.push(s);
        }
    }
    out
}

/// `text` as `<address>[#<port>]`, port 53 without one.
fn split_port(text: &str) -> Option<(&str, i64)> {
    let Some((addr, port)) = text.split_once('#') else {
        return Some((text, 53));
    };
    let ok = (1..=5).contains(&port.len()) && port.bytes().all(|c| c.is_ascii_digit());
    Some((addr, port.parse().ok().filter(|_| ok)?))
}

/// A server set in the probe's settings: an IPv4 address, `#port` optional.
fn manual(v: &str) -> Option<(&str, i64)> {
    split_port(v).filter(|(addr, _)| crate::vpn::is_ipv4(addr))
}

impl Forward {
    /// The DNS page's dnsproxy, going by its port and, where one is known,
    /// its program.
    fn is_dnsproxy(&self) -> bool {
        self.local
            && self.port == DNSPROXY_PORT
            && self.program.as_deref().is_none_or(|p| p == "dnsproxy")
    }
}

impl DnsPath {
    /// The configs running dnsmasqs were started with (`-C`): of the
    /// processes found last time, while each is there and each of `expected`
    /// has one. One started again since has another pid.
    fn running_confs(&mut self, root: &Root, expected: &[String]) -> Vec<String> {
        let mut confs = Vec::new();
        let check = |pid: &str, into: &mut Vec<String>| {
            let cmdline = root.read_or_empty(format!("/proc/{pid}/cmdline"));
            let argv: Vec<&str> = cmdline.split('\0').collect();
            let mut at = false;
            for (i, a) in argv.iter().enumerate() {
                if *a == "dnsmasq" || a.ends_with("/dnsmasq") {
                    at = true;
                } else if let Some(c) = argv
                    .get(i.saturating_add(1))
                    .filter(|c| at && *a == "-C" && !c.is_empty())
                {
                    into.push((*c).to_owned());
                    return true;
                }
            }
            false
        };
        let mut all = true;
        for pid in &self.dnsmasq_pids {
            all &= check(pid, &mut confs);
        }
        if all && !confs.is_empty() && expected.iter().all(|c| confs.contains(c)) {
            return confs;
        }
        confs.clear();
        let found: Vec<String> = pids(root)
            .into_iter()
            .filter(|pid| {
                root.read_or_empty(format!("/proc/{pid}/comm")).trim() == "dnsmasq"
                    && check(pid, &mut confs)
            })
            .collect();
        self.dnsmasq_pids = found;
        confs
    }

    /// The running dnsmasq's DNS options, `None` when no dnsmasq runs from
    /// OpenWrt's generated config; with several, the first with DNS on.
    fn dnsmasq_config(&mut self, root: &Root) -> Option<Dnsmasq> {
        let files = root.list("/var/etc").into_iter();
        let generated: Vec<String> = files
            .filter(|f| {
                let instance = f.strip_prefix("dnsmasq.conf.");
                instance.is_some_and(|i| !i.is_empty())
            })
            .map(|f| format!("/var/etc/{f}"))
            .collect();
        let running = self.running_confs(root, &generated);
        let mut best: Option<Dnsmasq> = None;
        for path in generated.iter().filter(|p| running.contains(p)) {
            let mut conf = Dnsmasq {
                port: 53,
                noresolv: false,
                resolvfile: RESOLV_AUTO.to_owned(),
                servers: Vec::new(),
            };
            read_conf(root, path, &mut conf, &mut Vec::new(), 0);
            if best.as_ref().is_none_or(|b| b.port == 0 && conf.port != 0) {
                best = Some(conf);
            }
        }
        best
    }

    /// The program with each of these sockets open (`None`: no process
    /// found), looking through `/proc`'s descriptors only for new ones.
    fn owners(&mut self, root: &Root, inodes: &[String]) -> HashMap<String, Option<String>> {
        let mut got: HashMap<String, Option<String>> = HashMap::new();
        let mut want: HashSet<&str> = HashSet::new();
        for i in inodes {
            if let Some(c) = self.owner_cache.get(i) {
                drop(got.insert(i.clone(), c.clone()));
            } else {
                let _: bool = want.insert(i.as_str());
            }
        }
        let mut missing = want.len();
        if missing > 0 {
            'pids: for pid in pids(root) {
                let mut comm: Option<String> = None;
                for fd in root.list(format!("/proc/{pid}/fd")) {
                    let Some(link) = root.link_target(format!("/proc/{pid}/fd/{fd}")) else {
                        continue;
                    };
                    let link = link.to_string_lossy();
                    let Some(inode) = link
                        .strip_prefix("socket:[")
                        .and_then(|l| l.strip_suffix(']'))
                        .filter(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
                    else {
                        continue;
                    };
                    if want.contains(inode) && !got.contains_key(inode) {
                        let name = comm.get_or_insert_with(|| {
                            root.read_or_empty(format!("/proc/{pid}/comm"))
                                .trim()
                                .to_owned()
                        });
                        drop(got.insert(
                            inode.to_owned(),
                            Some(name.clone()).filter(|n| !n.is_empty()),
                        ));
                        missing = missing.saturating_sub(1);
                    }
                }
                if missing == 0 {
                    break 'pids;
                }
            }
        }
        if self.owner_cache.len().saturating_add(inodes.len()) > OWNERS_MAX {
            self.owner_cache.clear();
        }
        for i in inodes {
            let v = got.get(i).cloned().flatten();
            drop(self.owner_cache.insert(i.clone(), v));
        }
        got
    }

    /// The sockets on these ports, and each one's program.
    fn listening(
        &mut self,
        root: &Root,
        ports: &[i64],
    ) -> (Vec<Sock>, HashMap<String, Option<String>>) {
        let mut socks = udp_sockets(root);
        socks.retain(|s| ports.contains(&s.port));
        let inodes: Vec<String> = socks.iter().map(|s| s.inode.clone()).collect();
        let programs = self.owners(root, &inodes);
        (socks, programs)
    }

    /// `lookups()`: where devices' lookups go.
    pub fn lookups(&mut self, root: &Root) -> Lookups {
        let dnsmasq = self.dnsmasq_config(root);
        let mut forwards: Vec<Forward> = dnsmasq
            .as_ref()
            .map_or(&[][..], |d| d.servers.as_slice())
            .iter()
            .map(|s| Forward {
                addr: s.addr.clone(),
                port: s.port,
                file: s.file.clone(),
                local: is_loopback(&s.addr),
                program: None,
            })
            .collect();
        let front_open = dnsmasq.as_ref().is_none_or(|d| d.port != 53);
        let mut ports: Vec<i64> = forwards
            .iter()
            .filter(|f| f.local)
            .map(|f| f.port)
            .collect();
        if front_open {
            ports.push(53);
        }
        let (socks, progs) = self.listening(root, &ports);
        for f in forwards.iter_mut().filter(|f| f.local) {
            f.program = listener(&socks, &progs, f.port, true).and_then(|(p, _)| p);
        }
        let front = if front_open {
            match listener(&socks, &progs, 53, false) {
                // dnsmasq itself, from a config not found above
                Some((Some(p), _)) if p == "dnsmasq" => None,
                Some((program, addr)) => Some(Front { program, addr }),
                None => dnsmasq.as_ref().map(|_| Front {
                    program: None,
                    addr: "127.0.0.1".to_owned(),
                }),
            }
        } else {
            None
        };
        let outside = if let Some(Front {
            program: Some(program),
            addr,
        }) = &front
        {
            Some(Outside {
                how: OutsideHow::Front,
                program: Some(program.clone()),
                addr: addr.clone(),
                port: 53,
                file: None,
            })
        } else {
            forwards
                .iter()
                .find(|f| f.local && !f.is_dnsproxy())
                .map(|f| Outside {
                    how: OutsideHow::Forward,
                    program: f.program.clone(),
                    addr: f.addr.clone(),
                    port: f.port,
                    file: Some(f.file.clone()),
                })
        };
        Lookups {
            dnsmasq,
            front,
            forwards,
            outside,
        }
    }

    /// `upstream()`: dnsmasq's upstream resolver for `bench-dns`, or `None`
    /// when a program answers port 53 in front of dnsmasq or none is configured.
    pub fn upstream(p: &Lookups, root: &Root) -> Option<Upstream> {
        if p.front.is_some() {
            return None;
        }
        if let Some(f) = p.forwards.first() {
            let kind = if f.is_dnsproxy() {
                "dnsproxy"
            } else {
                "server"
            };
            return Some(Upstream {
                address: f.addr.clone(),
                port: f.port,
                kind,
            });
        }
        if p.dnsmasq.as_ref().is_some_and(|d| d.noresolv) {
            return None;
        }
        let file = p
            .dnsmasq
            .as_ref()
            .map_or(RESOLV_AUTO, |d| d.resolvfile.as_str());
        nameservers(root, file).first().map(|addr| Upstream {
            address: addr.to_string(),
            port: 53,
            kind: "server",
        })
    }

    /// `dns_targets()`: the servers the probe times, the main one first.
    /// `manual`: a server set in the probe's settings; `dnsproxy`: its
    /// config; `resolve`: a host name's address.
    pub fn dns_targets(
        &mut self,
        root: &Root,
        dnsproxy: Option<&Package>,
        manual_server: Option<&Value>,
        resolve: &mut dyn FnMut(&str) -> Option<String>,
        path: &Lookups,
    ) -> Vec<Target> {
        let mut out: Vec<Target> = Vec::new();
        let add = |list: &mut Vec<Target>, t: Target| {
            if !list.iter().any(|x| x.key == t.key) {
                list.push(t);
            }
        };
        if let Some((addr, port)) = manual_server.and_then(Value::as_str).and_then(manual) {
            if is_loopback(addr) {
                let (socks, progs) = self.listening(root, &[port]);
                let program = listener(&socks, &progs, port, true).and_then(|(p, _)| p);
                add(&mut out, local_target(addr, port, program.as_deref()));
            } else {
                add(&mut out, server_target(addr, port));
            }
        } else if let Some(front) = &path.front {
            add(
                &mut out,
                local_target(&front.addr, 53, front.program.as_deref()),
            );
        } else {
            let get = |s: &str, o: &str| dnsproxy.and_then(|p| p.get(s, o));
            let dnsproxy_on = get("global", "enabled").and_then(UciValue::as_str) == Some("1");
            for f in &path.forwards {
                if f.is_dnsproxy() && (f.program.is_some() || dnsproxy_on) {
                    let before = out.len();
                    let urls = values(get("servers", "upstream"))
                        .into_iter()
                        .chain(values(get("servers", "fallback")));
                    for url in urls {
                        if let Some(host) = url_host(&url) {
                            let addr = resolve(plain_host(host));
                            add(
                                &mut out,
                                Target {
                                    key: host.to_owned(),
                                    host: host.to_owned(),
                                    addr,
                                },
                            );
                        }
                    }
                    if out.len() == before {
                        let program = f.program.as_deref().unwrap_or("dnsproxy");
                        add(&mut out, local_target(&f.addr, f.port, Some(program)));
                    }
                } else if f.local {
                    add(
                        &mut out,
                        local_target(&f.addr, f.port, f.program.as_deref()),
                    );
                } else if f.addr.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
                    add(&mut out, server_target(&f.addr, f.port));
                }
            }
            // the WAN's resolvers while dnsmasq reads them; also when none
            // of its servers can be asked (IPv6 only)
            if path.dnsmasq.as_ref().is_none_or(|d| !d.noresolv) || out.is_empty() {
                let file = path
                    .dnsmasq
                    .as_ref()
                    .map_or(RESOLV_AUTO, |d| d.resolvfile.as_str());
                if let Some(ns) = nameservers(root, file).iter().find(|a| a.is_ipv4()) {
                    add(&mut out, server_target(&ns.to_string(), 53));
                }
            }
        }
        if out.is_empty() {
            add(&mut out, server_target("127.0.0.1", 53));
        }
        out.truncate(MAX_TARGETS);
        if adguardhome_on(root) {
            out.push(Target {
                key: "adguardhome".to_owned(),
                host: "adguardhome".to_owned(),
                addr: Some("127.0.0.1#3053".to_owned()),
            });
        }
        if let Some(port) = dnsfilter_port(root) {
            out.push(Target {
                key: "dnsfilter".to_owned(),
                host: "dnsfilter".to_owned(),
                addr: Some(format!("127.0.0.1#{port}")),
            });
        }
        out
    }
}

#[cfg(test)]
#[allow(
    clippy::panic_in_result_fn,
    clippy::let_underscore_must_use,
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    clippy::too_many_lines,
    reason = "tests"
)]
mod tests {
    use super::*;
    use crate::uci::Uci;
    use serde_json::json;
    use std::fmt::Write as _;

    /// A pretend router (as `dns-path-test.uc` made them): OpenWrt's
    /// generated dnsmasq config with `extra`, dnsmasq in its jail unless
    /// `dnsmasq` is `Some("off")` (`Some(conf)`: started with that config),
    /// sockets `(addr, port, pid, program, v6)`.
    struct Pretend {
        _dir: tempfile::TempDir,
        root: Root,
    }

    fn generated(extra: &str) -> String {
        format!(
            "# auto-generated config file from /etc/config/dhcp\nconf-file=/etc/dnsmasq.conf\n\
             domain-needed\nlocalise-queries\nread-ethers\nenable-ubus=dnsmasq\nexpand-hosts\nbind-dynamic\nlocal-service\n\
             cache-size=1000\ndomain=lan\nlocal=/lan/\n{extra}conf-dir=/tmp/dnsmasq.cfg01411c.d\nuser=dnsmasq\ngroup=dnsmasq\n\n\
             conf-file=/usr/share/dnsmasq/rfc6761.conf\n"
        )
    }
    const AUTO: &str = "resolv-file=/tmp/resolv.conf.d/resolv.conf.auto\n";
    const RESOLV: &str = "# Interface wan\nnameserver 192.0.2.53\nnameserver 192.0.2.54\n";
    const CTRLD: &str = "# GENERATED BY ctrld - DO NOT MODIFY\nno-resolv\nserver=127.0.0.1#5354\nadd-mac\nadd-subnet=32,128\nmax-cache-ttl=0\n";
    const DNSPROXY_UCI: &str = "config dnsproxy 'global'\n\toption enabled '1'\n\nconfig dnsproxy 'servers'\n\tlist upstream 'https://cloudflare-dns.com/dns-query'\n\tlist fallback 'tls://dns.quad9.net'\n";
    const JAIL: &str = "/sbin/ujail\0-t\x005\0-n\0dnsmasq\0-u\0-l\0-r\0/var/etc/dnsmasq.conf.cfg01411c\0-w\0/var/run/dnsmasq/\0--\0";

    fn put(root: &Root, path: &str, text: &str) {
        let p = root.path(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    fn hexaddr(a: &str) -> String {
        let p: Vec<u8> = a.split('.').map(|x| x.parse().unwrap()).collect();
        format!("{:02X}{:02X}{:02X}{:02X}", p[3], p[2], p[1], p[0])
    }

    type Socket<'a> = (&'a str, u16, u32, &'a str, bool);

    fn pretend(files: &[(&str, &str)], sockets: &[Socket<'_>], dnsmasq: Option<&str>) -> Pretend {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        put(
            &root,
            "/etc/dnsmasq.conf",
            "# Change the following lines if you want dnsmasq to serve SRV records.\n#srv-host=_ldap._tcp.example.com,ldapserver.example.com,389\n",
        );
        put(
            &root,
            "/usr/share/dnsmasq/rfc6761.conf",
            "server=/bind/\nserver=/invalid/\n",
        );
        std::fs::create_dir_all(root.path("/tmp/dnsmasq.cfg01411c.d")).unwrap();
        put(&root, "/etc/config/dhcp", "");
        put(&root, "/var/run/dnsmasq/dnsmasq.cfg01411c.pid", "1\n");
        for (path, text) in files {
            put(&root, path, text);
        }
        let mut socks: Vec<Socket<'_>> = sockets.to_vec();
        if dnsmasq != Some("off") {
            let conf = dnsmasq.unwrap_or("/var/etc/dnsmasq.conf.cfg01411c");
            let argv = format!(
                "/usr/sbin/dnsmasq\0-C\0{conf}\0-k\0-x\0/var/run/dnsmasq/dnsmasq.cfg01411c.pid\0"
            );
            put(&root, "/proc/100/comm", "dnsmasq\n");
            put(&root, "/proc/100/cmdline", &format!("{JAIL}{argv}"));
            put(&root, "/proc/101/comm", "dnsmasq\n");
            put(&root, "/proc/101/cmdline", &argv);
            socks.push(("127.0.0.1", 53, 101, "dnsmasq", false));
            socks.push(("192.168.1.1", 53, 101, "dnsmasq", false));
        }
        let mut udp = String::from(
            "   sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode ref pointer drops\n",
        );
        let mut udp6 = String::from(
            "  sl  local_address                         remote_address                        st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode ref pointer drops\n",
        );
        writeln!(udp, "  900: {}:{:04X} 0202000A:0035 01 00000000:00000000 00:00000000 00000000   453        0 4999 2 0000000000000000 0", hexaddr("10.0.2.15"), 5354).unwrap();
        for (i, (addr, port, pid, program, v6)) in socks.iter().enumerate() {
            let inode = 5000 + i;
            if *v6 {
                writeln!(udp6, "  {i}: 00000000000000000000000000000000:{port:04X} 00000000000000000000000000000000:0000 07 00000000:00000000 00:00000000 00000000     0        0 {inode} 2 0000000000000000 0").unwrap();
            } else {
                writeln!(udp, "  {i}: {}:{port:04X} 00000000:0000 07 00000000:00000000 00:00000000 00000000     0        0 {inode} 2 0000000000000000 0", hexaddr(addr)).unwrap();
            }
            put(&root, &format!("/proc/{pid}/comm"), &format!("{program}\n"));
            std::fs::create_dir_all(root.path(format!("/proc/{pid}/fd"))).unwrap();
            drop(std::os::unix::fs::symlink(
                "/dev/null",
                root.path(format!("/proc/{pid}/fd/0")),
            ));
            std::os::unix::fs::symlink(
                format!("socket:[{inode}]"),
                root.path(format!("/proc/{pid}/fd/{}", 10 + i)),
            )
            .unwrap();
        }
        std::fs::create_dir_all(root.path("/proc/1/fd")).unwrap();
        put(&root, "/proc/1/comm", "procd\n");
        put(&root, "/proc/net/udp", &udp);
        put(&root, "/proc/net/udp6", &udp6);
        Pretend { _dir: dir, root }
    }

    fn targets(p: &Pretend, manual: Option<&str>) -> Value {
        let mut d = DnsPath::default();
        let path = d.lookups(&p.root);
        let dnsproxy = Uci::new(p.root.clone()).load("dnsproxy").ok().flatten();
        let mut resolve = |h: &str| match h {
            "one.one.one.one" => Some("1.1.1.1".to_owned()),
            "dns.quad9.net" => Some("9.9.9.9".to_owned()),
            _ => None,
        };
        let m = manual.map(|s| json!(s));
        serde_json::to_value(d.dns_targets(
            &p.root,
            dnsproxy.as_ref(),
            m.as_ref(),
            &mut resolve,
            &path,
        ))
        .unwrap()
    }

    fn keys(v: &Value) -> Vec<String> {
        v.as_array()
            .unwrap()
            .iter()
            .map(|t| t["key"].as_str().unwrap().to_owned())
            .collect()
    }

    /// Test Bench's upstream on `p`.
    fn upstream(p: &Pretend) -> Option<Upstream> {
        DnsPath::upstream(&DnsPath::default().lookups(&p.root), &p.root)
    }

    fn server(address: &str, port: i64, kind: &'static str) -> Upstream {
        Upstream {
            address: address.into(),
            port,
            kind,
        }
    }

    fn outside_program(p: &Pretend) -> Option<String> {
        DnsPath::default().lookups(&p.root).outside?.program
    }

    #[test]
    fn the_dns_pages_own_setups() {
        let p = pretend(
            &[
                (
                    "/var/etc/dnsmasq.conf.cfg01411c",
                    &generated("no-resolv\nserver=127.0.0.1#5453\n"),
                ),
                ("/etc/config/dnsproxy", DNSPROXY_UCI),
            ],
            &[("127.0.0.1", 5453, 200, "dnsproxy", false)],
            None,
        );
        let l = DnsPath::default().lookups(&p.root);
        assert_eq!(l.front, None);
        assert_eq!(l.outside, None, "encrypted: nothing from outside");
        assert_eq!(
            l.forwards,
            vec![Forward {
                addr: "127.0.0.1".into(),
                port: 5453,
                file: "/var/etc/dnsmasq.conf.cfg01411c".into(),
                local: true,
                program: Some("dnsproxy".into())
            }]
        );
        assert_eq!(
            targets(&p, None),
            json!([{"key": "cloudflare-dns.com", "host": "cloudflare-dns.com", "addr": "1.1.1.1"}, {"key": "dns.quad9.net", "host": "dns.quad9.net", "addr": "9.9.9.9"}])
        );
        assert_eq!(
            upstream(&p),
            Some(server("127.0.0.1", 5453, "dnsproxy")),
            "encrypted: the test bench's upstream is dnsproxy"
        );

        let p = pretend(
            &[(
                "/var/etc/dnsmasq.conf.cfg01411c",
                &generated(
                    "no-resolv\nserver=9.9.9.9\nserver=149.112.112.112\nserver=2620:fe::fe\nserver=/corp.example/10.0.0.1\n",
                ),
            )],
            &[],
            None,
        );
        let l = DnsPath::default().lookups(&p.root);
        assert_eq!(l.outside, None, "static: nothing from outside");
        assert_eq!(
            l.forwards
                .iter()
                .map(|f| (f.addr.as_str(), f.port, f.local))
                .collect::<Vec<_>>(),
            vec![
                ("9.9.9.9", 53, false),
                ("149.112.112.112", 53, false),
                ("2620:fe::fe", 53, false)
            ]
        );
        assert_eq!(
            targets(&p, None),
            json!([{"key": "9.9.9.9", "host": "9.9.9.9", "addr": "9.9.9.9"}, {"key": "149.112.112.112", "host": "149.112.112.112", "addr": "149.112.112.112"}])
        );
        assert_eq!(
            upstream(&p),
            Some(server("9.9.9.9", 53, "server")),
            "static: the test bench's upstream is its first server"
        );

        let p = pretend(
            &[
                (
                    "/var/etc/dnsmasq.conf.cfg01411c",
                    &generated("no-resolv\nserver=2620:fe::fe\n"),
                ),
                ("/tmp/resolv.conf.d/resolv.conf.auto", RESOLV),
            ],
            &[],
            None,
        );
        assert_eq!(keys(&targets(&p, None)), ["192.0.2.53"]);

        let p = pretend(
            &[
                ("/var/etc/dnsmasq.conf.cfg01411c", &generated(AUTO)),
                ("/tmp/resolv.conf.d/resolv.conf.auto", RESOLV),
            ],
            &[],
            None,
        );
        let l = DnsPath::default().lookups(&p.root);
        assert_eq!(
            l.dnsmasq.as_ref().map(|d| (d.noresolv, d.port)),
            Some((false, 53))
        );
        assert_eq!((l.forwards, l.outside), (Vec::new(), None));
        assert_eq!(
            targets(&p, None),
            json!([{"key": "192.0.2.53", "host": "192.0.2.53", "addr": "192.0.2.53"}])
        );
        assert_eq!(
            upstream(&p),
            Some(server("192.0.2.53", 53, "server")),
            "automatic: the test bench's upstream is the WAN's first resolver"
        );

        let p = pretend(
            &[
                ("/var/etc/dnsmasq.conf.cfg01411c", &generated(AUTO)),
                ("/tmp/resolv.conf.d/resolv.conf.auto", RESOLV),
                (
                    "/var/run/milkflint/adguardhome.json",
                    "{\"state\":\"active\"}",
                ),
            ],
            &[("127.0.0.1", 3053, 300, "AdGuardHome", false)],
            None,
        );
        assert_eq!(
            DnsPath::default().lookups(&p.root).outside,
            None,
            "MilkFlint's AdGuard Home: not from outside"
        );
        assert_eq!(
            targets(&p, None),
            json!([{"key": "192.0.2.53", "host": "192.0.2.53", "addr": "192.0.2.53"}, {"key": "adguardhome", "host": "adguardhome", "addr": "127.0.0.1#3053"}])
        );

        // the DNS filter's front, while it has the redirect
        let state = |redirect: bool| {
            format!("{{\"state\":\"filtering\",\"redirect\":{redirect},\"port\":5470}}")
        };
        for (redirect, filtered) in [(true, true), (false, false)] {
            let state = state(redirect);
            let p = pretend(
                &[
                    ("/var/etc/dnsmasq.conf.cfg01411c", &generated(AUTO)),
                    ("/tmp/resolv.conf.d/resolv.conf.auto", RESOLV),
                    ("/var/run/milkflint/dnsfilter.json", &state),
                ],
                &[("0.0.0.0", 5470, 301, "milkflint-dns", false)],
                None,
            );
            assert_eq!(DnsPath::default().lookups(&p.root).outside, None);
            let mut want =
                vec![json!({"key": "192.0.2.53", "host": "192.0.2.53", "addr": "192.0.2.53"})];
            if filtered {
                want.push(
                    json!({"key": "dnsfilter", "host": "dnsfilter", "addr": "127.0.0.1#5470"}),
                );
            }
            assert_eq!(targets(&p, None), Value::Array(want));
        }

        let p = pretend(
            &[
                (
                    "/var/etc/dnsmasq.conf.cfg01411c",
                    &generated("no-resolv\nserver=127.0.0.1#5453\n"),
                ),
                (
                    "/tmp/resolv.conf.d/resolv.conf.auto",
                    "# Interface lan\nnameserver 192.168.0.1\n",
                ),
            ],
            &[],
            Some("off"),
        );
        let l = DnsPath::default().lookups(&p.root);
        assert_eq!(
            (l.dnsmasq, l.front, l.forwards.len(), l.outside),
            (None, None, 0, None)
        );
        assert_eq!(keys(&targets(&p, None)), ["192.168.0.1"]);
    }

    #[test]
    fn dns_programs_from_outside() {
        let p = pretend(
            &[
                ("/var/etc/dnsmasq.conf.cfg01411c", &generated(AUTO)),
                ("/tmp/resolv.conf.d/resolv.conf.auto", RESOLV),
                ("/tmp/dnsmasq.cfg01411c.d/ctrld.conf", CTRLD),
            ],
            &[("127.0.0.1", 5354, 400, "ctrld", false)],
            None,
        );
        let l = DnsPath::default().lookups(&p.root);
        assert_eq!(l.dnsmasq.map(|d| d.noresolv), Some(true));
        assert_eq!(l.front, None);
        assert_eq!(
            l.outside,
            Some(Outside {
                how: OutsideHow::Forward,
                program: Some("ctrld".into()),
                addr: "127.0.0.1".into(),
                port: 5354,
                file: Some("/tmp/dnsmasq.cfg01411c.d/ctrld.conf".into())
            }),
            "ctrld: its file in dnsmasq's folder sends every lookup to it"
        );
        assert_eq!(
            targets(&p, None),
            json!([{"key": "local:ctrld:5354", "host": "ctrld", "addr": "127.0.0.1#5354"}])
        );
        assert_eq!(
            upstream(&p),
            Some(server("127.0.0.1", 5354, "server")),
            "ctrld: the test bench's upstream is ctrld, from dnsmasq's folder"
        );

        let p = pretend(
            &[
                (
                    "/var/etc/dnsmasq.conf.cfg01411c",
                    &generated("no-resolv\nserver=127.0.0.1#5453\n"),
                ),
                ("/etc/config/dnsproxy", DNSPROXY_UCI),
                ("/tmp/dnsmasq.cfg01411c.d/ctrld.conf", CTRLD),
            ],
            &[
                ("127.0.0.1", 5453, 200, "dnsproxy", false),
                ("127.0.0.1", 5354, 400, "ctrld", false),
            ],
            None,
        );
        assert_eq!(outside_program(&p).as_deref(), Some("ctrld"));
        assert_eq!(
            keys(&targets(&p, None)),
            ["cloudflare-dns.com", "dns.quad9.net", "local:ctrld:5354"]
        );

        let p = pretend(
            &[(
                "/var/etc/dnsmasq.conf.cfg01411c",
                &generated("no-resolv\nserver=127.0.0.1#5053\nserver=127.0.0.1#5054\n"),
            )],
            &[
                ("127.0.0.1", 5053, 500, "https-dns-proxy", false),
                ("127.0.0.1", 5054, 501, "https-dns-proxy", false),
            ],
            None,
        );
        assert_eq!(outside_program(&p).as_deref(), Some("https-dns-proxy"));
        assert_eq!(
            targets(&p, None),
            json!([{"key": "local:https-dns-proxy:5053", "host": "https-dns-proxy", "addr": "127.0.0.1#5053"}, {"key": "local:https-dns-proxy:5054", "host": "https-dns-proxy", "addr": "127.0.0.1#5054"}])
        );

        let p = pretend(
            &[(
                "/var/etc/dnsmasq.conf.cfg01411c",
                &generated("no-resolv\nserver=127.0.0.1#5453\n"),
            )],
            &[("127.0.0.1", 5453, 600, "stubby", false)],
            None,
        );
        assert_eq!(outside_program(&p).as_deref(), Some("stubby"));
        assert_eq!(keys(&targets(&p, None)), ["local:stubby:5453"]);
        assert_eq!(
            upstream(&p).map(|u| u.kind),
            Some("server"),
            "stubby on dnsproxy's port: the test bench doesn't take it for dnsproxy"
        );

        let p = pretend(
            &[
                (
                    "/var/etc/dnsmasq.conf.cfg01411c",
                    &generated(&format!("port=54\n{AUTO}")),
                ),
                ("/tmp/resolv.conf.d/resolv.conf.auto", RESOLV),
            ],
            &[("", 53, 700, "AdGuardHome", true)],
            None,
        );
        // dnsmasq moved to 54: its sockets there, not on 53
        let udp = p
            .root
            .read("/proc/net/udp")
            .unwrap()
            .unwrap()
            .replace(":0035 ", ":0036 ");
        put(&p.root, "/proc/net/udp", &udp);
        let l = DnsPath::default().lookups(&p.root);
        assert_eq!(
            l.front,
            Some(Front {
                program: Some("AdGuardHome".into()),
                addr: "127.0.0.1".into()
            })
        );
        assert_eq!(
            l.outside,
            Some(Outside {
                how: OutsideHow::Front,
                program: Some("AdGuardHome".into()),
                addr: "127.0.0.1".into(),
                port: 53,
                file: None
            })
        );
        assert_eq!(
            targets(&p, None),
            json!([{"key": "local:AdGuardHome:53", "host": "AdGuardHome", "addr": "127.0.0.1"}])
        );
        assert_eq!(
            upstream(&p),
            None,
            "AdGuard Home in front: no upstream of dnsmasq's to compare"
        );

        let p = pretend(
            &[
                (
                    "/var/etc/dnsmasq.conf.cfg01411c",
                    &generated(&format!("port=0\n{AUTO}")),
                ),
                ("/tmp/resolv.conf.d/resolv.conf.auto", RESOLV),
            ],
            &[],
            None,
        );
        let udp: String = p
            .root
            .read("/proc/net/udp")
            .unwrap()
            .unwrap()
            .lines()
            .filter(|l| !l.contains(":0035 "))
            .fold(String::new(), |mut acc, l| {
                acc.push_str(l);
                acc.push('\n');
                acc
            });
        put(&p.root, "/proc/net/udp", &udp);
        let l = DnsPath::default().lookups(&p.root);
        assert_eq!(
            l.front,
            Some(Front {
                program: None,
                addr: "127.0.0.1".into()
            })
        );
        assert_eq!(l.outside, None);
        assert_eq!(keys(&targets(&p, None)), ["local:53"]);
    }

    #[test]
    fn dnsmasqs_files() {
        let p = pretend(
            &[
                (
                    "/var/etc/dnsmasq.conf.cfg01411c",
                    &generated(&format!(
                        "{AUTO}conf-dir=/tmp/only-conf.d,*.conf\nconf-dir=/tmp/no-bak.d,.bak\nservers-file=/tmp/servers\n"
                    )),
                ),
                ("/tmp/resolv.conf.d/resolv.conf.auto", RESOLV),
                ("/etc/dnsmasq.conf", "no-resolv\nserver=10.1.1.1#53@eth1\n"),
                ("/tmp/only-conf.d/a.conf", "server=10.2.2.2\n"),
                ("/tmp/only-conf.d/b.bak", "server=10.3.3.3\n"),
                ("/tmp/no-bak.d/c.conf", "server=10.4.4.4#5300\n"),
                ("/tmp/no-bak.d/d.bak", "server=10.5.5.5\n"),
                ("/tmp/no-bak.d/.hidden", "server=10.6.6.6\n"),
                ("/tmp/no-bak.d/e~", "server=10.7.7.7\n"),
                ("/tmp/servers", "server=10.8.8.8\n"),
            ],
            &[],
            None,
        );
        let l = DnsPath::default().lookups(&p.root);
        assert_eq!(l.dnsmasq.as_ref().map(|d| d.noresolv), Some(true));
        assert_eq!(
            l.forwards
                .iter()
                .map(|f| format!("{}#{}", f.addr, f.port))
                .collect::<Vec<_>>(),
            ["10.1.1.1#53", "10.2.2.2#53", "10.4.4.4#5300", "10.8.8.8#53"]
        );
        let t = targets(&p, None);
        assert_eq!(
            t.as_array()
                .unwrap()
                .iter()
                .map(|x| x["addr"].as_str().unwrap())
                .collect::<Vec<_>>(),
            ["10.1.1.1", "10.2.2.2", "10.4.4.4#5300", "10.8.8.8"]
        );

        let p = pretend(
            &[
                (
                    "/var/etc/dnsmasq.conf.cfg01411c",
                    &generated("no-resolv\nserver=127.0.0.1#5354\n"),
                ),
                ("/tmp/resolv.conf.d/resolv.conf.auto", RESOLV),
            ],
            &[],
            Some("/tmp/my-dnsmasq.conf"),
        );
        let l = DnsPath::default().lookups(&p.root);
        assert_eq!(
            (l.dnsmasq.is_none(), l.front.is_none(), l.outside),
            (true, true, None),
            "dnsmasq running from a config of its own: not taken for a program from outside"
        );
        assert_eq!(keys(&targets(&p, None)), ["192.0.2.53"]);

        let p = pretend(&[], &[], Some("off"));
        assert_eq!(DnsPath::default().lookups(&p.root).dnsmasq, None);
        assert_eq!(keys(&targets(&p, None)), ["127.0.0.1"]);
    }

    #[test]
    fn a_server_chosen_in_the_settings() {
        let p = pretend(
            &[
                ("/var/etc/dnsmasq.conf.cfg01411c", &generated(AUTO)),
                ("/tmp/resolv.conf.d/resolv.conf.auto", RESOLV),
            ],
            &[("127.0.0.1", 5335, 800, "unbound", false)],
            None,
        );
        assert_eq!(
            targets(&p, Some("127.0.0.1#5335")),
            json!([{"key": "local:unbound:5335", "host": "unbound", "addr": "127.0.0.1#5335"}])
        );
        assert_eq!(
            targets(&p, Some("192.168.1.5")),
            json!([{"key": "192.168.1.5", "host": "192.168.1.5", "addr": "192.168.1.5"}])
        );
        assert_eq!(
            keys(&targets(&p, Some("not an address; rm -rf /"))),
            ["192.0.2.53"]
        );

        let p = pretend(
            &[(
                "/var/etc/dnsmasq.conf.cfg01411c",
                &generated("no-resolv\nserver=127.0.0.1#5300\n"),
            )],
            &[("127.0.0.1", 5300, 900, "my dns:proxy", false)],
            None,
        );
        assert_eq!(keys(&targets(&p, None)), ["local:my_dns_proxy:5300"]);
    }

    #[test]
    fn files_as_dnsmasq_reads_them() {
        let p = pretend(
            &[
                (
                    "/var/etc/dnsmasq.conf.cfg01411c",
                    &generated(
                        "port\nport=70000\nport=x\nresolv-file=\nconf-file=\nconf-dir\nconf-file=/tmp/loop\nconf-dir=/tmp/d,\n",
                    ),
                ),
                // it includes itself, and one that includes one that ... six deep
                (
                    "/tmp/loop",
                    "conf-file=/tmp/loop\nport=5300\nconf-file=/tmp/2\n",
                ),
                ("/tmp/2", "conf-file=/tmp/3\n"),
                ("/tmp/3", "conf-file=/tmp/4\n"),
                ("/tmp/4", "server=10.0.0.4\nconf-file=/tmp/5\n"),
                ("/tmp/5", "server=10.0.0.5\n"),
                ("/tmp/d/#x#", "server=10.0.0.6\n"),
            ],
            &[],
            None,
        );
        let l = DnsPath::default().lookups(&p.root);
        let conf = l.dnsmasq.unwrap();
        assert_eq!((conf.port, conf.resolvfile.as_str()), (5300, RESOLV_AUTO));
        let servers: Vec<_> = l.forwards.iter().map(|f| f.addr.as_str()).collect();
        assert_eq!(servers, ["10.0.0.4"]);
    }

    #[test]
    fn a_second_dnsmasq_with_dns_on_is_the_one() {
        let p = pretend(
            &[
                ("/var/etc/dnsmasq.conf.cfg01411c", &generated("port=0\n")),
                ("/var/etc/dnsmasq.conf.guest", "server=10.0.0.1\n"),
                ("/var/etc/dnsmasq.conf.old", "server=10.0.0.9\n"),
                ("/proc/300/comm", "dnsmasq\n"),
                (
                    "/proc/300/cmdline",
                    "/usr/sbin/dnsmasq\0-C\0/var/etc/dnsmasq.conf.guest\0",
                ),
            ],
            &[],
            None,
        );
        let mut path = DnsPath::default();
        for _ in 0..2 {
            let l = path.lookups(&p.root);
            let servers: Vec<_> = l.forwards.iter().map(|f| f.addr.as_str()).collect();
            assert_eq!(servers, ["10.0.0.1"]);
        }
        // they've gone: looked for again
        for pid in [100, 101, 300] {
            std::fs::remove_dir_all(p.root.path(format!("/proc/{pid}"))).unwrap();
        }
        assert_eq!(path.lookups(&p.root).dnsmasq, None);
    }

    /// Each `config dnsmasq` of `/etc/config/dhcp` has a dnsmasq of its
    /// own, and procd starts one again without the others.
    #[test]
    fn a_dnsmasq_started_again_beside_another_is_found() {
        const MAIN: &str = "/var/etc/dnsmasq.conf.cfg01411c";
        const GUEST: &str = "/var/etc/dnsmasq.conf.guest";
        let p = pretend(
            &[
                (MAIN, &generated("server=10.0.0.1\n")),
                (GUEST, "server=10.0.0.2\n"),
            ],
            &[],
            None,
        );
        let start = |pid: u32, conf: &str| {
            put(&p.root, &format!("/proc/{pid}/comm"), "dnsmasq\n");
            let argv = format!("/usr/sbin/dnsmasq\0-C\0{conf}\0");
            put(&p.root, &format!("/proc/{pid}/cmdline"), &argv);
        };
        let stop = |pid: u32| {
            std::fs::remove_dir_all(p.root.path(format!("/proc/{pid}"))).unwrap();
        };
        let asked = |path: &mut DnsPath| {
            let forwards = path.lookups(&p.root).forwards;
            forwards.into_iter().map(|f| f.addr).collect::<Vec<_>>()
        };
        start(300, GUEST);
        let mut path = DnsPath::default();
        assert_eq!(asked(&mut path), ["10.0.0.1"]);
        // the processes known are all there, one for each config: /proc
        // isn't read through again
        start(200, MAIN);
        assert_eq!(asked(&mut path), ["10.0.0.1"]);
        assert_eq!(path.dnsmasq_pids, ["100", "101", "300"]);
        stop(200);

        stop(100);
        stop(101);
        assert_eq!(asked(&mut path), ["10.0.0.2"], "stopped");
        start(400, MAIN);
        assert_eq!(asked(&mut path), ["10.0.0.1"], "started again");
    }

    #[test]
    fn sockets_as_the_kernel_lists_them() {
        let p = pretend(&[], &[], Some("off"));
        let line = |local: &str| {
            format!(
                "  1: {local} 00000000:0000 07 00000000:00000000 00:00000000 00000000 0 0 7 2\n"
            )
        };
        let v4: String = ["0100007F:0035", "0100007F", "0100007F:zz", "01:0036"]
            .map(line)
            .concat();
        put(&p.root, "/proc/net/udp", &v4);
        let v6: String = [
            "00000000000000000000000001000000:0035",
            "FE800000000000000000000000000001:0035",
        ]
        .map(line)
        .concat();
        put(&p.root, "/proc/net/udp6", &v6);
        let found: Vec<_> = udp_sockets(&p.root)
            .into_iter()
            .map(|s| (s.addr, s.port))
            .collect();
        let at = |a: &str| Some(a.to_owned());
        assert_eq!(
            found,
            [
                (at("127.0.0.1"), 53),
                (None, 54),
                (at("::1"), 53),
                (None, 53)
            ]
        );
        // asked by the best: loopback, any address, ::1, one of its own
        let sock = |addr: Option<&str>| Sock {
            addr: addr.map(str::to_owned),
            port: 53,
            inode: "7".to_owned(),
        };
        let asked = |addrs: &[Option<&str>], own_only| {
            let socks: Vec<_> = addrs.iter().map(|a| sock(*a)).collect();
            listener(&socks, &HashMap::new(), 53, own_only).map(|(_, a)| a)
        };
        assert_eq!(
            asked(&[Some("10.0.0.1"), Some("::1"), Some("::")], false),
            at("127.0.0.1")
        );
        assert_eq!(asked(&[Some("10.0.0.1"), Some("::1")], false), at("::1"));
        assert_eq!(asked(&[None, Some("10.0.0.1")], false), at("10.0.0.1"));
        assert_eq!(asked(&[None, Some("10.0.0.1")], true), None);
    }

    #[test]
    fn socket_owners_are_remembered_for_a_while() {
        let p = pretend(&[], &[("127.0.0.1", 53, 9, "one", false)], Some("off"));
        let mut path = DnsPath::default();
        let owner = |path: &mut DnsPath| path.owners(&p.root, &["5000".to_owned()])["5000"].clone();
        assert_eq!(owner(&mut path).as_deref(), Some("one"));
        put(&p.root, "/proc/9/comm", "two\n");
        assert_eq!(owner(&mut path).as_deref(), Some("one"));
        // many others come, and it's looked up again
        let others: Vec<String> = (0..OWNERS_MAX).map(|n| n.to_string()).collect();
        let _ = path.owners(&p.root, &others);
        assert_eq!(owner(&mut path).as_deref(), Some("two"));
    }

    #[test]
    fn the_wans_own_servers() {
        let auto = "/tmp/resolv.conf.d/resolv.conf.auto";
        let conf = "/var/etc/dnsmasq.conf.cfg01411c";
        let with = |options: &str, resolv: &str| {
            pretend(&[(conf, &generated(options)), (auto, resolv)], &[], None)
        };
        let odd = "nameserver\nnameservers 10.0.0.1\nnameserver none\nnameserver 2001:db8::1\n";
        let p = with(AUTO, &format!("{odd}nameserver\t192.0.2.1 \n"));
        assert_eq!(upstream(&p), Some(server("2001:db8::1", 53, "server")));
        // the probe asks over IPv4 only
        assert_eq!(keys(&targets(&p, None)), ["192.0.2.1"]);
        assert_eq!(upstream(&with(AUTO, "")), None);
        assert_eq!(upstream(&with("no-resolv\n", RESOLV)), None);
    }

    #[test]
    fn an_encrypted_server_that_cant_be_read() {
        let p = pretend(
            &[
                (
                    "/var/etc/dnsmasq.conf.cfg01411c",
                    &generated("no-resolv\nserver=127.0.0.1#5453\n"),
                ),
                (
                    "/etc/config/dnsproxy",
                    "config dnsproxy 'servers'\n\tlist upstream 'sdns://AQ'\n",
                ),
            ],
            &[("127.0.0.1", 5453, 200, "dnsproxy", false)],
            None,
        );
        assert_eq!(keys(&targets(&p, None)), ["local:dnsproxy:5453"]);
    }

    #[test]
    fn dnsproxys_bootstrap_servers() {
        let of = |lines: &str| {
            let text = format!("config dnsproxy 'servers'\n{lines}");
            bootstrap_servers(&Package::parse("dnsproxy", &text).unwrap())
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
        };
        // as the DNS page writes them, and as LuCI's page may
        assert_eq!(
            of(
                "\tlist bootstrap '1.1.1.1:53'\n\tlist bootstrap '9.9.9.9'\n\tlist bootstrap '1.1.1.1'\n"
            ),
            ["1.1.1.1:53", "9.9.9.9:53"]
        );
        assert_eq!(
            of(
                "\tlist bootstrap 'udp://192.0.2.1:5300'\n\tlist bootstrap '[2620:fe::fe]:53'\n\tlist bootstrap '[2620:fe::9]'\n\tlist bootstrap '2620:fe::10'\n"
            ),
            [
                "192.0.2.1:5300",
                "[2620:fe::fe]:53",
                "[2620:fe::9]:53",
                "[2620:fe::10]:53"
            ]
        );
        assert_eq!(of("\toption bootstrap '8.8.8.8'\n"), ["8.8.8.8:53"]);
        // encrypted ones aren't asked unencrypted
        assert_eq!(
            of(
                "\tlist bootstrap 'tls://8.8.8.8'\n\tlist bootstrap 'https://1.1.1.1/dns-query'\n\tlist bootstrap 'sdns://AQ'\n\tlist bootstrap 'dns.example'\n\tlist bootstrap ''\n"
            ),
            Vec::<String>::new()
        );
        assert_eq!(of(""), Vec::<String>::new());
    }

    #[test]
    fn parsers() {
        assert_eq!(
            parse_server(Some("\"10.0.0.1#5353\"")),
            Some(("10.0.0.1".into(), 5353))
        );
        assert_eq!(
            parse_server(Some("::1#5354@lo")),
            Some(("::1".into(), 5354))
        );
        assert_eq!(parse_server(Some("/lan/")), None);
        assert_eq!(parse_server(Some("example.com")), None);
        assert_eq!(parse_server(None), None);
        assert_eq!(manual("1.2.3.4#99999"), Some(("1.2.3.4", 99_999)));
        for bad in [
            "1.2.3",
            "1.2.3.4#",
            "1.2.3.4#x",
            "1.2.3.4#123456",
            "1.2.3.4#1#2",
            "300.1.1.1",
        ] {
            assert_eq!(manual(bad), None, "{bad}");
        }
        assert_eq!(
            url_host("https://dns.google:443/dns-query"),
            Some("dns.google")
        );
        assert_eq!(
            url_host("h3://freedns.controld.com/p1"),
            Some("freedns.controld.com")
        );
        assert_eq!(url_host("sdns://AQ"), None);
        assert_eq!(url_host("https://[2606::1]/"), None);
        assert_eq!(key_name("a b:c"), "a_b_c");
    }
}
