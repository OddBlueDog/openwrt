//! The stations the logs keeper writes about, in the shape its lines use:
//! read through the shared nl80211 client
//! ([`milkflint_sys::nl80211::Nl80211`]), or a test's list.

use std::io;

use milkflint_sys::nl80211::{self, Nl80211, RateInfo};
use tokio::sync::Mutex;

/// One station as the keeper's lines use it; `None` where the kernel didn't
/// say.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Station {
    /// `aa:bb:cc:dd:ee:ff`, lower case.
    pub mac: String,
    /// dBm.
    pub signal: Option<i64>,
    /// ms since it was last heard.
    pub inactive_time: Option<u64>,
    /// Packets sent to it.
    pub tx_packets: Option<u64>,
    /// Bytes sent to it (the 64-bit counter where there is one).
    pub tx_bytes: Option<u64>,
    /// Retries.
    pub tx_retries: Option<u64>,
    /// Frames it never acknowledged.
    pub tx_failed: Option<u64>,
    /// Packets from it.
    pub rx_packets: Option<u64>,
    /// Bytes from it.
    pub rx_bytes: Option<u64>,
    /// The last rate sent at, in 100 kbit/s (`bitrate32`, else `bitrate`).
    pub tx_bitrate: Option<u64>,
    /// The last rate received at, in 100 kbit/s.
    pub rx_bitrate: Option<u64>,
}

fn rate(r: Option<&RateInfo>) -> Option<u64> {
    let r = r?;
    r.bitrate32
        .map(u64::from)
        .or_else(|| r.bitrate.map(u64::from))
}

impl Station {
    /// From the shared client's station; `None` without an address.
    pub fn from_nl80211(s: &nl80211::Station) -> Option<Self> {
        Some(Self {
            mac: nl80211::format_mac(s.mac?),
            signal: s.signal.map(i64::from),
            inactive_time: s.inactive_time.map(u64::from),
            tx_packets: s.tx_packets.map(u64::from),
            tx_bytes: s.tx_bytes64.or_else(|| s.tx_bytes.map(u64::from)),
            tx_retries: s.tx_retries.map(u64::from),
            tx_failed: s.tx_failed.map(u64::from),
            rx_packets: s.rx_packets.map(u64::from),
            rx_bytes: s.rx_bytes64.or_else(|| s.rx_bytes.map(u64::from)),
            tx_bitrate: rate(s.tx_bitrate.as_ref()),
            rx_bitrate: rate(s.rx_bitrate.as_ref()),
        })
    }
}

/// Where the stations come from: the kernel, or a test's list.
pub trait StationSource: Send + Sync + std::fmt::Debug {
    /// Interface `ifindex`'s stations.
    ///
    /// # Errors
    /// The kernel's (no such interface), or the socket's.
    fn stations(&self, ifindex: u32) -> io::Result<Vec<Station>>;
}

/// The kernel's, through one nl80211 connection kept open, one dump at a
/// time.
#[derive(Debug, Default)]
pub struct SystemStations {
    conn: Mutex<Nl80211>,
}

impl StationSource for SystemStations {
    fn stations(&self, ifindex: u32) -> io::Result<Vec<Station>> {
        // (the keeper gave up on the last dump; its thread hasn't)
        let Ok(mut conn) = self.conn.try_lock() else {
            return Err(io::ErrorKind::WouldBlock.into());
        };
        let list = conn.stations(ifindex)?;
        drop(conn);
        Ok(list.iter().filter_map(Station::from_nl80211).collect())
    }
}

#[cfg(test)]
#[allow(
    clippy::panic_in_result_fn,
    clippy::let_underscore_must_use,
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    reason = "tests"
)]
mod tests {
    use super::*;

    #[test]
    fn from_the_shared_client() {
        let s = nl80211::Station {
            mac: Some([2, 0, 0, 0, 1, 0]),
            signal: Some(-40),
            inactive_time: Some(10),
            tx_bytes: Some(5),
            tx_bytes64: Some(1 << 40),
            rx_bytes: Some(7),
            tx_bitrate: Some(RateInfo {
                bitrate: Some(65),
                bitrate32: Some(1201),
                ..RateInfo::default()
            }),
            rx_bitrate: Some(RateInfo {
                bitrate: Some(65),
                ..RateInfo::default()
            }),
            ..nl80211::Station::default()
        };
        let got = Station::from_nl80211(&s).unwrap();
        assert_eq!(got.mac, "02:00:00:00:01:00");
        assert_eq!((got.tx_bytes, got.rx_bytes), (Some(1 << 40), Some(7)));
        assert_eq!((got.tx_bitrate, got.rx_bitrate), (Some(1201), Some(65)));
        assert_eq!((got.signal, got.inactive_time), (Some(-40), Some(10)));
        assert_eq!(Station::from_nl80211(&nl80211::Station::default()), None);
    }

    /// A dump the kernel never finishes holds the connection: the next is
    /// refused rather than left waiting for it, a thread each time.
    #[test]
    fn one_dump_at_a_time() {
        let source = std::sync::Arc::new(SystemStations::default());
        let (said, says) = std::sync::mpsc::channel();
        let stuck = source.conn.try_lock().unwrap();
        let next = std::sync::Arc::clone(&source);
        drop(std::thread::spawn(move || {
            said.send(next.stations(1).unwrap_err().kind())
        }));
        let answer = says.recv_timeout(std::time::Duration::from_secs(5));
        assert_eq!(answer, Ok(io::ErrorKind::WouldBlock));
        drop(stuck);
    }

    #[test]
    fn an_interface_the_kernel_doesnt_have() {
        let source = SystemStations::default();
        // the lock isn't held by a call that failed
        for _ in 0..2 {
            assert!(source.stations(u32::MAX).is_err());
        }
    }
}
