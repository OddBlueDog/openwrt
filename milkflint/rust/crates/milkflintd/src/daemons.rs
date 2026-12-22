//! The long-running tools (procd services of their features), each its own
//! process: `/usr/libexec/milkflint/<name>`.

use std::ffi::OsString;
use std::future::Future;
use std::pin::Pin;

use milkflint_sys::{Root, SystemClock};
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
            milkflint_collectors::sensors::run(&Root::system(), &SystemClock, &bus).await;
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
    // exits when logread stops (logd restarted): procd starts it again
    ("radar-log", |name, _| {
        block_on_bus(name, |bus| async move {
            milkflint_wireless::wifi::radar_log(&bus).await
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
type Stop = Pin<Box<dyn Future<Output = ()> + Send>>;

/// Shared single-thread runtime and SIGTERM/SIGINT wiring for every daemon.
fn run_runtime<F, Fut>(name: &str, work: F) -> u8
where
    F: FnOnce(Stop) -> Fut,
    Fut: Future<Output = u8>,
{
    crate::log::init(name);
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            error!("no runtime: {e}");
            return 1;
        }
    };
    runtime.block_on(async move {
        let (Ok(mut term), Ok(mut int)) = (
            signal(SignalKind::terminate()),
            signal(SignalKind::interrupt()),
        ) else {
            error!("no signal handlers");
            return 1;
        };
        let stop: Stop = Box::pin(async move {
            tokio::select! {
                _ = term.recv() => {}
                _ = int.recv() => {}
            }
        });
        let code = work(stop).await;
        info!("stopped");
        code
    })
}

/// Daemon without ubus that handles its own graceful `stop` signal.
fn block_on_until<F, Fut>(name: &str, daemon: F) -> u8
where
    F: FnOnce(Stop) -> Fut,
    Fut: Future<Output = u8>,
{
    run_runtime(name, daemon)
}

/// Daemon without ubus cancelled immediately on SIGTERM/SIGINT.
fn block_on<F, Fut>(name: &str, daemon: F) -> u8
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = u8>,
{
    run_runtime(name, |stop| async move {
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
    run_runtime(name, |stop| async move {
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
    run_runtime(name, |stop| async move {
        let bus = Bus::start(Vec::new());
        let code = tokio::select! {
            code = daemon(bus.clone()) => code,
            () = stop => 0,
        };
        bus.stop();
        code
    })
}
