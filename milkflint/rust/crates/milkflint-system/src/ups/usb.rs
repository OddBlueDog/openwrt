//! The UPS on the USB port: found, opened, and asked for its readings.

use std::io;
use std::time::Duration;

use milkflint_sys::Root;
use milkflint_sys::hidraw::{self, Device, Kind, Reports};

use super::model::{self, Found, Gauge};
use super::service::Seen;
use super::wire::{Link, Raw, Source};

/// Opens a HID device by its node.
pub type Open<P> = fn(&Root, &str) -> io::Result<P>;

/// Whether there's one: one that can be read, or that needs saying it can't.
pub fn present(root: &Root) -> bool {
    hidraw::devices(root)
        .iter()
        .any(|d| model::found(d).is_some())
}

/// The UPS on the USB port, as far as it could be opened.
#[derive(Debug)]
pub enum Usb<P> {
    None,
    Unsupported(Device),
    Open {
        device: Device,
        gauge: Gauge,
        port: P,
        /// How many looks in a row it answered nothing, nor sent anything;
        /// `None` while nothing has been heard from it at all.
        silent: Option<u32>,
        /// It has answered a question: some only send.
        answers: bool,
    },
}

/// From here it doesn't answer any more, and what it last said is old.
const SILENT: u32 = 2;
/// The same for one that only sends: it does when something changes, which
/// can take minutes on the mains.
const QUIET: u32 = 30;

impl<P: Reports + 'static> Usb<P> {
    /// Whether it's there but says nothing, any more or so far.
    const fn is_silent(&self) -> bool {
        match self {
            Self::Open {
                silent: Some(times),
                answers,
                ..
            } => *times >= if *answers { SILENT } else { QUIET },
            Self::Open { silent: None, .. } => true,
            Self::None | Self::Unsupported(_) => false,
        }
    }

    /// The UPS as it is; the reading of one that's lost is its last, if it
    /// ever gave one.
    pub fn seen(&self) -> Seen {
        let (link, device, reading) = match self {
            Self::None => return Seen::default(),
            Self::Unsupported(device) => (Link::Unsupported, device, None),
            Self::Open {
                device,
                gauge,
                silent,
                ..
            } => {
                let link = if self.is_silent() {
                    Link::Lost
                } else {
                    Link::Connected
                };
                (link, device, silent.map(|_| gauge.reading().clone()))
            }
        };
        Seen {
            source: Source::Usb,
            link,
            name: device.name.clone(),
            serial: device.serial.clone(),
            reading,
        }
    }

    /// Every number that was read, as it came.
    pub fn raw(&self) -> Vec<Raw> {
        match self {
            Self::Open { gauge, .. } if !self.is_silent() => gauge.raw(),
            _ => Vec::new(),
        }
    }

    /// Asks the UPS for its readings; finds it first when there's none, or
    /// it went (unplugged, or it started again).
    pub async fn look(&mut self, root: &Root, open: Open<P>) {
        let there = match self {
            Self::None => false,
            Self::Unsupported(d) | Self::Open { device: d, .. } => {
                root.exists(format!("{}/{}", hidraw::CLASS, d.node))
            }
        };
        if !there {
            *self = Self::find(root, open);
        } else if let Self::Open {
            silent: Some(times),
            ..
        } = self
        {
            // starts again with whatever it says next
            *times = times.saturating_add(1);
        }
        if !there || self.is_silent() {
            // what it only sends when it changes, as it is now
            self.ask(Kind::Input).await;
        }
        self.ask(Kind::Feature).await;
    }

    fn find(root: &Root, open: Open<P>) -> Self {
        for device in hidraw::devices(root) {
            match model::found(&device) {
                Some(Found::Ups(fields)) => {
                    if let Ok(port) = open(root, &device.node) {
                        return Self::Open {
                            device,
                            gauge: Gauge::new(fields),
                            port,
                            silent: None,
                            answers: false,
                        };
                    }
                }
                Some(Found::Unsupported) => return Self::Unsupported(device),
                None => {}
            }
        }
        Self::None
    }

    /// Asks for every report of `kind` with a reading in it. A UPS that's
    /// slow to answer holds a thread of its own, not the page's calls.
    async fn ask(&mut self, kind: Kind) {
        let mut ups = std::mem::replace(self, Self::None);
        let asked = tokio::task::spawn_blocking(move || {
            if let Self::Open {
                gauge,
                port,
                silent,
                answers,
                ..
            } = &mut ups
            {
                for (id, len) in gauge.reports(kind) {
                    // one it doesn't answer for leaves its readings as they were
                    if let Ok(report) = port.ask(kind, id, len) {
                        gauge.asked(kind, &report);
                        (*silent, *answers) = (Some(0), true);
                    }
                }
            }
            ups
        });
        *self = asked.await.unwrap_or(Self::None);
    }

    /// Until `time` is over, or the UPS sent a report or went.
    pub async fn wait(&mut self, time: Duration) {
        let Self::Open {
            gauge,
            port,
            silent,
            ..
        } = self
        else {
            return tokio::time::sleep(time).await;
        };
        let sent = tokio::time::timeout(time, port.sent()).await;
        match sent {
            Ok(Ok(report)) => {
                gauge.sent(&report);
                *silent = Some(0);
            }
            Ok(Err(_)) => *self = Self::None,
            Err(_) => {}
        }
    }
}
