//! The UPS monitor: looks at the UPS, follows what it says ([`Watch`]), has
//! the router act on it ([`Actions`]) and keeps what the page shows.

use std::pin::pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use milkflint_sys::hidraw::Reports;
use milkflint_sys::uci::Uci;
use milkflint_sys::{Host, Root, Runner};

use super::actions::Actions;
use super::daemons::Daemon;
use super::model::{self, Reading, Settings, Watch};
use super::usb::{self, Open, Usb};
use super::wire::{Link, Power, Readings, Source, Status};

/// The monitor's surroundings: the router's, or a test's.
#[derive(Debug, Clone)]
pub struct Env<R, P> {
    pub host: Host<R>,
    pub open: Open<P>,
    pub daemons: [Daemon; 2],
}

/// Whether there's a UPS to follow: one on the USB port, or a program
/// installed that may have one.
pub fn present(root: &Root) -> bool {
    usb::present(root) || Daemon::on_router().iter().any(|d| d.installed(root))
}

/// What's known of the UPS after a look at it.
#[derive(Debug, Default)]
pub struct Seen {
    pub source: Source,
    pub link: Link,
    pub name: String,
    pub serial: String,
    /// What it says; for one that fell silent, what it last said.
    pub reading: Option<Reading>,
}

/// What the ubus object answers with: all of the last look.
#[derive(Debug, Default)]
pub struct Shown {
    pub status: Status,
    pub readings: Readings,
}

/// Follows one UPS: see [`Monitor::run`].
#[derive(Debug)]
pub struct Monitor<R, P> {
    host: Host<R>,
    open: Open<P>,
    daemons: [Daemon; 2],
    actions: Actions<R>,
    usb: Usb<P>,
    watch: Watch,
    /// Those of the last look.
    settings: Settings,
    shared: Arc<Mutex<Shown>>,
    /// When the power shown last changed (monotonic).
    changed: Duration,
}

impl<R: Runner, P: Reports + 'static> Monitor<R, P> {
    pub fn new(env: Env<R, P>) -> Self {
        let actions = Actions {
            host: env.host.clone(),
        };
        Self {
            // started again in the middle of a power cut (a crash, an
            // upgraded package): the drives are still to come back
            watch: Watch::resumed(actions.drives_held()),
            settings: Settings::default(),
            changed: env.host.clock.monotonic(),
            shared: Arc::default(),
            usb: Usb::None,
            host: env.host,
            open: env.open,
            daemons: env.daemons,
            actions,
        }
    }

    /// What the last look saw, for the ubus object.
    pub fn shared(&self) -> Arc<Mutex<Shown>> {
        Arc::clone(&self.shared)
    }

    /// Looks at the UPS every [`Watch::next_look`], and at once when it
    /// sends something by itself, until `stop`.
    pub async fn run(mut self, stop: impl Future<Output = ()> + Send) {
        let mut stop = pin!(stop);
        let mut due = self.host.clock.monotonic();
        loop {
            let now = self.host.clock.monotonic();
            let next = if now >= due {
                due = now.saturating_add(model::EVERY_MAINS);
                let seen = self.look().await;
                self.follow(seen).await
            } else {
                // the UPS sent something by itself, or went
                self.follow(self.usb.seen()).await
            };
            // sooner when the power just went, never later for a report
            due = due.min(now.saturating_add(next));
            tokio::select! {
                () = &mut stop => return,
                () = self.usb.wait(due.saturating_sub(now)) => {}
            }
        }
    }

    /// Asks the UPS for its readings: the one on the USB port, or else the
    /// one a program on this router has.
    async fn look(&mut self) -> Seen {
        self.usb.look(&self.host.root, self.open).await;
        let usb = self.usb.seen();
        if usb.reading.is_some() {
            return usb;
        }
        for daemon in &self.daemons {
            if daemon.installed(&self.host.root)
                && let Ok(report) = daemon.read().await
            {
                return Seen {
                    source: daemon.source(),
                    link: if report.reading.is_some() {
                        Link::Connected
                    } else {
                        Link::Lost
                    },
                    name: report.name,
                    serial: report.serial,
                    reading: report.reading,
                };
            }
        }
        usb
    }

    /// Acts on what was seen, shows it, and says when to look again.
    async fn follow(&mut self, seen: Seen) -> Duration {
        let settings = self.settings();
        let now = self.host.clock.monotonic();
        // the way to the drives when the UPS is gone for good
        if !settings.unmount {
            self.actions.mount_again().await;
        }
        // nothing read: nothing changes, neither a cut's start nor its end.
        // What one that fell silent said last stands only for a cut: nobody
        // knows if the mains it had are still there
        let stands =
            |r: &&Reading| r.knows_power() && (r.on_battery() || seen.link == Link::Connected);
        if let Some(reading) = seen.reading.as_ref().filter(stands)
            && let Some(event) = self.watch.step(reading, now, &settings)
        {
            self.actions.act(event, &settings).await;
        }
        let next = seen
            .reading
            .as_ref()
            .map_or(model::EVERY_MAINS, |r| self.watch.next_look(r));
        self.show(seen, now);
        next
    }

    /// The saved settings; as they were while the file can't be read, which
    /// doesn't say that they're the defaults.
    fn settings(&mut self) -> Settings {
        if let Ok(milkflint) = Uci::new(self.host.root.clone()).load("milkflint") {
            self.settings = Settings::read(milkflint.as_ref());
        }
        self.settings
    }

    fn show(&mut self, seen: Seen, now: Duration) {
        let mut shown = super::lock(&self.shared);
        let old = std::mem::take(&mut shown.status);
        let known = seen.reading.as_ref().filter(|r| r.knows_power());
        let power = match known.map(Reading::on_battery) {
            // not known: as it last was
            None if seen.link != Link::Unsupported => old.power,
            Some(true) if self.watch.is_low() => Power::Low,
            Some(true) => Power::Battery,
            _ => Power::Mains,
        };
        // the numbers of one that fell silent are old
        let r = seen
            .reading
            .filter(|_| seen.link == Link::Connected)
            .unwrap_or_default();
        if power != old.power {
            self.changed = now;
        }
        // one that's lost is still named: which one is missing
        let lost = seen.link == Link::Lost && seen.name.is_empty();
        let (source, name, serial) = if lost {
            (old.source, old.name, old.serial)
        } else {
            (seen.source, seen.name, seen.serial)
        };
        shown.status = Status {
            source,
            link: seen.link,
            name,
            serial,
            power,
            since: now.saturating_sub(self.changed).as_secs(),
            watts: r.watts(),
            charging: r.charging,
            replace: r.replace,
            overload: r.overload,
            charge: r.charge,
            runtime: r.runtime,
            load: r.load,
            input_volts: r.input_volts.map(tenths),
            battery_volts: r.battery_volts.map(tenths),
            drives_unmounted: self.actions.drives_held(),
        };
        shown.readings = Readings {
            readings: self.usb.raw(),
        };
    }
}

fn tenths(n: u32) -> f64 {
    f64::from(n) / 10.0
}
