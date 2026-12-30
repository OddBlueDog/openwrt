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

use milkflint_sys::{Host, block_on};
use milkflint_ubus::Object;

/// The feature's objects.
pub fn objects() -> Vec<Object> {
    service::objects_with(Host::system())
}

/// The router's.
fn sampler() -> sampler::Sampler {
    sampler::Sampler {
        host: Host::system(),
        env: sampler::Env::of(|name| std::env::var(name).ok()),
    }
}

/// The sampler's loop, until the process is stopped.
pub async fn run() {
    sampler().run().await;
}

/// `usage-history --once`: one tick, then its exit status.
pub fn once() -> u8 {
    block_on(sampler().once()).unwrap_or(1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use milkflint_sys::Root;

    /// On a router without the page's settings it's off.
    #[test]
    fn once_with_nothing_set() {
        if std::env::var_os("MILKFLINT_LINUX").is_some() {
            assert_eq!(once(), 0);
            assert!(!Root::system().exists(sampler::STATE));
        }
    }
}
