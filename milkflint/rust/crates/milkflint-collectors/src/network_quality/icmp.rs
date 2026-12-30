//! Native in-process ICMP over IPv4 echo probing using kernel receive timestamps.
//!
//! Avoids spawning `/bin/ping` every round while matching busybox `ping`'s
//! round-trip semantics (IPv4 echo request/reply, RTT in milliseconds to
//! 0.001 ms, kernel `SO_TIMESTAMP` with monotonic fallback across NTP steps).

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::{Duration, Instant};

use milkflint_sys::Clock;
use milkflint_sys::icmp::checksum;
use milkflint_sys::sock::Stamped;

/// Fixed echo payload (`8`-byte header + `8`-byte payload = 16 bytes, matching
/// `bench-prober`).
const PAYLOAD: [u8; 8] = *b"milkflnt";
const PACKET_LEN: usize = 8 + PAYLOAD.len();

/// Builds an ICMP over IPv4 Echo Request packet with `id` and `seq` on the stack.
pub fn echo_packet(id: u16, seq: u16) -> [u8; PACKET_LEN] {
    let [id0, id1] = id.to_be_bytes();
    let [sq0, sq1] = seq.to_be_bytes();
    let [p0, p1, p2, p3, p4, p5, p6, p7] = PAYLOAD;
    let mut pkt = [
        8, 0, 0, 0, id0, id1, sq0, sq1, p0, p1, p2, p3, p4, p5, p6, p7,
    ];
    let csum = checksum(&pkt);
    if let Some(slot) = pkt.get_mut(2..4) {
        slot.copy_from_slice(&csum.to_be_bytes());
    }
    pkt
}

/// Extracts `(src_ip, seq)` from a raw IPv4 ICMP Echo Reply matching `id`.
pub fn reply_match(raw: &[u8], id: u16) -> Option<(Ipv4Addr, u16)> {
    let first = *raw.first()?;
    // IPv4 version nibble
    if first >> 4 != 4 {
        return None;
    }
    let ihl = usize::from(first & 0x0f).saturating_mul(4);
    if ihl < 20 || ihl.saturating_add(8) > raw.len() {
        return None;
    }
    let icmp = raw.get(ihl..)?;
    // Type 0 (Echo Reply), Code 0
    if *icmp.first()? != 0 || *icmp.get(1)? != 0 {
        return None;
    }
    let got_id = u16::from_be_bytes([*icmp.get(4)?, *icmp.get(5)?]);
    if got_id != id {
        return None;
    }
    let seq = u16::from_be_bytes([*icmp.get(6)?, *icmp.get(7)?]);
    let src = raw.get(12..16)?;
    let ip = Ipv4Addr::new(*src.first()?, *src.get(1)?, *src.get(2)?, *src.get(3)?);
    Some((ip, seq))
}

/// Rounds an RTT in milliseconds to 0.001 ms (matching busybox `ping`'s
/// microsecond precision) and clamps non-finite/negative values.
#[allow(
    clippy::suboptimal_flops,
    reason = "match standard half-up rounding to 0.001 ms"
)]
fn round_ms(ms: f64) -> Option<f64> {
    if !ms.is_finite() {
        return None;
    }
    let clamped = ms.max(0.0);
    Some((clamped * 1000.0 + 0.5).trunc() / 1000.0)
}

#[allow(
    clippy::cast_precision_loss,
    reason = "epoch microseconds fit cleanly in f64 milliseconds"
)]
fn clock_wall_ms(clock: &dyn Clock) -> f64 {
    (clock.unix_micros() as f64) / 1000.0
}

struct Pending {
    seq: u16,
    sent_mono: Instant,
    sent_wall: f64,
    deadline: Instant,
    rtt: Option<f64>,
}

/// Pings all IPv4 `(target, timeout)` pairs concurrently over a single raw
/// ICMP socket (opened for this batch and closed immediately on return so no
/// idle raw socket stays registered in the kernel).
///
/// Returns `None` if opening a raw ICMP socket fails (e.g. unprivileged
/// environment), signaling the caller to fall back to `/bin/ping`.
pub async fn ping_batch(
    targets: &[(Ipv4Addr, Duration)],
    id: u16,
    seq: &mut u16,
    clock: &dyn Clock,
) -> Option<Vec<Option<f64>>> {
    if targets.is_empty() {
        return Some(Vec::new());
    }
    let sock = Stamped::icmp().ok()?;
    let mut buf = [0_u8; 256];
    // Drain any stray ICMP packets queued right as the socket opened.
    while sock.recv_into(&mut buf).is_some() {}

    let mut probes: Vec<Pending> = Vec::with_capacity(targets.len());
    for &(ip, timeout) in targets {
        *seq = seq.wrapping_add(1);
        let s = *seq;
        let pkt = echo_packet(id, s);
        let sent_mono = Instant::now();
        let sent_wall = clock_wall_ms(clock);
        let sent = sock.send_to(&pkt, SocketAddr::new(IpAddr::V4(ip), 0));
        let deadline = if sent {
            sent_mono.checked_add(timeout).unwrap_or(sent_mono)
        } else {
            sent_mono
        };
        probes.push(Pending {
            seq: s,
            sent_mono,
            sent_wall,
            deadline,
            rtt: None,
        });
    }

    // until each has its answer or is past its deadline
    loop {
        let now = Instant::now();
        let waiting = probes.iter().filter(|p| p.rtt.is_none());
        let furthest = waiting.map(|p| p.deadline).filter(|d| now < *d).max();
        let Some(until) = furthest else {
            break;
        };
        sock.wait(until.saturating_duration_since(now)).await;
        while let Some((n, at)) = sock.recv_into(&mut buf) {
            // the id and sequence say which probe it answers (each probe of the
            // batch has its own); not where it came from: a gateway may answer
            // from another of its addresses, and busybox ping counts that too
            let reply = buf.get(..n).and_then(|raw| reply_match(raw, id));
            let Some((_from, rseq)) = reply else {
                continue;
            };
            let recv_now = Instant::now();
            if let Some(p) = probes.iter_mut().find(|p| p.rtt.is_none() && p.seq == rseq)
                && recv_now <= p.deadline
            {
                let mono_ms = p.sent_mono.elapsed().as_secs_f64() * 1000.0;
                // Prefer kernel SO_TIMESTAMP unless a wall-clock step moved it out of bounds.
                let ms = at
                    .filter(|&ts| ts >= p.sent_wall && (ts - p.sent_wall) <= mono_ms + 5.0)
                    .map_or(mono_ms, |ts| ts - p.sent_wall);
                p.rtt = round_ms(ms);
            }
        }
    }

    Some(probes.into_iter().map(|p| p.rtt).collect())
}

#[cfg(test)]
#[allow(
    clippy::panic_in_result_fn,
    clippy::let_underscore_must_use,
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    clippy::float_cmp,
    reason = "tests"
)]
mod tests {
    use super::*;
    use milkflint_sys::{FakeClock, SystemClock};
    use proptest::prelude::*;

    fn fake_ipv4_reply(src: [u8; 4], id: u16, seq: u16, ihl_words: u8, icmp_type: u8) -> Vec<u8> {
        let ihl = usize::from(ihl_words) * 4;
        let mut raw = vec![0_u8; ihl + PACKET_LEN];
        raw[0] = 0x40 | (ihl_words & 0x0f);
        raw[12..16].copy_from_slice(&src);
        raw[ihl] = icmp_type;
        raw[ihl + 1] = 0;
        raw[ihl + 4..ihl + 6].copy_from_slice(&id.to_be_bytes());
        raw[ihl + 6..ihl + 8].copy_from_slice(&seq.to_be_bytes());
        raw[ihl + 8..ihl + PACKET_LEN].copy_from_slice(&PAYLOAD);
        raw
    }

    #[test]
    fn echo_packet_checksum_verifies_to_zero() {
        let pkt = echo_packet(0x1234, 0x0007);
        assert_eq!(pkt[0], 8);
        assert_eq!(pkt[1], 0);
        assert_eq!(checksum(&pkt), 0);
    }

    #[test]
    fn reply_match_validates_headers_and_ids() {
        let ok = fake_ipv4_reply([1, 1, 1, 1], 42, 9, 5, 0);
        assert_eq!(reply_match(&ok, 42), Some((Ipv4Addr::new(1, 1, 1, 1), 9)));
        // Wrong id
        assert_eq!(reply_match(&ok, 43), None);
        // Echo Request (type 8), not Reply (type 0)
        let req = fake_ipv4_reply([1, 1, 1, 1], 42, 9, 5, 8);
        assert_eq!(reply_match(&req, 42), None);
        // IPv4 options (ihl = 6 -> 24-byte header)
        let opts = fake_ipv4_reply([10, 0, 2, 2], 42, 77, 6, 0);
        assert_eq!(
            reply_match(&opts, 42),
            Some((Ipv4Addr::new(10, 0, 2, 2), 77))
        );
        // Truncated
        assert_eq!(reply_match(&ok[..24], 42), None);
        // Invalid IHL < 5
        let bad_ihl = fake_ipv4_reply([1, 1, 1, 1], 42, 9, 4, 0);
        assert_eq!(reply_match(&bad_ihl, 42), None);
        // not IPv4
        let mut v6 = ok;
        v6[0] = 0x65;
        assert_eq!(reply_match(&v6, 42), None);
    }

    #[test]
    fn round_ms_matches_millisecond_precision() {
        assert_eq!(round_ms(9.9304), Some(9.93));
        assert_eq!(round_ms(9.9306), Some(9.931));
        assert_eq!(round_ms(-0.5), Some(0.0));
        assert_eq!(round_ms(f64::NAN), None);
    }

    /// Over the loopback, where the test may open a raw socket.
    #[tokio::test]
    async fn several_pinged_at_once() {
        let lo = |n: u8, ms: u64| (Ipv4Addr::new(127, 0, 0, n), Duration::from_millis(ms));
        let mut seq = u16::MAX;
        assert_eq!(
            ping_batch(&[], 7, &mut seq, &SystemClock).await,
            Some(Vec::new())
        );
        // the last two have no time to answer in; the first is still waited for
        let targets = [
            lo(1, 2000),
            lo(2, 2000),
            lo(3, 0),
            (Ipv4Addr::BROADCAST, Duration::ZERO),
        ];
        let got = ping_batch(&targets, 7, &mut seq, &SystemClock).await;
        if Stamped::icmp().is_err() {
            assert_eq!(got, None);
            return;
        }
        let got = got.unwrap();
        assert_eq!(seq, 3, "each has its own number, past 65535 too");
        for ms in &got[..2] {
            assert!(ms.is_some_and(|ms| ms < 2000.0), "{got:?}");
        }
        assert_eq!(got[2..], [None, None]);
        // nobody in time at all
        assert_eq!(
            ping_batch(&targets[2..], 7, &mut seq, &SystemClock).await,
            Some(vec![None, None])
        );
        // a clock that was stepped since: the time that passed counts
        let stepped = ping_batch(&targets[..1], 7, &mut seq, &FakeClock::new(0)).await;
        assert!(stepped.unwrap()[0].is_some_and(|ms| ms < 2000.0));
    }

    /// The gateway is waited for less long than the others. Its answer when
    /// it's no longer waited for changes nothing for them.
    #[tokio::test]
    async fn a_late_answer_ends_no_other_wait() {
        // an ICMP socket and the tests' link: only as root in their container
        if std::env::var_os("MILKFLINT_LINUX").is_none() {
            return;
        }
        let nobody = Ipv4Addr::new(192, 0, 2, 77);
        let targets = [
            (nobody, Duration::from_millis(50)),
            (nobody, Duration::from_secs(5)),
            (nobody, Duration::from_secs(5)),
        ];
        let (id, mut seq) = (0x7a11, 100);
        let answers = async {
            let sock = Stamped::icmp().unwrap();
            // the first one's comes between the others', and too late
            for answered in [102, 101, 103] {
                tokio::time::sleep(Duration::from_millis(150)).await;
                let mut answer = echo_packet(id, answered);
                answer[0] = 0;
                answer[2..4].fill(0);
                let sum = checksum(&answer);
                answer[2..4].copy_from_slice(&sum.to_be_bytes());
                assert!(sock.send_to(&answer, SocketAddr::from(([127, 0, 0, 1], 0))));
            }
        };
        let (rtts, ()) = tokio::join!(ping_batch(&targets, id, &mut seq, &SystemClock), answers);
        let rtts = rtts.unwrap();
        assert_eq!(rtts[0], None);
        assert!(rtts[1].is_some() && rtts[2].is_some(), "{rtts:?}");
    }

    proptest! {
        #[test]
        fn reply_match_never_panics(raw in prop::collection::vec(any::<u8>(), 0..128), id in any::<u16>()) {
            let _ = reply_match(&raw, id);
        }
    }
}
