//! The page's tools, run without a shell.

use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use milkflint_sys::netlink::{self, Neighbor};
use milkflint_sys::{Cmd, Host, Root, Runner, uci};
use milkflint_ubus::{ArgType, HandlerError, NO_ARGS, Object, Policy};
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

const PING_AT: &[&str] = &["/bin/ping", "/usr/bin/ping"];
const PING6_AT: &[&str] = &["/bin/ping6", "/usr/bin/ping6"];
const TRACEROUTE_AT: &[&str] = &["/bin/traceroute", "/usr/bin/traceroute"];
const TRACEROUTE6_AT: &[&str] = &["/bin/traceroute6", "/usr/bin/traceroute6"];
const NSLOOKUP_AT: &[&str] = &["/usr/bin/nslookup", "/bin/nslookup"];
const ARP_SCAN_AT: &[&str] = &["/usr/bin/arp-scan", "/usr/sbin/arp-scan"];

/// The first of these that is there to run.
fn find(root: &Root, paths: &[&'static str]) -> Option<&'static str> {
    paths.iter().copied().find(|p| root.is_executable(p))
}

/// The program to run, or what the page is told instead.
type Plan = Result<Cmd, &'static str>;

fn target(raw: Option<&str>) -> Result<String, &'static str> {
    model::host(raw, false).ok_or("Enter a valid hostname or IP address.")
}

fn wants_ipv6(family: Option<&str>) -> Result<bool, &'static str> {
    match family {
        None | Some("" | "ipv4") => Ok(false),
        Some("ipv6") => Ok(true),
        Some(_) => Err("Address family must be ipv4 or ipv6."),
    }
}

/// The device to send from, if one is named; it has to be there.
fn source(root: &Root, raw: Option<&str>) -> Result<Option<String>, &'static str> {
    let Some(name) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    model::device_name(name)
        .filter(|d| root.exists(format!("/sys/class/net/{d}")))
        .map(Some)
        .ok_or("That source interface does not exist on the router.")
}

fn ping(root: &Root, a: &PingArgs) -> Plan {
    let host = target(a.host.as_deref())?;
    let ipv6 = wants_ipv6(a.family.as_deref())?;
    let count = model::int(a.count, 1, 10, 5).ok_or("Packet count must be between 1 and 10.")?;
    let wait = model::int(a.timeout, 1, 5, 1).ok_or("Timeout must be between 1 and 5 seconds.")?;
    let size = a.size.filter(|s| *s != 0);
    if size.is_some_and(|s| !(16..=1472).contains(&s)) {
        return Err("Packet size must be between 16 and 1472 bytes.");
    }
    let device = source(root, a.device.as_deref())?;
    let ping = find(root, PING_AT);
    let mut cmd = if !ipv6 {
        Cmd::new(ping.ok_or("ping is not installed on this router.")?).arg("-4")
    } else if let Some(ping6) = find(root, PING6_AT) {
        Cmd::new(ping6)
    } else {
        Cmd::new(ping.ok_or("IPv6 ping is not installed on this router.")?).arg("-6")
    };
    cmd = cmd.args(["-c", &count.to_string(), "-W", &wait.to_string()]);
    if let Some(size) = size {
        cmd = cmd.args(["-s", &size.to_string()]);
    }
    if let Some(device) = device {
        cmd = cmd.args(["-I", &device]);
    }
    Ok(cmd.arg(host).timeout(ping_limit(count, wait)))
}

/// Time for every answer to be late, but less than the call may take.
fn ping_limit(count: i64, wait: i64) -> Duration {
    let seconds = wait
        .saturating_add(1)
        .saturating_mul(count)
        .saturating_add(3);
    Duration::from_secs(seconds.unsigned_abs().min(25))
}

fn traceroute(root: &Root, a: &TracerouteArgs) -> Plan {
    let host = target(a.host.as_deref())?;
    let ipv6 = wants_ipv6(a.family.as_deref())?;
    let hops = model::int(a.max_hops, 1, 30, 20).ok_or("Max hops must be between 1 and 30.")?;
    let wait =
        model::int(a.wait, 1, 3, 1).ok_or("Wait per hop must be between 1 and 3 seconds.")?;
    let device = source(root, a.device.as_deref())?;
    let program = if ipv6 {
        find(root, TRACEROUTE6_AT).ok_or("IPv6 traceroute is not installed on this router.")
    } else {
        find(root, TRACEROUTE_AT).ok_or("traceroute is not installed on this router.")
    };
    let mut cmd = Cmd::new(program?).args(["-q", "1", "-w", &wait.to_string()]);
    cmd = cmd.args(["-m", &hops.to_string()]);
    if a.resolve != Some(true) {
        cmd = cmd.arg("-n");
    }
    if let Some(device) = device {
        cmd = cmd.args(["-i", &device]);
    }
    Ok(cmd.arg(host).timeout(Duration::from_secs(25)))
}

fn nslookup(root: &Root, a: &NslookupArgs) -> Plan {
    let host =
        model::host(a.host.as_deref(), true).ok_or("Enter a valid domain name or IP address.")?;
    let server = model::server(a.server.as_deref())
        .ok_or("DNS server must be a valid IP address or domain name.")?;
    let record_type = model::record_type(a.record_type.as_deref().unwrap_or_default())
        .ok_or("Unsupported DNS record type.")?;
    let program = find(root, NSLOOKUP_AT).ok_or("nslookup is not installed on this router.")?;
    let mut cmd = Cmd::new(program);
    if !record_type.is_empty() {
        cmd = cmd.arg(format!("-type={record_type}"));
    }
    cmd = cmd.arg(host);
    if !server.is_empty() {
        cmd = cmd.arg(server);
    }
    Ok(cmd.timeout(Duration::from_secs(15)))
}

fn arp_scan(root: &Root, a: &ArpScanArgs) -> Plan {
    let program = find(root, ARP_SCAN_AT).ok_or("arp-scan is not installed on this router.")?;
    let device = source(root, a.device.as_deref())
        .ok()
        .flatten()
        .ok_or("Choose a valid network interface on this router.")?;
    // Time the existing local replies. Leave name resolution off.
    let cmd = Cmd::new(program).args(["-l", "--rtt", "-I", &device]);
    Ok(cmd.timeout(Duration::from_secs(20)))
}

/// Runs what was planned: its output, or why nothing ran.
async fn answer<R: Runner>(host: &Host<R>, plan: Plan) -> Value {
    let cmd = match plan {
        Ok(cmd) => cmd.max_stdout(MAX_STDOUT),
        Err(error) => {
            return json!({ "ok": false, "command": "", "code": -1, "stdout": "", "stderr": "", "duration_ms": 0, "timed_out": false, "error": error });
        }
    };
    let command = cmd.display();
    let started = host.clock.monotonic();
    // one that couldn't start: no output, and -1
    let mut o = host.run(cmd).await.unwrap_or_default();
    let took = host.clock.monotonic().saturating_sub(started);
    // ucode's system(): the exit code, or minus the signal that ended it
    let code = o
        .code
        .unwrap_or_else(|| o.signal.map_or(-1, i32::saturating_neg));
    o.stderr.truncate(MAX_STDERR);
    json!({
        "ok": code == 0 && !o.timed_out,
        "command": command,
        "code": code,
        "stdout": o.stdout_text(),
        "stderr": o.stderr_text(),
        "duration_ms": u64::try_from(took.as_millis()).unwrap_or(u64::MAX),
        "timed_out": o.timed_out,
    })
}

/// What LuCI's own page asks for first (`luci.diag`), when it can be used.
fn defaults(root: &Root) -> Value {
    let luci = uci::load(root, "luci");
    let host = |key: &str, underscore: bool| {
        let set = luci.as_ref().and_then(|p| p.get_str("diag", key));
        model::host(set, underscore).unwrap_or_else(|| "openwrt.org".to_owned())
    };
    json!({ "ping": host("ping", false), "route": host("route", false), "dns": host("dns", true) })
}

fn capabilities(root: &Root) -> Value {
    let there = |paths| find(root, paths).is_some();
    json!({
        "tools": {
            "ping": there(PING_AT),
            "ping6": there(PING6_AT) || there(PING_AT),
            "traceroute": there(TRACEROUTE_AT),
            "traceroute6": there(TRACEROUTE6_AT),
            "nslookup": there(NSLOOKUP_AT),
            "arp_scan": there(ARP_SCAN_AT),
        },
        "defaults": defaults(root),
    })
}

/// The kernel's ARP and NDP tables, FAILED and INCOMPLETE entries too.
fn neighbours(root: &Root, table: impl Iterator<Item = Neighbor>) -> Value {
    let names = netlink::ifnames(root);
    let list: Vec<Value> = table
        .filter_map(|n| {
            let dev = names.get(&n.ifindex).filter(|d| *d != "lo")?;
            let ip = n.dst?;
            let (family, one_device) = match ip {
                IpAddr::V4(a) => ("ipv4", a.octets() < [224, 0, 0, 0]),
                IpAddr::V6(a) => ("ipv6", !a.is_multicast()),
            };
            let mac = n
                .lladdr_text()
                .filter(|m| m != "00:00:00:00:00:00" && !m.is_empty());
            one_device
                .then(|| json!({ "ip": ip.to_string(), "mac": mac, "dev": dev, "family": family, "state": n.state }))
        })
        .collect();
    json!({ "neighbours": list })
}

/// The `milkflint.diagnostics` object.
pub fn objects<R: Runner + 'static>(host: Host<R>) -> Vec<Object> {
    let host = Arc::new(host);
    vec![
        Object::new("milkflint.diagnostics")
            .method_on(&host, "capabilities", NO_ARGS, |h, _, (): ()| async move {
                Ok::<_, HandlerError>(capabilities(&h.root))
            })
            .method_on(&host, "ping", PING, |h, _, a: PingArgs| async move {
                Ok::<_, HandlerError>(answer(&h, ping(&h.root, &a)).await)
            })
            .method_on(
                &host,
                "traceroute",
                TRACEROUTE,
                |h, _, a: TracerouteArgs| async move {
                    Ok::<_, HandlerError>(answer(&h, traceroute(&h.root, &a)).await)
                },
            )
            .method_on(
                &host,
                "nslookup",
                NSLOOKUP,
                |h, _, a: NslookupArgs| async move {
                    Ok::<_, HandlerError>(answer(&h, nslookup(&h.root, &a)).await)
                },
            )
            .method_on(
                &host,
                "arp_scan",
                ARP_SCAN,
                |h, _, a: ArpScanArgs| async move {
                    Ok::<_, HandlerError>(answer(&h, arp_scan(&h.root, &a)).await)
                },
            )
            .method_on(&host, "neighbours", NO_ARGS, |h, _, (): ()| async move {
                let table = [netlink::AF_INET, netlink::AF_INET6]
                    .into_iter()
                    .flat_map(|family| netlink::neighbors(family).unwrap_or_default());
                Ok::<_, HandlerError>(neighbours(&h.root, table))
            }),
    ]
}

#[cfg(test)]
#[allow(clippy::indexing_slicing, clippy::unwrap_used, reason = "tests")]
mod tests {
    use super::*;
    use crate::tests::{ran, write};
    use milkflint_sys::{FakeClock, FakeRunner, Output};
    use milkflint_ubus::testing::Served;
    use std::os::unix::fs::PermissionsExt;

    /// A router with these programs, and `br-lan`.
    fn router(programs: &[&str]) -> (tempfile::TempDir, Root) {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        std::fs::create_dir_all(root.path("/sys/class/net/br-lan")).unwrap();
        for program in programs {
            write(&root, program, "");
            let mode = std::fs::Permissions::from_mode(0o755);
            std::fs::set_permissions(root.path(program), mode).unwrap();
        }
        (dir, root)
    }

    const ALL: &[&str] = &[
        "/bin/ping",
        "/usr/bin/ping6",
        "/bin/traceroute",
        "/usr/bin/traceroute6",
        "/usr/bin/nslookup",
        "/usr/bin/arp-scan",
    ];

    /// The command a method would run with these arguments, or why none.
    fn planned(root: &Root, method: &str, args: Value) -> String {
        let plan = match method {
            "ping" => ping(root, &serde_json::from_value(args).unwrap()),
            "traceroute" => traceroute(root, &serde_json::from_value(args).unwrap()),
            "nslookup" => nslookup(root, &serde_json::from_value(args).unwrap()),
            _ => arp_scan(root, &serde_json::from_value(args).unwrap()),
        };
        plan.map_or_else(str::to_owned, |cmd| cmd.display())
    }

    #[test]
    fn each_tools_command_line() {
        let (_dir, root) = router(ALL);
        let (_dir2, plain) = router(&["/usr/bin/ping"]);
        for (method, args, want) in [
            (
                "ping",
                json!({ "host": "a.org" }),
                "/bin/ping -4 -c 5 -W 1 a.org",
            ),
            (
                "ping",
                json!({ "host": " ::1 ", "family": "ipv6", "count": 10, "timeout": 5, "size": 1472, "device": " br-lan " }),
                "/usr/bin/ping6 -c 10 -W 5 -s 1472 -I br-lan ::1",
            ),
            (
                "ping",
                json!({ "host": "a.org", "family": "", "count": 1, "timeout": 1, "size": 0, "device": "" }),
                "/bin/ping -4 -c 1 -W 1 a.org",
            ),
            (
                "traceroute",
                json!({ "host": "a.org" }),
                "/bin/traceroute -q 1 -w 1 -m 20 -n a.org",
            ),
            (
                "traceroute",
                json!({ "host": "a.org", "family": "ipv6", "max_hops": 30, "wait": 3, "resolve": true, "device": "br-lan" }),
                "/usr/bin/traceroute6 -q 1 -w 3 -m 30 -i br-lan a.org",
            ),
            (
                "nslookup",
                json!({ "host": "_dmarc.a.org" }),
                "/usr/bin/nslookup _dmarc.a.org",
            ),
            (
                "nslookup",
                json!({ "host": "a.org", "server": "9.9.9.9", "record_type": "aaaa" }),
                "/usr/bin/nslookup -type=AAAA a.org 9.9.9.9",
            ),
            (
                "arp_scan",
                json!({ "device": "br-lan" }),
                "/usr/bin/arp-scan -l --rtt -I br-lan",
            ),
        ] {
            assert_eq!(planned(&root, method, args), want);
        }
        // one ping for both kinds of address
        let ipv6 = json!({ "host": "a.org", "family": "ipv6" });
        let want = "/usr/bin/ping -6 -c 5 -W 1 a.org";
        assert_eq!(planned(&plain, "ping", ipv6), want);
        assert_eq!(ping_limit(5, 1), Duration::from_secs(13));
        assert_eq!(ping_limit(10, 5), Duration::from_secs(25));
    }

    #[test]
    fn what_isnt_run_and_why() {
        let (_dir, root) = router(ALL);
        let (_dir2, bare) = router(&[]);
        let bad_host = "Enter a valid hostname or IP address.";
        let bad_family = "Address family must be ipv4 or ipv6.";
        let no_device = "That source interface does not exist on the router.";
        let choose = "Choose a valid network interface on this router.";
        for (method, args, why) in [
            ("ping", json!({}), bad_host),
            ("ping", json!({ "host": "-f" }), bad_host),
            ("ping", json!({ "host": "a", "family": "ipx" }), bad_family),
            (
                "ping",
                json!({ "host": "a", "count": 11 }),
                "Packet count must be between 1 and 10.",
            ),
            (
                "ping",
                json!({ "host": "a", "timeout": 0 }),
                "Timeout must be between 1 and 5 seconds.",
            ),
            (
                "ping",
                json!({ "host": "a", "size": 15 }),
                "Packet size must be between 16 and 1472 bytes.",
            ),
            (
                "ping",
                json!({ "host": "a", "size": -1 }),
                "Packet size must be between 16 and 1472 bytes.",
            ),
            ("ping", json!({ "host": "a", "device": "eth9" }), no_device),
            (
                "ping",
                json!({ "host": "a", "device": "../net" }),
                no_device,
            ),
            ("traceroute", json!({ "host": "a b" }), bad_host),
            (
                "traceroute",
                json!({ "host": "a", "family": "ipx" }),
                bad_family,
            ),
            (
                "traceroute",
                json!({ "host": "a", "max_hops": 31 }),
                "Max hops must be between 1 and 30.",
            ),
            (
                "traceroute",
                json!({ "host": "a", "wait": 4 }),
                "Wait per hop must be between 1 and 3 seconds.",
            ),
            (
                "traceroute",
                json!({ "host": "a", "device": "eth9" }),
                no_device,
            ),
            (
                "nslookup",
                json!({ "host": "a;b" }),
                "Enter a valid domain name or IP address.",
            ),
            (
                "nslookup",
                json!({ "host": "a", "server": "x" }),
                "DNS server must be a valid IP address or domain name.",
            ),
            (
                "nslookup",
                json!({ "host": "a", "record_type": "AXFR" }),
                "Unsupported DNS record type.",
            ),
            ("arp_scan", json!({}), choose),
            ("arp_scan", json!({ "device": "eth9" }), choose),
        ] {
            assert_eq!(planned(&root, method, args.clone()), why, "{method} {args}");
        }
        let v6 = json!({ "host": "a", "family": "ipv6" });
        for (method, args, what) in [
            ("ping", json!({ "host": "a" }), "ping"),
            ("ping", v6.clone(), "IPv6 ping"),
            ("traceroute", json!({ "host": "a" }), "traceroute"),
            ("traceroute", v6, "IPv6 traceroute"),
            ("nslookup", json!({ "host": "a" }), "nslookup"),
            ("arp_scan", json!({ "device": "br-lan" }), "arp-scan"),
        ] {
            let why = planned(&bare, method, args);
            assert_eq!(why, format!("{what} is not installed on this router."));
        }
    }

    #[tokio::test]
    async fn the_pages_calls() {
        let (_dir, root) = router(ALL);
        let runner = FakeRunner::new()
            .answer("/bin/ping", Output::ok(b"64 bytes \xff\n"))
            .answer(
                "/bin/traceroute",
                Output {
                    timed_out: true,
                    code: None,
                    signal: Some(9),
                    ..Output::ok("1  *")
                },
            )
            .answer(
                "/usr/bin/nslookup",
                Output::failed(1, "x".repeat(MAX_STDERR + 1)),
            );
        let host = Host::new(root.clone(), runner.clone(), FakeClock::new(0));
        let served = Served::new(objects(host)).await.unwrap();
        let ask = async |method, args| {
            served
                .call("milkflint.diagnostics", method, args)
                .await
                .unwrap()
        };
        let a = json!({ "host": "a" });
        assert_eq!(
            ask("ping", a.clone()).await,
            json!({ "ok": true, "command": "/bin/ping -4 -c 5 -W 1 a", "code": 0, "stdout": "64 bytes \u{fffd}\n",
                "stderr": "", "duration_ms": 0, "timed_out": false })
        );
        let trace = ask("traceroute", a.clone()).await;
        assert_eq!(
            (&trace["ok"], &trace["code"], &trace["timed_out"]),
            (&json!(false), &json!(-9), &json!(true))
        );
        assert_eq!(trace["stdout"], "1  *", "what it had said so far");
        let lookup = ask("nslookup", a).await;
        assert_eq!((&lookup["ok"], &lookup["code"]), (&json!(false), &json!(1)));
        assert_eq!(lookup["stderr"].as_str().unwrap().len(), MAX_STDERR);
        // one that couldn't start, and one that wasn't
        let scan = ask("arp_scan", json!({ "device": "br-lan" })).await;
        assert_eq!(
            (&scan["ok"], &scan["code"], scan.get("error")),
            (&json!(false), &json!(-1), None)
        );
        assert_eq!(
            ask("arp_scan", json!({})).await,
            json!({ "ok": false, "command": "", "code": -1, "stdout": "", "stderr": "", "duration_ms": 0,
                "timed_out": false, "error": "Choose a valid network interface on this router." })
        );
        assert_eq!(ran(&runner).len(), 4);
        // the kernel's own table, whatever it has, names no device of a fixture
        assert_eq!(
            ask("neighbours", json!({})).await,
            json!({ "neighbours": [] })
        );
        let can = ask("capabilities", json!({})).await;
        assert_eq!(
            can["tools"]
                .as_object()
                .unwrap()
                .values()
                .filter(|v| **v == json!(true))
                .count(),
            6
        );
    }

    #[test]
    fn what_the_page_offers() {
        let (_dir, root) = router(&["/usr/bin/ping"]);
        let openwrt =
            json!({ "ping": "openwrt.org", "route": "openwrt.org", "dns": "openwrt.org" });
        assert_eq!(
            capabilities(&root),
            json!({
                "tools": { "ping": true, "ping6": true, "traceroute": false, "traceroute6": false, "nslookup": false, "arp_scan": false },
                "defaults": openwrt,
            })
        );
        let luci = "config internal 'diag'\n\toption ping '1.1.1.1'\n\toption route '$(id)'\n\toption dns '_x.a.org'\n";
        write(&root, "/etc/config/luci", luci);
        assert_eq!(
            defaults(&root),
            json!({ "ping": "1.1.1.1", "route": "openwrt.org", "dns": "_x.a.org" })
        );
    }

    #[test]
    fn the_neighbours_of_one_device_each() {
        let (_dir, root) = router(&[]);
        write(&root, "/sys/class/net/lo/ifindex", "1\n");
        write(&root, "/sys/class/net/br-lan/ifindex", "5\n");
        let row = |ip: &str, ifindex, mac: Option<[u8; 6]>| Neighbor {
            family: 0,
            ifindex,
            state: 0x20,
            dst: ip.parse().ok(),
            lladdr: mac.map(|m| m.to_vec()),
            confirmed: None,
        };
        let mac = Some([2, 0, 0, 0, 0, 7]);
        let table = [
            row("192.168.1.7", 5, mac),
            row("192.168.1.8", 5, None),
            row("192.168.1.9", 5, Some([0; 6])),
            row("fe80::7", 5, mac),
            row("239.255.255.250", 5, mac),
            row("255.255.255.255", 5, mac),
            row("ff02::1", 5, mac),
            row("127.0.0.1", 1, None),
            row("192.168.1.10", 77, mac),
            row("none", 5, mac),
        ];
        let shown = |ip: &str, its: Option<&str>, family: &str| json!({ "ip": ip, "mac": its, "dev": "br-lan", "family": family, "state": 32 });
        assert_eq!(
            neighbours(&root, table.into_iter()),
            json!({ "neighbours": [
                shown("192.168.1.7", Some("02:00:00:00:00:07"), "ipv4"),
                shown("192.168.1.8", None, "ipv4"),
                shown("192.168.1.9", None, "ipv4"),
                shown("fe80::7", Some("02:00:00:00:00:07"), "ipv6"),
            ] })
        );
    }
}
