//! Feature "data-statistics": nlbwmon's accounting and the 24-hour history.
//!
//! `milkflint.traffic` (nlbwmon's tables per device and per application,
//! its accounting periods, and the opt-in 24-hour per-device history) and
//! the history's sampler (`usage-history`, procd instance "history" of
//! `milkflint-data-statistics`). Replaces `features/data-statistics/rpcd.uc`,
//! `bin/usage-history` and `bin/usage-history.uc`.

pub mod model;
pub mod sampler;
pub mod service;
pub mod wire;

use milkflint_sys::{Root, SystemClock, SystemRunner};
use milkflint_ubus::Object;

/// The feature's objects.
pub fn objects() -> Vec<Object> {
    service::objects(Root::system(), SystemRunner, SystemClock)
}

/// The sampler's loop, until the process is stopped.
pub async fn run() {
    let env = sampler::Env::from_process();
    sampler::Sampler {
        root: &Root::system(),
        runner: &SystemRunner,
        clock: &SystemClock,
        env: &env,
    }
    .run()
    .await;
}

/// `usage-history --once`: one tick, then its exit status.
pub fn once() -> u8 {
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return 1;
    };
    runtime.block_on(async {
        let env = sampler::Env::from_process();
        sampler::Sampler {
            root: &Root::system(),
            runner: &SystemRunner,
            clock: &SystemClock,
            env: &env,
        }
        .once()
        .await
    })
}
