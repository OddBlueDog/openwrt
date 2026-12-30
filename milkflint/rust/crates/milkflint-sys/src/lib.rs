//! The only place MilkFlint touches the operating system. Features take
//! these as values, so their tests run on a Mac in milliseconds:
//!
//! - [`Root`]: files under `/` on a router, under a temporary folder in a
//!   test (`/proc`, `/sys` and `/etc/config` as fixtures)
//! - [`Clock`]: wall and monotonic time, frozen and stepped in tests
//! - [`Runner`]: programs run without a shell, in a process group of their
//!   own, killed whole at their deadline, their output capped
//! - [`Host`]: the three together, which a feature works on
//! - [`sched`]: the scheduler system calls musl's libc doesn't make
//! - [`nl80211`]: the kernel's Wi-Fi interface, over generic netlink
//! - [`tz`]: local time as musl gives it (OpenWrt's `/etc/TZ`)
//! - [`resolv`]: names looked up through the router's own DNS
//! - [`udp`]: a UDP socket that can only leave one way (a mark, a device)
//! - [`hidraw`]: USB HID devices' reports (a UPS)
//! - [`icmp`]: a raw ICMP socket on one device
//! - [`multicast`]: UDP multicast on one device, and the interfaces' addresses
//! - [`netlink`]: the kernel's neighbours and addresses, and CAKE's speed
//! - [`kept`]: what's kept after a restart, on the router's storage or in RAM
//!
//! The crate's `unsafe` is in [`sched`], one system call per block, in
//! [`signal`]'s wait for a process to end and [`hidraw`]'s for a report
//! (tokio's registration of their descriptors), and in [`hidraw`]'s two
//! ioctls, each with its reason.

#![deny(unsafe_code)]

pub mod bridge;
mod clock;
pub mod conntrack;
pub mod dns_path;
pub mod hidraw;
mod host;
pub mod icmp;
pub mod kept;
pub mod memory;
pub mod multicast;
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
pub mod wifi_quiet;
pub mod zones;

pub use clock::{Clock, FakeClock, SystemClock};
pub use host::Host;
pub use process::{
    Cmd, DEFAULT_MAX_OUTPUT, DEFAULT_TIMEOUT, FakeRunner, Lines, MAX_LINE, Output, RawLines,
    Runner, SystemRunner,
};
pub use root::Root;
pub use tz::{Tm, Tz};

/// Runs a command-line tool's async work on this thread until it's done;
/// `None` when the system hasn't what that takes (no descriptor left).
pub fn block_on<T>(work: impl Future<Output = T>) -> Option<T> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .ok()
        .map(|rt| rt.block_on(work))
}

#[cfg(test)]
use proptest as _;
#[cfg(test)]
use tempfile as _;

#[cfg(test)]
mod tests {
    #[test]
    fn a_tools_work_is_run_to_its_end() {
        let work = async {
            // timers and descriptors both work in it
            tokio::time::sleep(std::time::Duration::from_millis(1)).await;
            tokio::net::UdpSocket::bind("127.0.0.1:0").await.is_ok()
        };
        assert_eq!(super::block_on(work), Some(true));
    }
}
