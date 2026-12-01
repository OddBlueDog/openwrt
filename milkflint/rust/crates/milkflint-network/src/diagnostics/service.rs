//! The page's tools, run without a shell.

use std::sync::Arc;
use std::time::{Duration, Instant};

use milkflint_sys::uci::Uci;
use milkflint_sys::{Cmd, Root, Runner, netlink};
use milkflint_ubus::{ArgType, Call, HandlerError, NO_ARGS, Object, Policy};
use serde::Deserialize;
use serde_json::{Value, json};

use super::model;

const MAX_STDOUT: usize = 65_536;
const MAX_STDERR: usize = 16_384;

/// `ping`'s arguments as the plugin declared them.
pub const PING: &Policy = &[
    ("host", ArgType::String),
    ("family", ArgType::String),
    ("count", ArgType::Int32),
    ("timeout", ArgType::Int32),
    ("size", ArgType::Int32),
    ("device", ArgType::String),
];
/// `traceroute`'s.
pub const TRACEROUTE: &Policy = &[
    ("host", ArgType::String),
    ("family", ArgType::String),
    ("max_hops", ArgType::Int32),
    ("wait", ArgType::Int32),
    ("resolve", ArgType::Bool),
    ("device", ArgType::String),
];
/// `nslookup`'s.
pub const NSLOOKUP: &Policy = &[
    ("host", ArgType::String),
    ("server", ArgType::String),
    ("record_type", ArgType::String),
];
/// `arp_scan`'s.
pub const ARP_SCAN: &Policy = &[("device", ArgType::String)];

/// `ping`'s arguments.
#[derive(Debug, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PingArgs {
    host: Option<String>,
    family: Option<String>,
    count: Option<i64>,
    timeout: Option<i64>,
    size: Option<i64>,
    device: Option<String>,
}

/// `traceroute`'s arguments.
#[derive(Debug, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct TracerouteArgs {
    host: Option<String>,
    family: Option<String>,
    max_hops: Option<i64>,
    wait: Option<i64>,
    resolve: Option<bool>,
    device: Option<String>,
}

/// `nslookup`'s arguments.
#[derive(Debug, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct NslookupArgs {
    host: Option<String>,
    server: Option<String>,
    record_type: Option<String>,
}

/// `arp_scan`'s arguments.
#[derive(Debug, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ArpScanArgs {
    device: Option<String>,
}

#[derive(Debug)]
struct Tools<R> {
    root: Root,
    runner: R,
}

fn fail(error: &str) -> Value {
    json!({ "ok": false, "command": "", "code": -1, "stdout": "", "stderr": "", "duration_ms": 0, "timed_out": false, "error": error })
}

impl<R: Runner> Tools<R> {
    fn find(&self, paths: &[&'static str]) -> Option<&'static str> {
        paths.iter().copied().find(|p| self.root.is_executable(p))
    }

    /// A device that is there, `""` for none when not `required`.
    fn device(&self, raw: Option<&str>, required: bool) -> Option<String> {
        match raw.map(str::trim) {
            None | Some("") => (!required).then(String::new),
            Some(s) => {
                model::device_name(s).filter(|d| self.root.exists(format!("/sys/class/net/{d}")))
            }
        }
    }

    async fn run(&self, argv: Vec<String>, limit_ms: u64) -> Value {
        let started = Instant::now();
        let (program, rest) = argv
            .split_first()
            .map_or(("", &[][..]), |(p, r)| (p.as_str(), r));
        let cmd = Cmd::new(program)
            .args(rest.iter().cloned())
            .timeout(Duration::from_millis(limit_ms))
            .max_stdout(MAX_STDOUT);
        let out = self.runner.run(cmd).await;
        let duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        let command = argv.join(" ");
        match out {
            Ok(o) => {
                // ucode's system(): the exit code, or minus the signal that ended it
                let code = o
                    .code
                    .unwrap_or_else(|| o.signal.map_or(-1, i32::saturating_neg));
                let mut stderr = o.stderr;
                stderr.truncate(MAX_STDERR);
                json!({
                    "ok": code == 0 && !o.timed_out,
                    "command": command,
                    "code": code,
                    "stdout": String::from_utf8_lossy(&o.stdout),
                    "stderr": String::from_utf8_lossy(&stderr),
                    "duration_ms": duration_ms,
                    "timed_out": o.timed_out,
                })
            }
            Err(_) => json!({
                "ok": false, "command": command, "code": -1, "stdout": "", "stderr": "",
                "duration_ms": duration_ms, "timed_out": false,
            }),
        }
    }

    fn defaults(&self) -> Value {
        let mut out =
            json!({ "ping": "openwrt.org", "route": "openwrt.org", "dns": "openwrt.org" });
        let luci = Uci::new(self.root.clone()).load("luci").ok().flatten();
        if let Some(diag) = luci.as_ref().and_then(|p| p.section("diag")) {
            for (key, underscore) in [("ping", false), ("route", false), ("dns", true)] {
                if let (Some(h), Some(o)) = (
                    model::host(diag.get_str(key), underscore),
                    out.as_object_mut(),
                ) {
                    drop(o.insert(key.to_owned(), Value::String(h)));
                }
            }
        }
        out
    }

    fn capabilities(&self) -> Value {
        let ping = self.find(&["/bin/ping", "/usr/bin/ping"]);
        let ping6 = self.find(&["/bin/ping6", "/usr/bin/ping6"]).or(ping);
        json!({
            "tools": {
                "ping": ping.is_some(),
                "ping6": ping6.is_some(),
                "traceroute": self.find(&["/bin/traceroute", "/usr/bin/traceroute"]).is_some(),
                "traceroute6": self.find(&["/bin/traceroute6", "/usr/bin/traceroute6"]).is_some(),
                "nslookup": self.find(&["/usr/bin/nslookup", "/bin/nslookup"]).is_some(),
                "arp_scan": self.find(&["/usr/bin/arp-scan", "/usr/sbin/arp-scan"]).is_some(),
            },
            "defaults": self.defaults(),
        })
    }

    fn family(raw: Option<&str>) -> Option<&str> {
        match raw {
            None | Some("") => Some("ipv4"),
            Some(f @ ("ipv4" | "ipv6")) => Some(f),
            Some(_) => None,
        }
    }

    async fn ping(&self, a: PingArgs) -> Value {
        let Some(host) = model::host(a.host.as_deref(), false) else {
            return fail("Enter a valid hostname or IP address.");
        };
        let Some(family) = Self::family(a.family.as_deref()) else {
            return fail("Address family must be ipv4 or ipv6.");
        };
        let Some(count) = model::int(a.count, 1, 10, 5) else {
            return fail("Packet count must be between 1 and 10.");
        };
        let Some(timeout) = model::int(a.timeout, 1, 5, 1) else {
            return fail("Timeout must be between 1 and 5 seconds.");
        };
        let size = match a.size {
            None | Some(0) => Some(0),
            s => model::int(s, 16, 1472, 0),
        };
        let Some(size) = size else {
            return fail("Packet size must be between 16 and 1472 bytes.");
        };
        let Some(device) = self.device(a.device.as_deref(), false) else {
            return fail("That source interface does not exist on the router.");
        };
        let mut argv: Vec<String> = if family == "ipv6" {
            match (
                self.find(&["/bin/ping6", "/usr/bin/ping6"]),
                self.find(&["/bin/ping", "/usr/bin/ping"]),
            ) {
                (Some(p6), _) => vec![p6.into()],
                (None, Some(p)) => vec![p.into(), "-6".into()],
                (None, None) => return fail("IPv6 ping is not installed on this router."),
            }
        } else {
            match self.find(&["/bin/ping", "/usr/bin/ping"]) {
                Some(p) => vec![p.into(), "-4".into()],
                None => return fail("ping is not installed on this router."),
            }
        };
        argv.extend([
            "-c".into(),
            count.to_string(),
            "-W".into(),
            timeout.to_string(),
        ]);
        if size >= 16 {
            argv.extend(["-s".into(), size.to_string()]);
        }
        if !device.is_empty() {
            argv.extend(["-I".into(), device]);
        }
        argv.push(host);
        let limit = count
            .saturating_mul(timeout.saturating_add(1))
            .saturating_mul(1000)
            .saturating_add(3000)
            .min(25_000);
        self.run(argv, u64::try_from(limit).unwrap_or(25_000)).await
    }

    async fn traceroute(&self, a: TracerouteArgs) -> Value {
        let Some(host) = model::host(a.host.as_deref(), false) else {
            return fail("Enter a valid hostname or IP address.");
        };
        let Some(family) = Self::family(a.family.as_deref()) else {
            return fail("Address family must be ipv4 or ipv6.");
        };
        let Some(max_hops) = model::int(a.max_hops, 1, 30, 20) else {
            return fail("Max hops must be between 1 and 30.");
        };
        let Some(wait) = model::int(a.wait, 1, 3, 1) else {
            return fail("Wait per hop must be between 1 and 3 seconds.");
        };
        let resolve = a.resolve == Some(true);
        let Some(device) = self.device(a.device.as_deref(), false) else {
            return fail("That source interface does not exist on the router.");
        };
        let bin = if family == "ipv6" {
            self.find(&["/bin/traceroute6", "/usr/bin/traceroute6"])
        } else {
            self.find(&["/bin/traceroute", "/usr/bin/traceroute"])
        };
        let Some(bin) = bin else {
            return fail(if family == "ipv6" {
                "IPv6 traceroute is not installed on this router."
            } else {
                "traceroute is not installed on this router."
            });
        };
        let mut argv: Vec<String> = vec![
            bin.into(),
            "-q".into(),
            "1".into(),
            "-w".into(),
            wait.to_string(),
            "-m".into(),
            max_hops.to_string(),
        ];
        if !resolve {
            argv.push("-n".into());
        }
        if !device.is_empty() {
            argv.extend(["-i".into(), device]);
        }
        argv.push(host);
        self.run(argv, 25_000).await
    }

    async fn nslookup(&self, a: NslookupArgs) -> Value {
        let Some(host) = model::host(a.host.as_deref(), true) else {
            return fail("Enter a valid domain name or IP address.");
        };
        let Some(server) = model::server(a.server.as_deref()) else {
            return fail("DNS server must be a valid IP address or domain name.");
        };
        let Some(record_type) = model::record_type(a.record_type.as_deref().unwrap_or_default())
        else {
            return fail("Unsupported DNS record type.");
        };
        let Some(bin) = self.find(&["/usr/bin/nslookup", "/bin/nslookup"]) else {
            return fail("nslookup is not installed on this router.");
        };
        let mut argv: Vec<String> = vec![bin.into()];
        if !record_type.is_empty() {
            argv.push(format!("-type={record_type}"));
        }
        argv.push(host);
        if !server.is_empty() {
            argv.push(server);
        }
        self.run(argv, 15_000).await
    }

    async fn arp_scan(&self, a: ArpScanArgs) -> Value {
        let Some(bin) = self.find(&["/usr/bin/arp-scan", "/usr/sbin/arp-scan"]) else {
            return fail("arp-scan is not installed on this router.");
        };
        let Some(device) = self.device(a.device.as_deref(), true) else {
            return fail("Choose a valid network interface on this router.");
        };
        self.run(vec![bin.into(), "-l".into(), "-I".into(), device], 20_000)
            .await
    }

    /// The kernel's ARP and NDP tables, FAILED and INCOMPLETE entries too.
    fn neighbours(&self) -> Value {
        let names: std::collections::HashMap<i32, String> = self
            .root
            .list("/sys/class/net")
            .into_iter()
            .filter_map(|n| {
                Some((
                    self.root
                        .read_line(format!("/sys/class/net/{n}/ifindex"))?
                        .parse()
                        .ok()?,
                    n,
                ))
            })
            .collect();
        let mut out = Vec::new();
        for (family, name) in [(netlink::AF_INET, "ipv4"), (netlink::AF_INET6, "ipv6")] {
            for n in netlink::neighbors(family).unwrap_or_default() {
                let (Some(dst), Some(dev)) = (n.dst.map(|d| d.to_string()), names.get(&n.ifindex))
                else {
                    continue;
                };
                if dst.is_empty() || dev.is_empty() || dev == "lo" {
                    continue;
                }
                if (name == "ipv6" && dst.get(..2).is_some_and(|p| p.eq_ignore_ascii_case("ff")))
                    || (name == "ipv4" && model::ipv4_multicast(&dst))
                {
                    continue;
                }
                let mac = n
                    .lladdr_text()
                    .filter(|m| m != "00:00:00:00:00:00" && !m.is_empty());
                out.push(
                    json!({ "ip": dst, "mac": mac, "dev": dev, "family": name, "state": n.state }),
                );
            }
        }
        json!({ "neighbours": out })
    }
}

/// The `milkflint.diagnostics` object.
pub fn objects<R: Runner + 'static>(root: Root, runner: R) -> Vec<Object> {
    let tools = Arc::new(Tools { root, runner });
    let t1 = Arc::clone(&tools);
    let t2 = Arc::clone(&tools);
    let t3 = Arc::clone(&tools);
    let t4 = Arc::clone(&tools);
    let t5 = Arc::clone(&tools);
    let t6 = tools;
    vec![
        Object::new("milkflint.diagnostics")
            .method("capabilities", NO_ARGS, move |_: Call, (): ()| {
                let t = Arc::clone(&t1);
                async move { Ok::<_, HandlerError>(t.capabilities()) }
            })
            .method("ping", PING, move |_: Call, a: PingArgs| {
                let t = Arc::clone(&t2);
                async move { Ok::<_, HandlerError>(t.ping(a).await) }
            })
            .method(
                "traceroute",
                TRACEROUTE,
                move |_: Call, a: TracerouteArgs| {
                    let t = Arc::clone(&t3);
                    async move { Ok::<_, HandlerError>(t.traceroute(a).await) }
                },
            )
            .method("nslookup", NSLOOKUP, move |_: Call, a: NslookupArgs| {
                let t = Arc::clone(&t4);
                async move { Ok::<_, HandlerError>(t.nslookup(a).await) }
            })
            .method("arp_scan", ARP_SCAN, move |_: Call, a: ArpScanArgs| {
                let t = Arc::clone(&t5);
                async move { Ok::<_, HandlerError>(t.arp_scan(a).await) }
            })
            .method("neighbours", NO_ARGS, move |_: Call, (): ()| {
                let t = Arc::clone(&t6);
                async move { Ok::<_, HandlerError>(t.neighbours()) }
            }),
    ]
}
