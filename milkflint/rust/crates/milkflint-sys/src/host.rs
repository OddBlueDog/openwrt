//! What a feature works on: the router's files, programs and time in one
//! value, so a feature adds only what is its own.

use std::sync::Arc;

use crate::uci::{self, Package};
use crate::{Clock, Cmd, Output, Root, Runner, SystemClock, SystemRunner};

/// `logger`, whose lines the Logs page shows by their tag.
const LOGGER: &str = "/usr/bin/logger";

/// Files, programs and time: the router's, or a test's.
#[derive(Debug)]
pub struct Host<R = SystemRunner> {
    /// Files.
    pub root: Root,
    /// Programs.
    pub runner: Arc<R>,
    /// The time.
    pub clock: Arc<dyn Clock>,
}

// By hand: a derived one would ask for `R: Clone`, which an `Arc` doesn't.
impl<R> Clone for Host<R> {
    fn clone(&self) -> Self {
        Self {
            root: self.root.clone(),
            runner: Arc::clone(&self.runner),
            clock: Arc::clone(&self.clock),
        }
    }
}

impl Host<SystemRunner> {
    /// The router's.
    pub fn system() -> Self {
        Self::new(Root::system(), SystemRunner, SystemClock)
    }
}

impl<R> Host<R> {
    /// On `root`, with `runner` and `clock`.
    pub fn new(root: Root, runner: R, clock: impl Clock + 'static) -> Self {
        Self {
            root,
            runner: Arc::new(runner),
            clock: Arc::new(clock),
        }
    }

    /// Seconds since 1970.
    pub fn now(&self) -> i64 {
        self.clock.unix()
    }

    /// Seconds since the router started, for how long something takes: NTP
    /// setting the time doesn't move them.
    pub fn steady(&self) -> i64 {
        i64::try_from(self.clock.monotonic().as_secs()).unwrap_or(i64::MAX)
    }

    /// `/etc/config/<package>` with its saved changes, `None` when it's
    /// missing or doesn't parse.
    pub fn uci(&self, package: &str) -> Option<Package> {
        uci::load(&self.root, package)
    }
}

impl<R: Runner> Host<R> {
    /// Runs a program; `None` when it couldn't.
    pub async fn run(&self, cmd: Cmd) -> Option<Output> {
        self.runner.run(cmd).await.ok()
    }

    /// Whether a program ran and its exit code was 0.
    pub async fn succeeds(&self, cmd: Cmd) -> bool {
        self.run(cmd).await.is_some_and(|o| o.success())
    }

    /// `logger -t tag line`. It is written even if the call that wanted it
    /// ends first.
    pub async fn log(&self, tag: &str, line: &str) {
        let cmd = Cmd::new(LOGGER).args(["-t", tag, line]).keep_on_drop();
        drop(self.run(cmd).await);
    }
}

#[cfg(test)]
#[allow(
    clippy::panic_in_result_fn,
    clippy::arithmetic_side_effects,
    reason = "tests"
)]
mod tests {
    use super::*;
    use crate::{FakeClock, FakeRunner};

    #[tokio::test]
    async fn what_a_feature_asks_of_it() -> std::io::Result<()> {
        let dir = tempfile::tempdir()?;
        let root = Root::at(dir.path());
        root.mkdir_all("/etc/config");
        root.write_atomic("/etc/config/a", b"config t 's'\n\toption o '1'\n", 0o644)?;
        let runner = FakeRunner::new()
            .answer("/bin/yes", Output::ok("y"))
            .answer("/bin/no", Output::failed(1, ""))
            .answer(LOGGER, Output::ok(""));
        let clock = FakeClock::new(1_700_000_000);
        let host = Host::new(root, runner.clone(), clock.clone());

        assert_eq!(host.now(), 1_700_000_000);
        let before = host.steady();
        clock.advance(std::time::Duration::from_secs(5));
        clock.set_wall(1_600_000_000);
        assert_eq!((host.now(), host.steady() - before), (1_600_000_000, 5));
        let package = host.uci("a");
        assert_eq!(
            package.as_ref().and_then(|p| p.get_str("s", "o")),
            Some("1")
        );
        assert!(host.uci("missing").is_none());

        assert!(host.succeeds(Cmd::new("/bin/yes")).await);
        assert!(!host.succeeds(Cmd::new("/bin/no")).await);
        assert!(!host.succeeds(Cmd::new("/bin/missing")).await);
        host.clone().log("tag", "a line").await;
        let last = runner.seen().last().map(Cmd::display);
        assert_eq!(last.as_deref(), Some("/usr/bin/logger -t tag a line"));
        Ok(())
    }
}
