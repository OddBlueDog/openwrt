//! Feature "dnsfilter": the DNS filter's router side.
//!
//! The filter itself is `milkflint-dns` (`rust/dns/`); this is what runs
//! it: the `dnsfilter-monitor` daemon, which keeps the
//! redirect to the front only while the front answers, and the `dnsfilter`
//! tool the init and the schedule call (`prepare`, `update <why>`).

pub mod daemon;
pub mod devices;
pub mod env;
pub mod model;
pub mod policies;
pub mod service;
pub mod update;
pub mod wire;

pub use service::objects;

use std::ffi::OsString;
use std::io::Write;

use milkflint_sys::{Runner, block_on};

use env::Env;
use model::Why;
use update::Ended;

const USAGE: &str =
    "usage: dnsfilter prepare | dnsfilter off | dnsfilter update <scheduled|retry|now>\n";

/// What the `dnsfilter` tool is asked to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Job {
    /// `prepare`: the roles' directories and the front's settings, before
    /// the init starts the front.
    Prepare,
    /// `off`: no schedule (the init, when the filter is not wanted).
    Off,
    /// `update <why>`: one round of updates.
    Update(Why),
}

fn job(args: &[OsString]) -> Option<Job> {
    let args: Vec<_> = args.iter().map(|a| a.to_string_lossy()).collect();
    let words: Vec<&str> = args.iter().map(AsRef::as_ref).collect();
    Some(match words.as_slice() {
        ["prepare"] => Job::Prepare,
        ["off"] => Job::Off,
        ["update", "scheduled"] => Job::Update(Why::Scheduled),
        ["update", "retry"] => Job::Update(Why::Retry),
        ["update", "now"] => Job::Update(Why::Now),
        _ => return None,
    })
}

/// Does `job`: 1 when a round of updates could not be made, 0 when the
/// index was replaced or kept as the round decided.
async fn run<R: Runner>(env: &Env<R>, job: Job) -> u8 {
    match job {
        Job::Prepare => {
            env.prepare().await;
            let _: Option<String> = env.write_settings(&env.tunnels());
            env.sync_schedule(true).await;
            0
        }
        Job::Off => {
            env.sync_schedule(false).await;
            0
        }
        Job::Update(why) => u8::from(matches!(
            update::round(env, why).await,
            Ended::Refused { .. } | Ended::Failed(_)
        )),
    }
}

/// The `dnsfilter` tool on the router.
pub fn main(args: &[OsString], err: &mut dyn Write) -> u8 {
    let Some(job) = job(args) else {
        drop(err.write_all(USAGE.as_bytes()));
        return 2;
    };
    block_on(run(&Env::system(), job)).unwrap_or(1)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "tests")]
mod tests {
    use milkflint_sys::{Cmd, FakeClock, FakeRunner, Host, Root};

    use super::*;
    use crate::crontab::CRONTAB;

    #[test]
    fn the_tools_jobs() {
        let job = |line: &str| job(&line.split(' ').map(OsString::from).collect::<Vec<_>>());
        assert_eq!(job("prepare"), Some(Job::Prepare));
        assert_eq!(job("off"), Some(Job::Off));
        for (word, why) in [
            ("scheduled", Why::Scheduled),
            ("retry", Why::Retry),
            ("now", Why::Now),
        ] {
            assert_eq!(job(&format!("update {word}")), Some(Job::Update(why)));
        }
        for bad in ["", "update", "update later", "off now"] {
            assert_eq!(job(bad), None, "{bad}");
        }
    }

    #[tokio::test]
    async fn prepared_before_the_front_starts_and_off_without_a_schedule() {
        let dir = tempfile::tempdir().unwrap();
        let env = Env(Host::new(
            Root::at(dir.path()),
            FakeRunner::new(),
            FakeClock::new(1_800_000_000),
        ));
        env.root.mkdir_all("/etc/config");
        let on = b"config dnsfilter 'dnsfilter'\n\toption enabled '1'\n";
        let config = "/etc/config/milkflint";
        env.root.write_atomic(config, on, 0o644).unwrap();
        assert_eq!(run(&env, Job::Prepare).await, 0);
        for made in [model::FRONT_DIR, model::BUILD_DIR, model::SETTINGS] {
            assert!(env.root.exists(made), "{made}");
        }
        assert!(
            env.root
                .read_or_empty(CRONTAB)
                .contains("dnsfilter update scheduled")
        );
        let owned: Vec<String> = env.runner.seen().iter().map(Cmd::display).collect();
        assert!(
            owned.iter().any(|c| c.starts_with("/bin/chown -h ")),
            "{owned:?}"
        );

        // settings that can't be read leave both as they were
        let made = || [model::SETTINGS, CRONTAB].map(|path| env.root.read_or_empty(path));
        let before = made();
        let broken = b"config dnsfilter 'dnsfilter'\n\toption mode 'observe'\nconfig 'half\n";
        env.root.write_atomic(config, broken, 0o644).unwrap();
        assert_eq!(run(&env, Job::Prepare).await, 0);
        assert_eq!(made(), before);
        env.root.write_atomic(config, on, 0o644).unwrap();

        assert_eq!(run(&env, Job::Off).await, 0);
        assert_eq!(env.root.read_or_empty(CRONTAB), "");
        // no memory to be read of: a round can't be made
        assert_eq!(run(&env, Job::Update(Why::Now)).await, 1);
        env.root.write_atomic(config, b"", 0o644).unwrap();
        assert_eq!(run(&env, Job::Update(Why::Now)).await, 0, "off: none due");
    }
}
