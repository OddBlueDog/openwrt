//! `tailscale-keeper`: Tailscale kept as the page has it set.
//!
//! Run by `/etc/init.d/milkflint-tailscale` while Tailscale is turned on,
//! and started again whenever the settings or the networks change:
//!
//! - **The settings** are told to Tailscale once the router is connected:
//!   after a restart, when one changed, and when the router joined another
//!   tailnet, where Tailscale begins with settings of its own. One changed
//!   by hand with `tailscale set` stays until then. What it refused is kept
//!   for the page and tried again later.
//! - **The tailnet's names** ([`super::names`]): their ending is only known
//!   once the router is signed in, whether the page is open by then or not.
//!
//! `tailscale-keeper tidy`, the init's when it's turned off, takes the
//! names' forward away.

use std::future::Future;
use std::time::Duration;

use milkflint_sys::{Cmd, Runner};
use milkflint_ubus::Bus;
use serde_json::{Value, json};
use tokio::time::{Instant, sleep};

use super::names;
use super::report::Raw;
use super::service::{Env, STATE_FILE, Told};
use super::settings::Settings;
use super::wire::State;

/// While something is still to come: a sign-in, tailscaled's start.
const SOON: Duration = Duration::from_secs(3);
/// Once all is in place.
const IDLE: Duration = Duration::from_secs(30);
/// Before a setting Tailscale refused is tried again: twice as long after
/// each refusal, up to eight times this. `tailscale` is a big program to
/// start every minute for an exit node that has left the tailnet.
const AGAIN: Duration = Duration::from_secs(60);

/// The settings, and what Tailscale has been told of them.
#[derive(Debug)]
pub struct Keeper<R: Runner> {
    env: Env<R>,
    settings: Settings,
    /// The last time it was told, by an earlier run too.
    told: Option<Told>,
    /// How often in a row it refused them, and when they're tried again.
    refusals: u32,
    again: Option<Instant>,
}

impl<R: Runner> Keeper<R> {
    /// With the settings as they are now (a change starts it again).
    pub fn new(env: Env<R>) -> Self {
        Self {
            settings: env.settings(),
            told: env.told(),
            refusals: 0,
            again: None,
            env,
        }
    }

    /// One look, putting right what isn't; how long until the next.
    pub async fn turn(&mut self, bus: &Bus) -> Duration {
        let Some(raw) = self.env.raw(false).await else {
            return SOON;
        };
        let wait = self.settle(&raw).await;
        self.forward_names(bus, &raw).await;
        wait
    }

    /// The settings told, unless this tailnet has them; how long until they
    /// may need telling again.
    async fn settle(&mut self, raw: &Raw) -> Duration {
        // connected, no less: before that Tailscale doesn't know the tailnet's
        // devices, and takes an exit node that has long gone
        let connected = raw.state() == State::Running;
        let Some(id) = raw.id().filter(|_| connected) else {
            return SOON;
        };
        let flags = self.settings.flags();
        let last = self
            .told
            .as_ref()
            .filter(|t| t.id == id && t.flags == flags);
        let later = self.again.is_some_and(|at| Instant::now() < at);
        if last.is_some_and(|t| t.error.is_none() || later) {
            return IDLE;
        }
        let now = Told {
            id,
            flags,
            error: self.env.tell(&self.settings).await,
        };
        if now.error.is_none() {
            (self.refusals, self.again) = (0, None);
        } else {
            let wait = AGAIN.saturating_mul(1 << self.refusals.min(3));
            self.refusals = self.refusals.saturating_add(1);
            self.again = Instant::now().checked_add(wait);
        }
        if self.told.as_ref() != Some(&now) {
            if let Some(e) = &now.error {
                self.env
                    .log(&format!("Tailscale refused a setting: {e}"))
                    .await;
            }
            // /var/run is RAM; without the file the page says nothing of it
            if let Ok(v) = serde_json::to_value(&now) {
                self.env
                    .root
                    .write_json(STATE_FILE, &v, 0o600)
                    .unwrap_or(());
            }
            self.told = Some(now);
        }
        IDLE
    }

    /// The names' forward: there while they're on and the tailnet has them,
    /// gone once the router has left it. Anything between (tailscaled
    /// starting, a key to renew) leaves it as it is.
    async fn forward_names(&self, bus: &Bus, raw: &Raw) {
        let settled = match raw.state() {
            State::Running => true,
            State::NeedsLogin => !raw.signed_in(),
            _ => false,
        };
        if !settled {
            return;
        }
        let ending = raw
            .tailnet()
            .filter(|t| t.names && self.settings.names && raw.signed_in())
            .and_then(|t| t.suffix);
        forward(&self.env, bus, ending.as_deref()).await;
    }
}

/// Leaves dnsmasq with a forward for `ending`, or with none.
async fn forward<R: Runner>(env: &Env<R>, bus: &Bus, ending: Option<&str>) {
    let Some(batch) = env
        .config("dhcp")
        .and_then(|dhcp| names::changes(&dhcp, ending))
    else {
        return;
    };
    if let Err(e) = batch.apply(&*env.runner).await {
        env.log(&format!("the tailnet's names couldn't be set up: {e}"))
            .await;
        return;
    }
    // as a save on a page does: every service that reads it looks again
    let event = json!({ "type": "config.change", "data": { "package": "dhcp" } });
    drop(bus.call::<_, Value>("service", "event", &event).await);
}

impl<R: Runner> Env<R> {
    /// `logger -t milkflint-tailscale <msg>`.
    async fn log(&self, msg: &str) {
        let cmd = Cmd::new("/usr/bin/logger").args(["-t", "milkflint-tailscale", msg]);
        drop(self.runner.run(cmd).await);
    }
}

/// The daemon, until `stop`.
pub async fn run(bus: &Bus, stop: impl Future<Output = ()>) {
    let mut keeper = Keeper::new(Env::system());
    let mut stop = std::pin::pin!(stop);
    loop {
        let wait = keeper.turn(bus).await;
        tokio::select! {
            () = &mut stop => return,
            () = sleep(wait) => {}
        }
    }
}

/// `tailscale-keeper tidy`: what the keeper set up, taken away.
pub async fn tidy<R: Runner>(env: &Env<R>, bus: &Bus) {
    forward(env, bus, None).await;
    std::fs::remove_file(env.root.path(STATE_FILE)).unwrap_or(());
}

/// [`tidy`], as the init runs it.
pub fn tidy_main() -> u8 {
    let Ok(rt) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return 1;
    };
    rt.block_on(async {
        let bus = Bus::start(Vec::new());
        tidy(&Env::system(), &bus).await;
        bus.stop();
    });
    0
}

#[cfg(test)]
#[allow(
    clippy::panic_in_result_fn,
    clippy::let_underscore_must_use,
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::too_many_lines,
    reason = "tests"
)]
mod tests;
