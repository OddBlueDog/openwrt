//! Netlink replies (`milkflint_sys::nft::acknowledged`) and atomic batch
//! encoding (`replace_batch` / `update_batch`). Arbitrary kernel reply bytes
//! must never panic or acknowledge what they are too short for, and arbitrary
//! batch inputs must either fail cleanly or produce aligned netlink framing
//! with `NLM_F_ACK` only on `NFNL_MSG_BATCH_END`.
#![no_main]

use libfuzzer_sys::fuzz_target;
use milkflint_sys::nft::{Element, SetDelta, SetUpdate, acknowledged, replace_batch, update_batch};

const NLMSG_HDRLEN: usize = 16;
const NFNL_MSG_BATCH_BEGIN: u16 = 0x10;
const NFNL_MSG_BATCH_END: u16 = 0x11;
const NLM_F_REQUEST: u16 = 0x0001;
const NLM_F_ACK: u16 = 0x0004;

fn u16_at(buf: &[u8], at: usize) -> Option<u16> {
    buf.get(at..at + 2)
        .and_then(|s| <[u8; 2]>::try_from(s).ok())
        .map(u16::from_ne_bytes)
}

fn u32_at(buf: &[u8], at: usize) -> Option<u32> {
    buf.get(at..at + 4)
        .and_then(|s| <[u8; 4]>::try_from(s).ok())
        .map(u32::from_ne_bytes)
}

fn check_batch_framing(batch: &[u8], ack_seq: u32) {
    let mut at = 0_usize;
    let mut count = 0_usize;
    let mut first_ty = None;
    let mut last_ty = None;
    let mut last_seq = None;
    let mut last_flags = None;
    while at < batch.len() {
        let len = usize::try_from(u32_at(batch, at).expect("nlmsg_len")).expect("usize len");
        let ty = u16_at(batch, at + 4).expect("nlmsg_type");
        let flags = u16_at(batch, at + 6).expect("nlmsg_flags");
        let seq = u32_at(batch, at + 8).expect("nlmsg_seq");
        assert!(len >= NLMSG_HDRLEN, "nlmsg too short: {len}");
        assert!(at + len <= batch.len(), "nlmsg past batch end");
        if first_ty.is_none() {
            first_ty = Some(ty);
            assert_eq!(seq, 0, "BATCH_BEGIN must have seq 0");
            assert_eq!(flags & NLM_F_ACK, 0, "BATCH_BEGIN must not request ACK");
        } else if ty != NFNL_MSG_BATCH_END {
            assert_eq!(flags & NLM_F_ACK, 0, "inner message must not request ACK");
        }
        last_ty = Some(ty);
        last_seq = Some(seq);
        last_flags = Some(flags);
        count += 1;
        let aligned = (len + 3) & !3;
        at += aligned;
    }
    assert_eq!(at, batch.len(), "batch length not 4-byte aligned");
    assert!(count >= 3, "batch must wrap at least one inner message");
    assert_eq!(first_ty, Some(NFNL_MSG_BATCH_BEGIN));
    assert_eq!(last_ty, Some(NFNL_MSG_BATCH_END));
    assert_eq!(last_seq, Some(ack_seq));
    assert_eq!(last_flags, Some(NLM_F_REQUEST | NLM_F_ACK));
}

fn next_str<'a>(cur: &mut &'a [u8]) -> &'a str {
    let n = cur.first().copied().map_or(0, usize::from);
    *cur = cur.get(1..).unwrap_or_default();
    let take = n.min(cur.len());
    let (head, tail) = cur.split_at(take);
    *cur = tail;
    std::str::from_utf8(head).unwrap_or("valid_name")
}

fn next_bytes<'a>(cur: &mut &'a [u8]) -> &'a [u8] {
    let n = cur.first().copied().map_or(0, usize::from);
    *cur = cur.get(1..).unwrap_or_default();
    let take = n.min(cur.len());
    let (head, tail) = cur.split_at(take);
    *cur = tail;
    head
}

fuzz_target!(|data: &[u8]| {
    // 1. Replies: never a panic, and no ACK in fewer bytes than a full
    // 36-byte nlmsgerr. The fixed number lets short inputs hit every header
    // boundary cleanly.
    let ack_seq = u32_at(data, 0).unwrap_or(1);
    let body = data.get(4..).unwrap_or(data);
    for (reply, seq) in [(body, ack_seq), (data, 1)] {
        if acknowledged(reply, seq).is_ok_and(|acked| acked) {
            assert!(reply.len() >= 2 * NLMSG_HDRLEN + 4, "a cut reply's ACK");
        }
    }

    // 2. Batch encoders: arbitrary table/set names, element keys and timeouts
    // must either fail with Err or produce valid netlink framing.
    let mut cur = data;
    let table = next_str(&mut cur);
    let set_a = next_str(&mut cur);
    let set_b = next_str(&mut cur);
    let mut elems_a = Vec::new();
    let mut destroys_a = Vec::new();
    while !cur.is_empty() && elems_a.len() < 16 {
        let mode = cur[0];
        cur = &cur[1..];
        let key = next_bytes(&mut cur);
        let timeout_ms = match mode & 3 {
            0 => None,
            1 => Some(0),
            2 => Some(u64::from(mode)),
            _ => Some(u64::MAX),
        };
        elems_a.push(Element { key, timeout_ms });
        if mode & 4 != 0 {
            destroys_a.push(key);
        }
    }

    if let Ok((batch, seq)) = replace_batch(
        table,
        &[
            SetUpdate {
                set: set_a,
                elements: &elems_a,
            },
            SetUpdate {
                set: set_b,
                elements: &[],
            },
        ],
    ) {
        check_batch_framing(&batch, seq);
    }

    if let Ok(Some((batch, seq))) = update_batch(
        table,
        &[
            SetDelta {
                set: set_a,
                destroy: &destroys_a,
                add: &elems_a,
            },
            SetDelta {
                set: set_b,
                destroy: &[],
                add: &[],
            },
        ],
    ) {
        check_batch_framing(&batch, seq);
    }
});
