//! The only place MilkFlint touches the operating system. Features take
//! these as values, so their tests run on a Mac in milliseconds:
//!
//! - [`Root`]: files under `/` on a router, under a temporary folder in a
//!   test (`/proc`, `/sys` and `/etc/config` as fixtures)
//! - [`Clock`]: wall and monotonic time, frozen and stepped in tests
//! - [`Runner`]: programs run without a shell, in a process group of their
//!   own, killed whole at their deadline, their output capped
//! - [`sched`]: the scheduler system calls musl's libc doesn't make
//! - [`nl80211`]: the kernel's Wi-Fi interface, over generic netlink
//! - [`tz`]: local time as musl gives it (OpenWrt's `/etc/TZ`)
//! - [`resolv`]: names looked up through the router's own DNS
//! - [`udp`]: a UDP socket that can only leave one way (a mark, a device)
//! - [`kept`]: what's kept after a restart, on the router's storage or in RAM
//!
//! The crate's `unsafe` is in [`sched`], one system call per block, and in
//! [`signal`]'s wait for a process to end (tokio's registration of its
//! pidfd), each with its reason.

#![deny(unsafe_code)]

mod clock;
pub mod conntrack;
pub mod dns_path;
pub mod kept;
pub mod memory;
pub mod netlink;
pub mod nft;
pub mod nl80211;
pub mod pkgdb;
mod process;
pub mod resolv;
mod root;
pub mod sched;
pub mod schedule;
pub mod signal;
pub mod sock;
pub mod tz;
pub mod uci;
pub mod udp;
pub mod vpn;
pub mod zones;

pub use clock::{Clock, FakeClock, SystemClock, system_monotonic, system_realtime};
pub use process::{
    Cmd, DEFAULT_MAX_OUTPUT, DEFAULT_TIMEOUT, FakeRunner, Lines, MAX_LINE, Output, RawLines,
    Runner, SystemRunner,
};
pub use root::Root;
pub use tz::{Tm, Tz};

#[cfg(test)]
use proptest as _;
#[cfg(test)]
use tempfile as _;
