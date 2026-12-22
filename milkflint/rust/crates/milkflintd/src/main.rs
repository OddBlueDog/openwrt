//! `milkflintd`: MilkFlint's router side, one binary for all of it.
//!
//! Isolation is by process: every feature's ubus object is served by its
//! own `milkflintd serve <feature>` (a procd instance of its own, respawned
//! when it dies), and every tool keeps its own path and runs as its own
//! process. So a feature that crashes, hangs or leaks takes only its own
//! page's data with it, never another page, rpcd, or the sign-in. Inside a
//! feature, each call runs in a task of its own (see `milkflint_ubus::bus`).
//!
//! Called by another name (a symlink), it is that tool:
//!
//! ```text
//! /usr/libexec/milkflint/rtprio   -> /usr/sbin/milkflintd
//! /usr/libexec/milkflint/bcrypt   -> /usr/sbin/milkflintd
//! /usr/libexec/milkflint/airtime  -> /usr/sbin/milkflintd
//! /www/cgi-bin/milkflint-adguardhome -> /usr/sbin/milkflintd
//! (and every other name in milkflint-daemon's files/tools)
//! ```
//!
//! and as itself:
//!
//! ```text
//! milkflintd serve <feature>   serve a feature's ubus objects
//! milkflintd features          the features this build serves
//! milkflintd <tool> [args]     a tool by name (as through its symlink)
//! milkflintd version
//! ```

#![forbid(unsafe_code)]

mod daemons;
mod features;
mod log;
mod selftest;
mod serve;

use std::ffi::OsString;
use std::io::{self, Write};
use std::path::Path;
use std::process::ExitCode;

use milkflint_network::vpn::cli as vpn_cli;

fn main() -> ExitCode {
    let mut args = std::env::args_os();
    let argv0 = args.next().unwrap_or_default();
    let rest: Vec<OsString> = args.collect();
    let path = Path::new(&argv0);
    let name = path
        .file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    if path.parent().and_then(Path::file_name) == Some(std::ffi::OsStr::new("pkg-update.d"))
        && let Some(code) = pkg_hook(&name, &rest)
    {
        return ExitCode::from(code);
    }
    ExitCode::from(run(&name, &rest))
}

/// Writes to a stream whose failure there is nothing to do about (a
/// closed pipe).
fn say(mut to: impl Write, text: &str) {
    to.write_all(text.as_bytes()).unwrap_or(());
}

/// Runs the tool `name` (the program's own name, or a subcommand).
fn run(name: &str, args: &[OsString]) -> u8 {
    tool(name)
        .and_then(|t| t(args))
        .or_else(|| daemons::run(name, args))
        .unwrap_or_else(|| subcommand(args))
}

/// A one-shot tool or CGI: its exit status, `None` when its arguments ask
/// for its feature's daemon instead (`airtime` without `once`).
type Tool = fn(&[OsString]) -> Option<u8>;

/// Every tool and CGI by the name it's called by (its link; the
/// long-running ones are [`daemons::DAEMONS`]). The one list: [`run`]
/// dispatches by it, `milkflintd <tool>` takes its names, and the tests
/// check milkflint-daemon's `files/tools` and `files/cgis` against it.
const TOOLS: &[(&str, Tool)] = &[
    ("rtprio", |args| {
        let (mut out, mut err) = (io::stdout().lock(), io::stderr().lock());
        Some(milkflint_system::rtprio::main(args, &mut out, &mut err))
    }),
    ("bcrypt", |args| {
        let (mut out, mut err) = (io::stdout().lock(), io::stderr().lock());
        Some(milkflint_system::bcrypt::main(
            args,
            &mut io::stdin().lock(),
            &mut out,
            &mut err,
        ))
    }),
    // `airtime once FILE` is a test's tool; anything else, the service
    ("airtime", |args| {
        let (mut out, mut err) = (io::stdout().lock(), io::stderr().lock());
        args.first().is_some_and(|a| a == "once").then(|| {
            milkflint_collectors::airtime::once_main(args, &mut out, &mut err).unwrap_or(2)
        })
    }),
    ("wifi-scan", |args| {
        Some(milkflint_wireless::scan::scan_main(args))
    }),
    ("devices-seen", |args| {
        Some(milkflint_collectors::devices_seen::main(args))
    }),
    ("device-control", |args| {
        args.first()
            .is_some_and(|a| a == "restore" || a == "ntp")
            .then(|| milkflint_security::device_control::daemon::cli_main(args))
    }),
    ("milkflint-device-control", |_| {
        Some(milkflint_security::device_control::cgi::main(
            &mut io::stdout().lock(),
        ))
    }),
    ("milkflint-adguardhome", |_| {
        Some(milkflint_security::adguardhome::cgi::main(
            &mut io::stdout().lock(),
        ))
    }),
    // one tick, quietly (the loop is a daemon)
    ("usage-history", |args| {
        args.iter()
            .any(|a| a == "--once")
            .then(milkflint_collectors::data_statistics::once)
    }),
    ("radar-scan", |args| {
        Some(milkflint_wireless::radar::scan_main(args))
    }),
    ("mode-switch", |args| {
        Some(milkflint_network::mode::switch::main(args))
    }),
    ("pkg-update", |args| {
        Some(milkflint_system::pkg_update::updater::main(args))
    }),
    // the VPN tunnels' forwarders (`tunnels`, `args`, `nft`, `hotplug`,
    // `addresses`) and their sites that go direct; the watchers' one-shot
    // commands (the loop, `run <tunnel>`, is a daemon)
    ("vpn-dns", |args| {
        let (mut out, mut err) = (io::stdout().lock(), io::stderr().lock());
        Some(vpn_cli::vpn_dns_main(args, &mut out, &mut err))
    }),
    ("vpn-direct", |_| Some(vpn_cli::vpn_direct_main())),
    ("priorities", |args| {
        Some(milkflint_network::priorities::main(args))
    }),
    // each device's speed limits (All devices), put in place with tc
    ("speed-limits", |args| {
        let (mut out, mut err) = (io::stdout().lock(), io::stderr().lock());
        Some(milkflint_network::speed_limits::main(
            args, &mut out, &mut err,
        ))
    }),
    // USB drives mounted as they're plugged in (the storage feature's
    // hotplug script and init)
    ("storage-mount", |args| {
        Some(milkflint_system::storage::mount_main(
            args,
            &mut io::stderr().lock(),
        ))
    }),
    // the sharing accounts no settings use any more, removed (the storage
    // feature's init, on a settings change)
    ("storage-accounts", |args| {
        Some(milkflint_system::storage::accounts_main(
            args,
            &mut io::stderr().lock(),
        ))
    }),
    ("vpn-watch", |args| {
        let (mut out, mut err) = (io::stdout().lock(), io::stderr().lock());
        args.first()
            .is_some_and(|a| a == "probe" || a == "wanted" || a == "tidy")
            .then(|| vpn_cli::vpn_watch_main(args, &mut out, &mut err))
    }),
    // OpenVPN: the settings' files and restarts (milkflint-openvpn's init),
    // and a client tunnel's state (its hotplug script)
    ("ovpn-sync", |args| {
        Some(milkflint_network::openvpn::cli::ovpn_sync_main(args))
    }),
    ("ovpn-event", |_| {
        Some(milkflint_network::openvpn::cli::ovpn_event_main())
    }),
    // Tailscale turned off: what its keeper set up in dnsmasq goes (the
    // keeper itself is a daemon)
    ("tailscale-keeper", |args| {
        args.first()
            .is_some_and(|a| a == "tidy")
            .then(milkflint_network::tailscale::keeper::tidy_main)
    }),
    // AdGuard Home's init: the VPN devices' dnsproxy's arguments
    ("adguardhome-monitor", |args| {
        args.first()
            .is_some_and(|a| a == "vpn-args")
            .then(|| milkflint_security::adguardhome::vpn_args::main(&mut io::stdout().lock()))
    }),
    // the DNS filter's init and schedule: `dnsfilter prepare`, `dnsfilter
    // update <scheduled|retry|now>`
    ("dnsfilter", |args| {
        Some(milkflint_security::dnsfilter::main(
            args,
            &mut io::stderr().lock(),
        ))
    }),
    // `banip-sync [all|networks|custom]` and `banip-install <msmtp|conntrack>`
    ("banip-sync", |args| {
        Some(milkflint_security::banip::service::sync::main(args))
    }),
    ("banip-install", |args| {
        Some(milkflint_security::banip::service::install::main(args))
    }),
    // test-bench's join CGI, and its run's tools (they write their own
    // output)
    ("milkflint-test-bench", |_| {
        Some(milkflint_bench::cgi::main(&mut io::stdout().lock()))
    }),
    ("bench-sessions", |args| {
        Some(milkflint_bench::sessions::main(args))
    }),
    ("bench-runner", |_| Some(milkflint_bench::runner::main())),
    ("bench-prober", |_| Some(milkflint_bench::prober::main())),
    ("bench-dns", |_| Some(milkflint_bench::dns::main())),
    ("bench-watchdog", |args| {
        Some(milkflint_bench::watchdog::main(args))
    }),
];

/// The tool or CGI called `name`.
fn tool(name: &str) -> Option<Tool> {
    TOOLS.iter().find(|(n, _)| *n == name).map(|(_, t)| *t)
}

/// A package-updater hook (`/usr/libexec/milkflint/pkg-update.d/<name>`).
type PkgHook = fn(&[OsString]) -> u8;

/// Package-updater hooks symlinked under `/usr/libexec/milkflint/pkg-update.d/`.
const PKG_HOOKS: &[(&str, PkgHook)] = &[
    ("adguardhome", |args| {
        milkflint_security::adguardhome::pkg_hook::main(args, &mut io::stdout().lock())
    }),
    ("banip", |args| {
        milkflint_security::banip::service::pkg_hook::main(args, &mut io::stdout().lock())
    }),
];

fn pkg_hook(name: &str, args: &[OsString]) -> Option<u8> {
    PKG_HOOKS
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, h)| h(args))
}

fn subcommand(args: &[OsString]) -> u8 {
    let Some((cmd, rest)) = args.split_first() else {
        say(io::stderr(), USAGE);
        return 2;
    };
    match (cmd.to_string_lossy().as_ref(), rest) {
        ("serve", [feature]) => serve::serve(&feature.to_string_lossy()),
        ("features", []) => {
            let mut out = io::stdout().lock();
            for f in features::ALL {
                say(&mut out, f.name);
                say(&mut out, "\n");
            }
            0
        }
        ("version", []) => {
            say(
                io::stdout(),
                concat!("milkflintd ", env!("CARGO_PKG_VERSION"), "\n"),
            );
            0
        }
        (dev, rest) if dev.starts_with("dev-") => dev_subcommand(dev, rest),
        // the radar scan's watchdog (shell) marks the state when it ended one
        ("radar-scan-watchdog-end", given) => milkflint_wireless::radar::watchdog_end_main(given),
        // `milkflintd pkg-hook <name> <before|settings_ok|after> ...`
        ("pkg-hook", [hook, given @ ..]) => pkg_hook(&hook.to_string_lossy(), given).unwrap_or(2),
        // `milkflintd <tool> [args]`, as through the tool's link
        (name, rest) if tool(name).is_some() || daemons::is_daemon(name) => run(name, rest),
        _ => {
            say(io::stderr(), USAGE);
            2
        }
    }
}

/// The dev checks (`milkflintd dev-…`).
fn dev_subcommand(cmd: &str, rest: &[OsString]) -> u8 {
    match (cmd, rest) {
        // a dev check (dev check): a config as ucode's get_all shows it
        ("dev-uci-get-all", [package]) => {
            let uci = milkflint_sys::uci::Uci::new(milkflint_sys::Root::system());
            match uci.load(&package.to_string_lossy()) {
                Ok(Some(p)) => {
                    say(
                        io::stdout(),
                        &milkflint_core::ucjson::to_string(&p.to_ucode()),
                    );
                    say(io::stdout(), "\n");
                    0
                }
                _ => 1,
            }
        }
        // a dev check (dev check): a fixture's passes
        // applied, with the driver's files under a folder, every write logged
        ("dev-airtime-trace", [file, root]) => milkflint_collectors::airtime::trace_main(
            &file.to_string_lossy(),
            &root.to_string_lossy(),
            &mut io::stdout().lock(),
            &mut io::stderr().lock(),
        ),
        // a dev check (dev check): what the airtime
        // service reads through nl80211, beside ucode's module
        ("dev-airtime-nl80211", given) => milkflint_collectors::airtime::nl80211_main(
            given,
            &mut io::stdout().lock(),
            &mut io::stderr().lock(),
        ),
        // a dev check (dev check): the logs keeper's
        // line helpers on each line of stdin, as JSON lines
        ("dev-log-lines", []) => {
            let mut input = Vec::new();
            if io::Read::read_to_end(&mut io::stdin().lock(), &mut input).is_err() {
                return 1;
            }
            let body = input.strip_suffix(b"\n").unwrap_or(&input);
            let mut out = io::stdout().lock();
            if !input.is_empty() {
                for line in body.split(|b| *b == b'\n') {
                    let v = milkflint_collectors::logs::model::lines::check_line(line);
                    say(&mut out, &milkflint_core::ucjson::to_string(&v));
                    say(&mut out, "\n");
                }
            }
            0
        }
        // a dev check (dev check): an interface's
        // stations as the logs keeper reads them over nl80211
        ("dev-station-dump", [dev]) => station_dump(&dev.to_string_lossy()),
        // a dev check (dev check): the scanner's parser
        // on a pretend radio's networks
        ("dev-wifi-scan-fixture", given) => {
            milkflint_wireless::scan::fixture_main(given, &mut io::stdout().lock())
        }
        // dev checks (dev check): the VPN's tables
        // written for `nft -c`, and its probe's query sent plainly
        (dev, rest) if dev.starts_with("dev-vpn-") => vpn_cli::dev_main(dev, rest),
        // dev checks (dev check): the firewall's
        // inside networks (one a line, sorted), the addresses of the
        // devices with these MACs (comma-separated), and their connections
        // cut (how many addresses were)
        ("dev-zones-inside", []) => zones_inside(),
        ("dev-conntrack-addresses-of", macs) => {
            let macs = lossy(macs);
            let addrs =
                milkflint_sys::conntrack::addresses_of(&milkflint_sys::Root::system(), &macs);
            say(io::stdout(), &format!("{}\n", addrs.join(",")));
            0
        }
        ("dev-conntrack-cut", addrs) => {
            let n = milkflint_sys::conntrack::cut(&milkflint_sys::Root::system(), &lossy(addrs));
            say(io::stdout(), &format!("{n}\n"));
            0
        }
        // a dev check (dev check): a name's first IPv4
        // address from one DNS server (ADDR or ADDR#PORT), or an empty line
        ("dev-dns-a", [name, server]) => dns_a(&name.to_string_lossy(), &server.to_string_lossy()),
        // dev checks (dev check):
        // AdGuard Home's API, YAML reader/writer, and settings_for_installed check
        ("dev-agh-api", [method, path, rest @ ..]) => {
            let body = rest.first().map(|s| s.to_string_lossy().into_owned());
            agh_api(
                &method.to_string_lossy(),
                &path.to_string_lossy(),
                body.as_deref(),
            )
        }
        ("dev-agh-yaml", given) => agh_yaml(given),
        ("dev-agh-check", [file]) => agh_check(&file.to_string_lossy()),
        #[cfg(feature = "schema")]
        ("dev-schema", []) => emit_schema(),
        _ => {
            say(io::stderr(), USAGE);
            2
        }
    }
}

#[cfg(feature = "schema")]
fn build_manifest() -> milkflint_ubus::schema::Manifest {
    let mut objects = Vec::new();
    for feature in features::ALL {
        for obj in (feature.objects)() {
            objects.push(obj.manifest(feature.name));
        }
    }
    milkflint_ubus::schema::Manifest::from_objects(objects)
}

#[cfg(feature = "schema")]
fn emit_schema() -> u8 {
    let manifest = build_manifest();
    let Ok(json) = serde_json::to_string_pretty(&manifest) else {
        say(io::stderr(), "failed to serialize schema manifest\n");
        return 1;
    };
    let mut out = io::stdout().lock();
    say(&mut out, &json);
    say(&mut out, "\n");
    0
}

const USAGE: &str = "usage: milkflintd serve <feature> | features | version | <tool> [args]\n";

fn lossy(args: &[OsString]) -> Vec<String> {
    args.iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect()
}

/// `milkflintd dev-zones-inside`: the inside zones' networks, sorted.
fn zones_inside() -> u8 {
    let uci = milkflint_sys::uci::Uci::new(milkflint_sys::Root::system());
    let Ok(firewall) = uci.load("firewall") else {
        return 1;
    };
    let mut nets = milkflint_sys::zones::inside_networks(firewall.as_ref());
    nets.sort();
    let mut out = io::stdout().lock();
    for n in nets {
        say(&mut out, &format!("{n}\n"));
    }
    0
}

/// `milkflintd dev-dns-a <name> <addr[#port]>`: the first A record the
/// server gives for `name` (asked as `resolv.query` asks, 2 s at most).
fn dns_a(name: &str, server: &str) -> u8 {
    let (addr, port) = server.split_once('#').unwrap_or((server, "53"));
    let (Ok(ip), Ok(port)) = (addr.parse::<std::net::IpAddr>(), port.parse::<u16>()) else {
        say(
            io::stderr(),
            "usage: milkflintd dev-dns-a <name> <addr[#port]>\n",
        );
        return 2;
    };
    let Ok(rt) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return 1;
    };
    let answers = rt.block_on(milkflint_sys::resolv::query(
        &[std::net::SocketAddr::new(ip, port)],
        &[name.to_owned()],
        std::time::Duration::from_secs(2),
    ));
    let first = answers
        .iter()
        .find(|(n, _)| n == name)
        .and_then(|(_, r)| r.a.first())
        .map_or("", String::as_str);
    say(io::stdout(), &format!("{first}\n"));
    0
}

/// `milkflintd dev-station-dump <dev>`: `{ mac: { field: value } }`.
fn station_dump(dev: &str) -> u8 {
    use milkflint_collectors::logs::stations::{StationSource as _, SystemStations};
    let ifindex = milkflint_core::names::is_device_name(dev)
        .then(|| {
            milkflint_sys::Root::system()
                .read_line(format!("/sys/class/net/{dev}/ifindex"))
                .and_then(|i| i.parse::<u32>().ok())
        })
        .flatten();
    let Some(ifindex) = ifindex else {
        say(io::stderr(), "no such interface\n");
        return 1;
    };
    match SystemStations::default().stations(ifindex) {
        Ok(list) => {
            let mut out = serde_json::Map::new();
            for s in list {
                let v = serde_json::json!({
                    "signal": s.signal, "inactive": s.inactive_time,
                    "tx_packets": s.tx_packets, "tx_bytes": s.tx_bytes, "tx_retries": s.tx_retries,
                    "tx_failed": s.tx_failed, "rx_packets": s.rx_packets, "rx_bytes": s.rx_bytes,
                    "tx_bitrate": s.tx_bitrate, "rx_bitrate": s.rx_bitrate,
                });
                drop(out.insert(s.mac, v));
            }
            say(
                io::stdout(),
                &milkflint_core::ucjson::to_string(&serde_json::Value::Object(out)),
            );
            say(io::stdout(), "\n");
            0
        }
        Err(e) => {
            say(io::stderr(), &format!("{e}\n"));
            1
        }
    }
}

/// `milkflintd dev-agh-api <METHOD> <PATH> [JSON_BODY]`.
fn agh_api(method: &str, path: &str, body_text: Option<&str>) -> u8 {
    let body = body_text
        .filter(|s| !s.is_empty() && *s != "null")
        .and_then(|s| serde_json::from_str::<serde_json::Value>(s).ok());
    let Ok(rt) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return 1;
    };
    let env = milkflint_security::adguardhome::service::Env::system();
    let reply = rt
        .block_on(env.api(method, path, body.as_ref(), 10))
        .unwrap_or(serde_json::Value::Null);
    say(io::stdout(), &milkflint_core::ucjson::to_string(&reply));
    say(io::stdout(), "\n");
    0
}

/// `milkflintd dev-agh-yaml get <FILE> <KEY>` | `set <FILE> <KEY> <RAW|[]>`.
fn agh_yaml(args: &[OsString]) -> u8 {
    use milkflint_security::adguardhome::yaml::{self, Repl};
    let s = |i: usize| args.get(i).map(|v| v.to_string_lossy().into_owned());
    match (s(0).as_deref(), s(1), s(2), s(3)) {
        (Some("get"), Some(file), Some(key), None) => {
            let Ok(text) = std::fs::read_to_string(&file) else {
                return 1;
            };
            let tree = yaml::parse(&text);
            let val = yaml::value(tree.as_ref(), &key);
            say(io::stdout(), &milkflint_core::ucjson::to_string(&val));
            say(io::stdout(), "\n");
            0
        }
        (Some("set"), Some(file), Some(key), Some(raw)) => {
            let Ok(text) = std::fs::read_to_string(&file) else {
                return 1;
            };
            let repl = if raw == "[]" {
                Repl::List(Vec::new())
            } else {
                Repl::Raw(raw)
            };
            let Some(next) = yaml::set(&text, &key, &repl) else {
                return 1;
            };
            u8::from(std::fs::write(&file, next).is_err())
        }
        _ => 2,
    }
}

/// `milkflintd dev-agh-check <FILE>`: runs `settings_for_installed` on `<FILE>`.
fn agh_check(file: &str) -> u8 {
    let Ok(text) = std::fs::read_to_string(file) else {
        return 1;
    };
    let Ok(rt) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return 1;
    };
    let env = milkflint_security::adguardhome::service::Env::system();
    let mut why = Vec::new();
    let fixed = rt.block_on(
        milkflint_security::adguardhome::pkg_hook::settings_for_installed(
            &env,
            text.clone(),
            &mut why,
        ),
    );
    let out = serde_json::json!({
        "ok": fixed.is_some(),
        "changed": fixed.as_deref().is_some_and(|f| f != text),
        "why": why,
    });
    say(io::stdout(), &milkflint_core::ucjson::to_string(&out));
    say(io::stdout(), "\n");
    0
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

    /// The links milkflint-daemon installs to the binary, as its Makefile
    /// reads them (`$(cat files/tools)`): /usr/libexec/milkflint/<name>
    /// and /www/cgi-bin/<name>.
    const TOOLS_FILE: &str =
        include_str!("../../../../../package/milkflint/milkflint-daemon/files/tools");
    const CGIS_FILE: &str =
        include_str!("../../../../../package/milkflint/milkflint-daemon/files/cgis");
    const PKG_HOOKS_FILE: &str =
        include_str!("../../../../../package/milkflint/milkflint-daemon/files/pkg-hooks");

    fn names(file: &str) -> Vec<&str> {
        file.split_whitespace().collect()
    }

    #[test]
    fn every_installed_tool_runs() {
        // a name without a tool or a daemon would be a link that fails
        // only on the router
        for name in names(TOOLS_FILE) {
            assert!(
                tool(name).is_some() || daemons::is_daemon(name),
                "files/tools has {name}, which milkflintd doesn't run"
            );
        }
    }

    #[test]
    fn every_installed_cgi_runs() {
        for name in names(CGIS_FILE) {
            assert!(
                tool(name).is_some(),
                "files/cgis has {name}, which milkflintd doesn't run"
            );
        }
    }

    #[test]
    fn pkg_hooks_match_installed_file() {
        let installed = names(PKG_HOOKS_FILE);
        for name in &installed {
            assert!(
                PKG_HOOKS.iter().any(|(n, _)| n == name),
                "files/pkg-hooks has {name}, which milkflintd doesn't run"
            );
        }
        for (name, _) in PKG_HOOKS {
            assert!(
                installed.contains(name),
                "PKG_HOOKS has {name}, which isn't in files/pkg-hooks"
            );
        }
        assert_eq!(twice(installed), Vec::<&str>::new(), "duplicate pkg-hook");
    }

    #[test]
    fn every_daemon_is_installed() {
        let tools = names(TOOLS_FILE);
        for (name, _) in daemons::DAEMONS {
            assert!(tools.contains(name), "{name} isn't in files/tools");
        }
    }

    #[test]
    fn every_tool_is_installed() {
        let (tools, cgis) = (names(TOOLS_FILE), names(CGIS_FILE));
        for (name, _) in TOOLS {
            assert!(
                tools.contains(name) || cgis.contains(name),
                "{name} is in neither files/tools nor files/cgis"
            );
        }
    }

    /// The names in `all` more than once.
    fn twice(mut all: Vec<&'static str>) -> Vec<&'static str> {
        all.sort_unstable();
        let mut out: Vec<&str> = all
            .windows(2)
            .filter_map(|w| w.first().filter(|first| w.get(1) == Some(*first)))
            .copied()
            .collect();
        out.dedup();
        out
    }

    #[test]
    fn each_name_once() {
        let installed = names(TOOLS_FILE)
            .into_iter()
            .chain(names(CGIS_FILE))
            .collect();
        assert_eq!(twice(installed), Vec::<&str>::new(), "installed twice");
        assert_eq!(
            twice(TOOLS.iter().map(|(n, _)| *n).collect()),
            Vec::<&str>::new()
        );
        assert_eq!(
            twice(daemons::DAEMONS.iter().map(|(n, _)| *n).collect()),
            Vec::<&str>::new()
        );
        assert_eq!(
            twice(features::ALL.iter().map(|f| f.name).collect()),
            Vec::<&str>::new(),
            "duplicate feature name"
        );
        assert_eq!(twice(vec!["a", "b", "a", "c", "a"]), vec!["a"]);
    }

    #[test]
    fn no_tool_is_named_as_a_subcommand() {
        // `milkflintd <name>` reaches every tool and daemon: none is
        // shadowed by the binary's own words
        let names = TOOLS
            .iter()
            .map(|(n, _)| *n)
            .chain(daemons::DAEMONS.iter().map(|(n, _)| *n));
        for name in names {
            assert!(
                !matches!(
                    name,
                    "serve" | "features" | "version" | "radar-scan-watchdog-end" | "pkg-hook"
                ) && !name.starts_with("dev-"),
                "{name}"
            );
        }
    }

    #[cfg(feature = "schema")]
    #[test]
    fn all_features_policy_matches_args_schema() {
        let mut mismatches = Vec::new();
        for feature in features::ALL {
            for obj in (feature.objects)() {
                mismatches.extend(milkflint_ubus::schema::check_policy_consistency(&obj));
            }
        }
        assert!(
            mismatches.is_empty(),
            "policy/args mismatches:\n{}",
            mismatches
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("\n")
        );
    }

    #[cfg(feature = "schema")]
    #[test]
    fn manifest_covers_every_feature() {
        let manifest = build_manifest();
        assert!(!manifest.objects.is_empty());
        let mut seen = std::collections::BTreeSet::new();
        for obj in &manifest.objects {
            assert!(!obj.methods.is_empty(), "{} has no methods", obj.object);
            for method in &obj.methods {
                assert!(
                    seen.insert((obj.object.as_str(), method.name.as_str())),
                    "duplicate method {}.{}",
                    obj.object,
                    method.name
                );
            }
        }
    }
}
