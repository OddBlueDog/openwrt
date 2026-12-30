//! The long-running tools (procd services of their features), each its own
//! process: `/usr/libexec/milkflint/<name>`.

use std::ffi::OsString;
use std::future::Future;
use std::io;
use std::pin::Pin;

use milkflint_sys::Host;
use milkflint_ubus::Bus;
use tokio::signal::unix::{SignalKind, signal};
use tracing::{error, info};

/// A daemon: runs until SIGTERM (`name` for its log lines, its arguments)
/// and gives its exit status.
type Daemon = fn(&str, &[OsString]) -> u8;

/// The daemons this build has, by name. The one list: [`run`] runs them
/// by it, and the tests check milkflint-daemon's `files/tools` has each.
pub(crate) const DAEMONS: &[(&str, Daemon)] = &[
    ("sensor-history", |name, _| {
        block_on_bus(name, |bus| async move {
            milkflint_collectors::sensors::run(&bus).await;
            0
        })
    }),
    // it takes its redirect away and says so when stopped
    ("adguardhome-monitor", |name, _| {
        block_on_bus_until(name, |bus, stop| async move {
            milkflint_security::adguardhome::daemon::run(&bus, stop).await;
            0
        })
    }),
    // the DNS filter's redirect, only while its front answers; taken away
    // when stopped
    ("dnsfilter-monitor", |name, _| {
        block_on_bus_until(name, |bus, stop| async move {
            milkflint_security::dnsfilter::daemon::run(&bus, stop).await;
            0
        })
    }),
    // it gives every device back the kernel's defaults when stopped
    ("airtime", |name, _| {
        block_on_bus_until(name, |bus, stop| async move {
            milkflint_collectors::airtime::run(&bus, stop).await;
            0
        })
    }),
    // exits 1 when logread stops (logd restarted), as the ucode monitor
    // did: procd starts it again; SIGTERM flushes final state and exits 0
    ("banip-monitor", |name, _| {
        block_on_until(name, |stop| async move {
            milkflint_security::banip::service::monitor::run_until(stop).await
        })
    }),
    // the packages an upgrade brought along, installed at the new firmware's
    // first start; it ends when that's done
    ("upgrade-packages", |name, _| {
        block_on(name, milkflint_system::upgrade::install::start)
    }),
    ("device-control", |name, _| {
        block_on(name, || async move {
            milkflint_security::device_control::daemon::run().await;
            0
        })
    }),
    // network-quality's probe: no ubus calls of its own
    ("netquality", |name, _| {
        block_on(name, || async move {
            milkflint_collectors::network_quality::run().await;
            0
        })
    }),
    // data-statistics' sampler (`--once` is a tool: see main.rs)
    ("usage-history", |name, _| {
        block_on(name, || async move {
            milkflint_collectors::data_statistics::run().await;
            0
        })
    }),
    // a VPN client tunnel's watcher, `run <tunnel>` (`probe`, `wanted` and
    // `tidy` are tools: see main.rs); a SIGTERM ends it at once, what it
    // started carries on
    ("vpn-watch", |name, args| {
        let Some(tunnel) = milkflint_network::vpn::cli::watch_daemon_tunnel(args) else {
            return 2;
        };
        block_on_bus_until(name, |bus, stop| async move {
            milkflint_network::vpn::watch::run(&bus, &tunnel, stop).await;
            0
        })
    }),
    // Tailscale kept as its page has it set (`tidy` is a tool: see main.rs)
    ("tailscale-keeper", |name, _| {
        block_on_bus_until(name, |bus, stop| async move {
            milkflint_network::tailscale::keeper::run(&bus, stop).await;
            0
        })
    }),
    // discovery between subnets, `run <pair>...` (`plan` is a tool: see
    // main.rs)
    ("mdns-reflector", |name, args| {
        let args = args.to_vec();
        block_on_until(name, |stop| async move {
            milkflint_network::mdns::run(&args, stop).await
        })
    }),
    // a UPS on the USB port, with its own ubus object (`present` is a tool:
    // see main.rs)
    ("ups-monitor", |name, _| {
        block_on_until(name, |stop| async move {
            milkflint_system::ups::run(stop).await;
            0
        })
    }),
    // Smart Queue's speed following a varying line, with its own ubus object
    // (`wanted` is a tool: see main.rs)
    ("autorate", |name, _| {
        block_on_until(name, |stop| async move {
            milkflint_network::autorate::run(stop).await;
            0
        })
    }),
    // exits when logread stops (logd restarted): procd starts it again
    ("radar-log", |name, _| {
        block_on(name, || {
            milkflint_wireless::wifi::radar_log::run(Host::system())
        })
    }),
    // `name=value` settings from its init script; exits 1 when logread
    // stops, as the ucode keeper did (procd starts it again)
    ("logs-keeper", |name, args| {
        let args: Vec<String> = args
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        block_on_bus(name, |bus| async move {
            milkflint_collectors::logs::keeper(bus, &args).await
        })
    }),
];

/// Whether `name` is a daemon's.
pub(crate) fn is_daemon(name: &str) -> bool {
    DAEMONS.iter().any(|(n, _)| *n == name)
}

/// Runs daemon `name` (with its arguments) until SIGTERM, if it is one.
pub(crate) fn run(name: &str, args: &[OsString]) -> Option<u8> {
    DAEMONS
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, daemon)| daemon(name, args))
}

/// SIGTERM or SIGINT, for a daemon that tidies up before it stops.
pub(crate) type Stop = Pin<Box<dyn Future<Output = ()> + Send>>;

/// Takes the two signals from here on; what it gives ends at the first.
pub(crate) fn stop() -> io::Result<Stop> {
    let mut term = signal(SignalKind::terminate())?;
    let mut int = signal(SignalKind::interrupt())?;
    Ok(Box::pin(async move {
        tokio::select! {
            _ = term.recv() => {}
            _ = int.recv() => {}
        }
    }))
}

/// Daemon without ubus that handles its own graceful `stop` signal.
fn block_on_until<F, Fut>(name: &str, daemon: F) -> u8
where
    F: FnOnce(Stop) -> Fut,
    Fut: Future<Output = u8>,
{
    crate::log::init(name);
    let ended = milkflint_sys::block_on(async {
        let code = daemon(stop()?).await;
        info!("stopped");
        io::Result::Ok(code)
    });
    ended.and_then(Result::ok).unwrap_or_else(|| {
        error!("no runtime or signal handlers");
        1
    })
}

/// Daemon without ubus cancelled immediately on SIGTERM/SIGINT.
fn block_on<F, Fut>(name: &str, daemon: F) -> u8
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = u8>,
{
    block_on_until(name, |stop| async move {
        tokio::select! {
            code = daemon() => code,
            () = stop => 0,
        }
    })
}

/// Daemon with ubus that handles its own graceful `stop` signal.
fn block_on_bus_until<F, Fut>(name: &str, daemon: F) -> u8
where
    F: FnOnce(Bus, Stop) -> Fut,
    Fut: Future<Output = u8>,
{
    block_on_until(name, |stop| async move {
        let bus = Bus::start(Vec::new());
        let code = daemon(bus.clone(), stop).await;
        bus.stop();
        code
    })
}

/// Daemon with ubus cancelled immediately on SIGTERM/SIGINT.
fn block_on_bus<F, Fut>(name: &str, daemon: F) -> u8
where
    F: FnOnce(Bus) -> Fut,
    Fut: Future<Output = u8>,
{
    block_on_until(name, |stop| async move {
        let bus = Bus::start(Vec::new());
        let code = tokio::select! {
            code = daemon(bus.clone()) => code,
            () = stop => 0,
        };
        bus.stop();
        code
    })
}
