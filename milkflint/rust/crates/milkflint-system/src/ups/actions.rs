//! What a power cut has the router do, through the programs it has already.

use std::io;
use std::time::Duration;

use milkflint_sys::{Cmd, Host, Runner};

use super::model::{Event, Settings};
use crate::storage::service::HOLD;

const STORAGE: &str = "/etc/init.d/milkflint-storage";
const NLBW: &str = "/usr/sbin/nlbw";

/// Carries out the monitor's [`Event`]s.
#[derive(Debug)]
pub struct Actions<R> {
    pub host: Host<R>,
}

impl<R: Runner> Actions<R> {
    /// Whether the drives are unmounted for a low battery.
    pub fn drives_held(&self) -> bool {
        self.host.root.exists(HOLD)
    }

    pub async fn act(&self, event: Event, settings: &Settings) {
        match event {
            Event::PowerCut => {
                self.log("warn", "power cut: on the UPS's battery").await;
                if settings.flush {
                    self.flush().await;
                }
            }
            Event::BatteryLow => {
                self.log("warn", "the UPS's battery is low").await;
                if settings.unmount && self.host.root.is_executable(STORAGE) {
                    self.unmount().await;
                }
            }
            Event::PowerBack => {
                self.log("notice", "the mains are back").await;
                self.mount_again().await;
            }
        }
    }

    /// Writes the traffic counts nlbwmon has in RAM to where it keeps them,
    /// and everything written but not on the flash yet. (The logs that are
    /// kept are written as they come.)
    async fn flush(&self) {
        if self.host.root.is_executable(NLBW) {
            self.run_quietly(Cmd::new(NLBW).args(["-c", "commit"]))
                .await;
        }
        self.run_quietly(Cmd::new("/bin/sync").timeout(Duration::from_secs(30)))
            .await;
    }

    /// The storage feature's own shutdown: what has the drives open is
    /// stopped, then they're unmounted. The router stays on: one that's
    /// switched off doesn't start again when the mains are back before the
    /// battery is empty.
    async fn unmount(&self) {
        // first, so none is mounted again meanwhile (in RAM: a restart,
        // once the battery ran out, starts without it)
        if let Err(e) = self.hold() {
            self.log("err", &format!("can't keep the drives unmounted: {e}"))
                .await;
            return;
        }
        self.storage("shutdown").await;
        self.log("notice", "USB drives unmounted until the mains are back")
            .await;
    }

    fn hold(&self) -> io::Result<()> {
        if let Some(dir) = self.host.root.path(HOLD).parent() {
            std::fs::create_dir_all(dir)?;
        }
        self.host.root.write_atomic(HOLD, b"", 0o644)
    }

    /// Mounts the drives a low battery unmounted; nothing if it didn't.
    pub async fn mount_again(&self) {
        if std::fs::remove_file(self.host.root.path(HOLD)).is_ok() {
            self.storage("start").await;
        }
    }

    async fn storage(&self, action: &str) {
        self.run_quietly(
            Cmd::new(STORAGE)
                .arg(action)
                .timeout(Duration::from_secs(120)),
        )
        .await;
    }

    async fn log(&self, level: &str, text: &str) {
        let priority = format!("daemon.{level}");
        self.run_quietly(Cmd::new("/usr/bin/logger").args([
            "-t",
            "milkflint-ups",
            "-p",
            &priority,
            text,
        ]))
        .await;
    }

    /// Runs `cmd`; one that fails is said in the monitor's own log, as
    /// there's nothing else to do about it in the middle of a power cut.
    async fn run_quietly(&self, cmd: Cmd) {
        let what = cmd.display();
        match self.host.runner.run(cmd).await {
            Ok(o) if o.success() => {}
            Ok(o) => tracing::warn!("{what}: {}", o.stderr_text().trim()),
            Err(e) => tracing::warn!("{what}: {e}"),
        }
    }
}
