//! Atomic `nf_tables` set updates over `NETLINK_NETFILTER`.
//!
//! Invoking `/usr/sbin/nft` to modify a set populates `libnftables`'s global
//! set-element cache across every table in the kernel (including huge unrelated
//! interval sets such as `banIP`'s ~100k-entry blocklists), burning seconds of
//! CPU per update on a router. Talking to `nf_tables` directly flushes,
//! deletes, or inserts elements in only the named sets in one kernel
//! transaction, independent of what else lives in the ruleset.
//!
//! Wire format: `linux/netlink.h`, `linux/netfilter/nfnetlink.h` and
//! `linux/netfilter/nf_tables.h`. Message headers and attribute headers are
//! host-endian; `nfgenmsg.res_id` and `NFTA_SET_ELEM_TIMEOUT` are big-endian.

use std::collections::VecDeque;
use std::fmt;
use std::io;
use std::sync::{Arc, Mutex};

use milkflint_core::lock;

/// `NLMSG_ERROR`.
const NLMSG_ERROR: u16 = 2;
/// `NLM_F_REQUEST`.
const NLM_F_REQUEST: u16 = 0x0001;
/// `NLM_F_ACK`.
const NLM_F_ACK: u16 = 0x0004;
/// `NLM_F_CREATE`.
const NLM_F_CREATE: u16 = 0x0400;
/// `NLA_F_NESTED`.
const NLA_F_NESTED: u16 = 0x8000;

/// `NFNL_SUBSYS_NFTABLES`.
const NFNL_SUBSYS_NFTABLES: u16 = 10;
/// `NFNL_MSG_BATCH_BEGIN`.
const NFNL_MSG_BATCH_BEGIN: u16 = 0x10;
/// `NFNL_MSG_BATCH_END`.
const NFNL_MSG_BATCH_END: u16 = 0x11;
/// `NFT_MSG_NEWSETELEM`.
const NFT_MSG_NEWSETELEM: u16 = (NFNL_SUBSYS_NFTABLES << 8) | 0x0c;
/// `NFT_MSG_DELSETELEM`.
const NFT_MSG_DELSETELEM: u16 = (NFNL_SUBSYS_NFTABLES << 8) | 0x0e;
/// `NFT_MSG_DESTROYSETELEM` (Linux 6.3+; ignores `ENOENT` on absent elements).
const NFT_MSG_DESTROYSETELEM: u16 = (NFNL_SUBSYS_NFTABLES << 8) | 0x1e;

/// `NFPROTO_INET`.
const NFPROTO_INET: u8 = 1;
/// `NFNETLINK_V0`.
const NFNETLINK_V0: u8 = 0;

/// `NFTA_SET_ELEM_LIST_TABLE`.
const NFTA_SET_ELEM_LIST_TABLE: u16 = 1;
/// `NFTA_SET_ELEM_LIST_SET`.
const NFTA_SET_ELEM_LIST_SET: u16 = 2;
/// `NFTA_SET_ELEM_LIST_ELEMENTS`.
const NFTA_SET_ELEM_LIST_ELEMENTS: u16 = 3;
/// `NFTA_LIST_ELEM`.
const NFTA_LIST_ELEM: u16 = 1;
/// `NFTA_SET_ELEM_KEY`.
const NFTA_SET_ELEM_KEY: u16 = 1;
/// `NFTA_SET_ELEM_TIMEOUT`.
const NFTA_SET_ELEM_TIMEOUT: u16 = 4;
/// `NFTA_DATA_VALUE`.
const NFTA_DATA_VALUE: u16 = 1;

/// `NFT_NAME_MAXLEN - 1` (NUL-terminated names fit in 256 bytes).
const MAX_NAME_LEN: usize = 255;
/// `NFT_DATA_VALUE_MAXLEN` (64 bytes, 16 32-bit registers).
const MAX_KEY_LEN: usize = 64;
/// Elements per `NFT_MSG_NEWSETELEM` / `NFT_MSG_DESTROYSETELEM` message: keeps
/// each message well under `u16::MAX` (`nla_len` limit) and under the 32 KiB
/// receive buffer if the kernel echoes a failing message in `NLMSG_ERROR`.
const MAX_ELEMS_PER_MSG: usize = 128;

const NLMSG_HDRLEN: usize = 16;

/// One binary key and optional timeout to insert into an `nf_tables` set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Element<'a> {
    /// Packed `NFTA_DATA_VALUE` key bytes matching the set's kernel layout.
    pub key: &'a [u8],
    /// Per-element expiry in milliseconds (`None` omits `NFTA_SET_ELEM_TIMEOUT`
    /// for permanent entries or set default; `Some(0)` is rejected).
    pub timeout_ms: Option<u64>,
}

/// One `inet` set to flush and repopulate inside an atomic batch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SetUpdate<'a> {
    /// Set name inside the table.
    pub set: &'a str,
    /// Replacement elements (empty means flush only).
    pub elements: &'a [Element<'a>],
}

/// Incremental `destroy` (absent-safe delete) and `add` operations for one
/// `inet` set inside an atomic batch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SetDelta<'a> {
    /// Set name inside the table.
    pub set: &'a str,
    /// Binary keys to destroy before adding (absent keys are ignored).
    pub destroy: &'a [&'a [u8]],
    /// Elements to add after destroying.
    pub add: &'a [Element<'a>],
}

/// Outcome parsed from a single `recv()` buffer of `NLMSG_ERROR` replies.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Reply {
    /// The batch commit (`ack_seq`) was acknowledged with error 0.
    pub acked: bool,
    /// Negative errno reported by the kernel on a failing message.
    pub error: Option<i32>,
}

/// Sends encoded `nf_tables` batches (the real kernel socket or a test fake).
pub trait BatchSender: Send + Sync + fmt::Debug {
    /// Sends `batch` and waits for the kernel's `ack_seq` acknowledgment.
    ///
    /// # Errors
    /// Socket, timeout, or kernel netlink error.
    fn send_batch(&self, batch: &[u8], ack_seq: u32) -> io::Result<()>;
}

/// Sends encoded `nf_tables` batches to the Linux kernel over `NETLINK_NETFILTER`.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemNft;

impl BatchSender for SystemNft {
    fn send_batch(&self, batch: &[u8], ack_seq: u32) -> io::Result<()> {
        send_batch(batch, ack_seq)
    }
}

/// A recorded batch sent to [`FakeNft`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedBatch {
    /// Encoded netlink batch bytes.
    pub bytes: Vec<u8>,
    /// Batch end sequence number carrying `NLM_F_ACK`.
    pub ack_seq: u32,
}

/// Test double for [`BatchSender`]: records every batch and returns scripted
/// results (defaulting to `Ok(())` when the script is empty).
#[derive(Debug, Clone, Default)]
pub struct FakeNft {
    results: Arc<Mutex<VecDeque<io::Result<()>>>>,
    seen: Arc<Mutex<Vec<RecordedBatch>>>,
}

impl FakeNft {
    /// A fake that accepts every batch.
    pub fn new() -> Self {
        Self::default()
    }

    /// Queues the next result returned by [`BatchSender::send_batch`].
    #[must_use]
    pub fn answer(self, result: io::Result<()>) -> Self {
        lock(&self.results).push_back(result);
        self
    }

    /// Batches recorded so far.
    pub fn seen(&self) -> Vec<RecordedBatch> {
        lock(&self.seen).clone()
    }
}

impl BatchSender for FakeNft {
    fn send_batch(&self, batch: &[u8], ack_seq: u32) -> io::Result<()> {
        lock(&self.seen).push(RecordedBatch {
            bytes: batch.to_vec(),
            ack_seq,
        });
        lock(&self.results).pop_front().unwrap_or(Ok(()))
    }
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    b.get(at..at.checked_add(2)?)?
        .first_chunk::<2>()
        .map(|x| u16::from_ne_bytes(*x))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    b.get(at..at.checked_add(4)?)?
        .first_chunk::<4>()
        .map(|x| u32::from_ne_bytes(*x))
}

const fn align4(n: usize) -> Option<usize> {
    match n.checked_add(3) {
        Some(v) => Some(v & !3),
        None => None,
    }
}

fn pad4(buf: &mut Vec<u8>) {
    let rem = buf.len() & 3;
    if rem != 0 {
        buf.resize(buf.len().saturating_add(4_usize.saturating_sub(rem)), 0);
    }
}

fn validate_name(name: &str, what: &str) -> io::Result<()> {
    if name.is_empty() || name.len() > MAX_NAME_LEN || name.as_bytes().contains(&0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("invalid nftables {what} name"),
        ));
    }
    Ok(())
}

fn validate_key(key: &[u8]) -> io::Result<()> {
    if key.is_empty() || key.len() > MAX_KEY_LEN {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid nftables set key",
        ));
    }
    Ok(())
}

fn validate_element(elem: &Element<'_>) -> io::Result<()> {
    validate_key(elem.key)?;
    if elem.timeout_ms == Some(0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "zero nftables element timeout",
        ));
    }
    Ok(())
}

fn push_nla(buf: &mut Vec<u8>, ty: u16, data: &[u8]) -> io::Result<()> {
    let len = 4_usize
        .checked_add(data.len())
        .and_then(|n| u16::try_from(n).ok())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "nlattr too large"))?;
    buf.extend_from_slice(&len.to_ne_bytes());
    buf.extend_from_slice(&ty.to_ne_bytes());
    buf.extend_from_slice(data);
    pad4(buf);
    Ok(())
}

fn push_nla_str(buf: &mut Vec<u8>, ty: u16, text: &str) -> io::Result<()> {
    let len = 5_usize
        .checked_add(text.len())
        .and_then(|n| u16::try_from(n).ok())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "nlattr string too large"))?;
    buf.extend_from_slice(&len.to_ne_bytes());
    buf.extend_from_slice(&ty.to_ne_bytes());
    buf.extend_from_slice(text.as_bytes());
    buf.push(0);
    pad4(buf);
    Ok(())
}

fn push_nla_nested<F>(buf: &mut Vec<u8>, ty: u16, body: F) -> io::Result<()>
where
    F: FnOnce(&mut Vec<u8>) -> io::Result<()>,
{
    let start = buf.len();
    buf.extend_from_slice(&0_u16.to_ne_bytes());
    buf.extend_from_slice(&(ty | NLA_F_NESTED).to_ne_bytes());
    body(buf)?;
    let len = buf
        .len()
        .checked_sub(start)
        .and_then(|n| u16::try_from(n).ok())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "nested nlattr too large"))?;
    if let Some(slot) = buf.get_mut(start..start.saturating_add(2)) {
        slot.copy_from_slice(&len.to_ne_bytes());
    }
    pad4(buf);
    Ok(())
}

fn push_nlmsg<F>(
    buf: &mut Vec<u8>,
    ty: u16,
    flags: u16,
    seq: u32,
    family: u8,
    res_id: u16,
    body: F,
) -> io::Result<()>
where
    F: FnOnce(&mut Vec<u8>) -> io::Result<()>,
{
    let start = buf.len();
    buf.extend_from_slice(&0_u32.to_ne_bytes());
    buf.extend_from_slice(&ty.to_ne_bytes());
    buf.extend_from_slice(&flags.to_ne_bytes());
    buf.extend_from_slice(&seq.to_ne_bytes());
    buf.extend_from_slice(&0_u32.to_ne_bytes());
    // struct nfgenmsg { u8 nfgen_family, u8 version, __be16 res_id }
    buf.push(family);
    buf.push(NFNETLINK_V0);
    buf.extend_from_slice(&res_id.to_be_bytes());
    body(buf)?;
    let len = buf
        .len()
        .checked_sub(start)
        .and_then(|n| u32::try_from(n).ok())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "nlmsg too large"))?;
    if let Some(slot) = buf.get_mut(start..start.saturating_add(4)) {
        slot.copy_from_slice(&len.to_ne_bytes());
    }
    pad4(buf);
    Ok(())
}

fn next_seq(seq: u32) -> io::Result<u32> {
    seq.checked_add(1)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "batch too large"))
}

// Linux queues individual command ACKs even when another command in the
// transaction fails. Ask for one on BATCH_END, sent only after commit.
fn finish_batch(mut batch: Vec<u8>, seq: u32) -> io::Result<(Vec<u8>, u32)> {
    let ack_seq = next_seq(seq)?;
    push_nlmsg(
        &mut batch,
        NFNL_MSG_BATCH_END,
        NLM_F_REQUEST | NLM_F_ACK,
        ack_seq,
        0,
        NFNL_SUBSYS_NFTABLES,
        |_| Ok(()),
    )?;
    Ok((batch, ack_seq))
}

fn encode_add_chunks(
    batch: &mut Vec<u8>,
    table: &str,
    set: &str,
    elements: &[Element<'_>],
    seq: &mut u32,
) -> io::Result<()> {
    for chunk in elements.chunks(MAX_ELEMS_PER_MSG) {
        *seq = next_seq(*seq)?;
        push_nlmsg(
            batch,
            NFT_MSG_NEWSETELEM,
            NLM_F_REQUEST | NLM_F_CREATE,
            *seq,
            NFPROTO_INET,
            0,
            |b| {
                push_nla_str(b, NFTA_SET_ELEM_LIST_TABLE, table)?;
                push_nla_str(b, NFTA_SET_ELEM_LIST_SET, set)?;
                push_nla_nested(b, NFTA_SET_ELEM_LIST_ELEMENTS, |list| {
                    for elem in chunk {
                        push_nla_nested(list, NFTA_LIST_ELEM, |item| {
                            if let Some(ms) = elem.timeout_ms {
                                push_nla(item, NFTA_SET_ELEM_TIMEOUT, &ms.to_be_bytes())?;
                            }
                            push_nla_nested(item, NFTA_SET_ELEM_KEY, |k| {
                                push_nla(k, NFTA_DATA_VALUE, elem.key)
                            })
                        })?;
                    }
                    Ok(())
                })
            },
        )?;
    }
    Ok(())
}

fn encode_destroy_chunks(
    batch: &mut Vec<u8>,
    table: &str,
    set: &str,
    keys: &[&[u8]],
    seq: &mut u32,
) -> io::Result<()> {
    for chunk in keys.chunks(MAX_ELEMS_PER_MSG) {
        *seq = next_seq(*seq)?;
        push_nlmsg(
            batch,
            NFT_MSG_DESTROYSETELEM,
            NLM_F_REQUEST,
            *seq,
            NFPROTO_INET,
            0,
            |b| {
                push_nla_str(b, NFTA_SET_ELEM_LIST_TABLE, table)?;
                push_nla_str(b, NFTA_SET_ELEM_LIST_SET, set)?;
                push_nla_nested(b, NFTA_SET_ELEM_LIST_ELEMENTS, |list| {
                    for key in chunk {
                        push_nla_nested(list, NFTA_LIST_ELEM, |item| {
                            push_nla_nested(item, NFTA_SET_ELEM_KEY, |k| {
                                push_nla(k, NFTA_DATA_VALUE, key)
                            })
                        })?;
                    }
                    Ok(())
                })
            },
        )?;
    }
    Ok(())
}

/// Encodes one atomic `nf_tables` batch that flushes and repopulates every
/// set in `updates` inside `table` (`NFPROTO_INET`).
///
/// Returns `(batch_bytes, ack_seq)` where `ack_seq` is the sequence number of
/// the batch end. Only a committed batch gets a success ACK.
///
/// # Errors
/// Invalid table/set names, empty `updates`, empty/overlong element keys, or a
/// `Some(0)` timeout.
pub fn replace_batch(table: &str, updates: &[SetUpdate<'_>]) -> io::Result<(Vec<u8>, u32)> {
    validate_name(table, "table")?;
    if updates.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "no nftables sets to update",
        ));
    }
    let mut approx_bytes = 64_usize;
    for update in updates {
        validate_name(update.set, "set")?;
        for elem in update.elements {
            validate_element(elem)?;
            approx_bytes = approx_bytes.saturating_add(32_usize.saturating_add(elem.key.len()));
        }
        let msgs = 1_usize.saturating_add(update.elements.len().div_ceil(MAX_ELEMS_PER_MSG));
        approx_bytes = approx_bytes.saturating_add(64_usize.saturating_mul(msgs));
    }
    let mut batch = Vec::with_capacity(approx_bytes);
    let mut seq = 0_u32;
    push_nlmsg(
        &mut batch,
        NFNL_MSG_BATCH_BEGIN,
        NLM_F_REQUEST,
        seq,
        0,
        NFNL_SUBSYS_NFTABLES,
        |_| Ok(()),
    )?;
    for update in updates {
        seq = next_seq(seq)?;
        push_nlmsg(
            &mut batch,
            NFT_MSG_DELSETELEM,
            NLM_F_REQUEST,
            seq,
            NFPROTO_INET,
            0,
            |b| {
                push_nla_str(b, NFTA_SET_ELEM_LIST_TABLE, table)?;
                push_nla_str(b, NFTA_SET_ELEM_LIST_SET, update.set)
            },
        )?;
        encode_add_chunks(&mut batch, table, update.set, update.elements, &mut seq)?;
    }
    finish_batch(batch, seq)
}

/// Encodes one atomic `nf_tables` batch that destroys specific keys and inserts
/// replacement elements across `deltas` inside `table` (`NFPROTO_INET`).
///
/// Returns `Ok(None)` when every delta has empty `destroy` and empty `add`.
///
/// # Errors
/// Invalid table/set names, empty/overlong keys, or a `Some(0)` timeout.
pub fn update_batch(table: &str, deltas: &[SetDelta<'_>]) -> io::Result<Option<(Vec<u8>, u32)>> {
    validate_name(table, "table")?;
    let mut approx_bytes = 64_usize;
    for delta in deltas {
        validate_name(delta.set, "set")?;
        for key in delta.destroy {
            validate_key(key)?;
            approx_bytes = approx_bytes.saturating_add(20_usize.saturating_add(key.len()));
        }
        for elem in delta.add {
            validate_element(elem)?;
            approx_bytes = approx_bytes.saturating_add(32_usize.saturating_add(elem.key.len()));
        }
        let msgs = delta
            .destroy
            .len()
            .div_ceil(MAX_ELEMS_PER_MSG)
            .saturating_add(delta.add.len().div_ceil(MAX_ELEMS_PER_MSG));
        approx_bytes = approx_bytes.saturating_add(64_usize.saturating_mul(msgs));
    }
    if deltas
        .iter()
        .all(|d| d.destroy.is_empty() && d.add.is_empty())
    {
        return Ok(None);
    }
    let mut batch = Vec::with_capacity(approx_bytes);
    let mut seq = 0_u32;
    push_nlmsg(
        &mut batch,
        NFNL_MSG_BATCH_BEGIN,
        NLM_F_REQUEST,
        seq,
        0,
        NFNL_SUBSYS_NFTABLES,
        |_| Ok(()),
    )?;
    for delta in deltas {
        encode_destroy_chunks(&mut batch, table, delta.set, delta.destroy, &mut seq)?;
        encode_add_chunks(&mut batch, table, delta.set, delta.add, &mut seq)?;
    }
    finish_batch(batch, seq).map(Some)
}

/// Parses `NLMSG_ERROR` responses from one `recv()` buffer.
///
/// Even when an `NLMSG_ERROR` payload was truncated at the socket buffer limit,
/// the first 20 bytes carry the header and the kernel's `error` code, so an
/// error is still extracted without panicking.
pub fn parse_reply(buf: &[u8], ack_seq: u32) -> Reply {
    let mut out = Reply::default();
    let mut at = 0_usize;
    while let Some(len) = u32_at(buf, at).and_then(|l| usize::try_from(l).ok()) {
        if len < NLMSG_HDRLEN {
            break;
        }
        let Some(ty) = u16_at(buf, at.saturating_add(4)) else {
            break;
        };
        let Some(seq) = u32_at(buf, at.saturating_add(8)) else {
            break;
        };
        if ty == NLMSG_ERROR
            && len >= NLMSG_HDRLEN + 4
            && let Some(raw_err) = u32_at(buf, at.saturating_add(NLMSG_HDRLEN))
        {
            let code = i32::from_ne_bytes(raw_err.to_ne_bytes());
            if code != 0 {
                return Reply {
                    acked: false,
                    error: Some(code),
                };
            }
            // A success must contain the full nlmsgerr, including the
            // original BATCH_END header. Never accept a truncated success.
            let original = at.saturating_add(NLMSG_HDRLEN + 4);
            if seq == ack_seq
                && len >= 2 * NLMSG_HDRLEN + 4
                && len <= buf.len().saturating_sub(at)
                && u16_at(buf, original.saturating_add(4)) == Some(NFNL_MSG_BATCH_END)
                && u32_at(buf, original.saturating_add(8)) == Some(seq)
            {
                out.acked = true;
            }
        }
        let Some(end) = at.checked_add(len) else {
            break;
        };
        if end > buf.len() {
            break;
        }
        match align4(len).and_then(|aligned| at.checked_add(aligned)) {
            Some(next) => at = next,
            None => break,
        }
    }
    out
}

/// Sends an encoded `nf_tables` batch to the kernel and waits for its ACK or
/// error reply.
///
/// # Errors
/// Not Linux, socket setup/send/receive failure, timeout, or the kernel's
/// `nf_tables` error (`ENOENT` if the table or set is gone, `ENOSPC`, etc.).
pub fn send_batch(batch: &[u8], ack_seq: u32) -> io::Result<()> {
    imp::send_batch(batch, ack_seq)
}

/// Atomically flushes and repopulates every set in `updates` inside `table`,
/// returning the encoded netlink batch length in bytes.
///
/// # Errors
/// Invalid input, not Linux, or the kernel's error.
pub fn replace_sets(table: &str, updates: &[SetUpdate<'_>]) -> io::Result<usize> {
    let (batch, ack_seq) = replace_batch(table, updates)?;
    send_batch(&batch, ack_seq)?;
    Ok(batch.len())
}

/// Atomically applies incremental destroy/add deltas inside `table`, returning
/// the encoded netlink batch length in bytes (or `0` for an empty no-op).
///
/// # Errors
/// Invalid input, not Linux, or the kernel's error.
pub fn update_sets(table: &str, deltas: &[SetDelta<'_>]) -> io::Result<usize> {
    let Some((batch, ack_seq)) = update_batch(table, deltas)? else {
        return Ok(0);
    };
    send_batch(&batch, ack_seq)?;
    Ok(batch.len())
}

#[cfg(target_os = "linux")]
mod imp {
    use std::io;
    use std::time::Duration;

    use rustix::net::{
        AddressFamily, RecvFlags, SendFlags, SocketFlags, SocketType, bind, netlink, recvfrom,
        sendto, socket_with, sockopt,
    };

    const TIMEOUT: Duration = Duration::from_secs(4);
    const MIN_SNDBUF: usize = 256 * 1024;
    const RECV_BUF: usize = 32 * 1024;

    pub(super) fn send_batch(batch: &[u8], ack_seq: u32) -> io::Result<()> {
        let fd = socket_with(
            AddressFamily::NETLINK,
            SocketType::RAW,
            SocketFlags::CLOEXEC,
            Some(netlink::NETFILTER),
        )?;
        bind(&fd, &netlink::SocketAddrNetlink::new(0, 0))?;
        sockopt::set_socket_timeout(&fd, sockopt::Timeout::Recv, Some(TIMEOUT))?;
        sockopt::set_socket_timeout(&fd, sockopt::Timeout::Send, Some(TIMEOUT))?;
        let want_sndbuf = batch.len().saturating_mul(2).max(MIN_SNDBUF);
        sockopt::set_socket_send_buffer_size(&fd, want_sndbuf).unwrap_or(());

        let kernel = netlink::SocketAddrNetlink::new(0, 0);
        loop {
            match sendto(&fd, batch, SendFlags::empty(), &kernel) {
                Ok(n) if n == batch.len() => break,
                Ok(_) => {
                    return Err(io::Error::new(
                        io::ErrorKind::WriteZero,
                        "short netlink send",
                    ));
                }
                Err(rustix::io::Errno::INTR) => {}
                Err(e) => return Err(e.into()),
            }
        }

        let mut buf = vec![0_u8; RECV_BUF];
        loop {
            let (n, full, from) = match recvfrom(&fd, &mut buf, RecvFlags::TRUNC) {
                Ok(v) => v,
                Err(rustix::io::Errno::INTR) => continue,
                Err(e) => return Err(e.into()),
            };
            if from.and_then(|addr| netlink::SocketAddrNetlink::try_from(addr).ok()) != Some(kernel)
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "unexpected netlink sender",
                ));
            }
            if n == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "empty netlink reply",
                ));
            }
            let reply = super::parse_reply(buf.get(..n).unwrap_or_default(), ack_seq);
            if let Some(code) = reply.error {
                return Err(io::Error::from_raw_os_error(code.saturating_neg()));
            }
            if reply.acked && full == n {
                return Ok(());
            }
            // Each transaction has its own unsubscribed socket. It can
            // only receive a commit ACK or a kernel error.
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid netlink batch reply",
            ));
        }
    }
}

#[cfg(not(target_os = "linux"))]
mod imp {
    use std::io;

    pub(super) fn send_batch(_: &[u8], _: u32) -> io::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "netlink is Linux's",
        ))
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    clippy::shadow_unrelated,
    reason = "tests"
)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn nl_messages(buf: &[u8]) -> Vec<(u16, u16, u32, &[u8])> {
        let mut out = Vec::new();
        let mut at = 0;
        while at + NLMSG_HDRLEN <= buf.len() {
            let len = u32_at(buf, at).unwrap() as usize;
            let ty = u16_at(buf, at + 4).unwrap();
            let flags = u16_at(buf, at + 6).unwrap();
            let seq = u32_at(buf, at + 8).unwrap();
            out.push((ty, flags, seq, &buf[at + NLMSG_HDRLEN..at + len]));
            at += align4(len).unwrap();
        }
        assert_eq!(at, buf.len());
        out
    }

    #[test]
    fn encodes_empty_and_populated_sets_in_one_batch() {
        let key4 = [
            192, 168, 1, 50, 1, 2, 3, 4, 6, 0, 0, 0, 0xd4, 0x31, 0, 0, 0x01, 0xbb, 0, 0,
        ];
        let elems = [Element {
            key: &key4,
            timeout_ms: Some(10_000),
        }];
        let (batch, ack_seq) = replace_batch(
            "mf_priorities",
            &[
                SetUpdate {
                    set: "bulk4",
                    elements: &elems,
                },
                SetUpdate {
                    set: "bulk6",
                    elements: &[],
                },
            ],
        )
        .unwrap();

        assert_eq!(ack_seq, 4);
        let msgs = nl_messages(&batch);
        assert_eq!(msgs.len(), 5);
        assert_eq!(
            (msgs[0].0, msgs[0].1, msgs[0].2),
            (NFNL_MSG_BATCH_BEGIN, NLM_F_REQUEST, 0)
        );
        assert_eq!(msgs[0].3, &[0, 0, 0, 10]);
        assert_eq!(
            (msgs[1].0, msgs[1].1, msgs[1].2),
            (NFT_MSG_DELSETELEM, NLM_F_REQUEST, 1)
        );
        assert_eq!(
            (msgs[2].0, msgs[2].1, msgs[2].2),
            (NFT_MSG_NEWSETELEM, NLM_F_REQUEST | NLM_F_CREATE, 2)
        );
        // Only the batch end carries NLM_F_ACK.
        assert_eq!(
            (msgs[3].0, msgs[3].1, msgs[3].2),
            (NFT_MSG_DELSETELEM, NLM_F_REQUEST, 3)
        );
        assert_eq!(
            (msgs[4].0, msgs[4].1, msgs[4].2),
            (NFNL_MSG_BATCH_END, NLM_F_REQUEST | NLM_F_ACK, 4)
        );
        assert!(msgs[2].3.windows(8).any(|w| w == 10_000_u64.to_be_bytes()));
        assert!(msgs[2].3.windows(key4.len()).any(|w| w == key4));
    }

    #[test]
    fn encodes_incremental_destroy_and_permanent_or_timed_elements() {
        let mac1 = [0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0x01];
        let mac2 = [0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0x02];
        let destroy = [mac1.as_slice(), mac2.as_slice()];
        let add = [
            Element {
                key: &mac1,
                timeout_ms: None,
            },
            Element {
                key: &mac2,
                timeout_ms: Some(3_600_000),
            },
        ];
        let (batch, ack_seq) = update_batch(
            "fw4",
            &[
                SetDelta {
                    set: "devctl_paused",
                    destroy: &destroy,
                    add: &add,
                },
                SetDelta {
                    set: "devctl_extra",
                    destroy: &destroy,
                    add: &[],
                },
            ],
        )
        .unwrap()
        .unwrap();

        assert_eq!(ack_seq, 4);
        let msgs = nl_messages(&batch);
        assert_eq!(msgs.len(), 5);
        assert_eq!(
            (msgs[1].0, msgs[1].1, msgs[1].2),
            (NFT_MSG_DESTROYSETELEM, NLM_F_REQUEST, 1)
        );
        assert_eq!(
            (msgs[2].0, msgs[2].1, msgs[2].2),
            (NFT_MSG_NEWSETELEM, NLM_F_REQUEST | NLM_F_CREATE, 2)
        );
        assert_eq!(
            (msgs[3].0, msgs[3].1, msgs[3].2),
            (NFT_MSG_DESTROYSETELEM, NLM_F_REQUEST, 3)
        );
        assert!(
            msgs[2]
                .3
                .windows(8)
                .any(|w| w == 3_600_000_u64.to_be_bytes())
        );
        assert!(msgs[2].3.windows(6).any(|w| w == mac1));
        assert!(msgs[2].3.windows(6).any(|w| w == mac2));

        // Empty deltas are a no-op.
        assert_eq!(
            update_batch(
                "fw4",
                &[SetDelta {
                    set: "devctl_paused",
                    destroy: &[],
                    add: &[],
                }]
            )
            .unwrap(),
            None
        );
    }

    #[test]
    fn chunks_large_element_lists_under_nlattr_limit() {
        let key6 = [0x42_u8; 44];
        let elems: Vec<_> = (0..1024)
            .map(|i| Element {
                key: &key6,
                timeout_ms: Some(1000 + i),
            })
            .collect();
        let (batch, ack_seq) = replace_batch(
            "mf_priorities",
            &[SetUpdate {
                set: "bulk6",
                elements: &elems,
            }],
        )
        .unwrap();
        let msgs = nl_messages(&batch);
        assert_eq!(msgs.len(), 11);
        assert_eq!(ack_seq, 10);
        for &(_, flags, seq, body) in &msgs[1..] {
            assert!(body.len() < 16 * 1024, "message too large: {}", body.len());
            assert_eq!(flags & NLM_F_ACK != 0, seq == ack_seq);
        }
    }

    #[test]
    fn rejects_invalid_inputs() {
        let key = [1_u8; 20];
        assert!(
            replace_batch(
                "",
                &[SetUpdate {
                    set: "bulk4",
                    elements: &[]
                }]
            )
            .is_err()
        );
        assert!(
            replace_batch(
                "a\0b",
                &[SetUpdate {
                    set: "bulk4",
                    elements: &[]
                }]
            )
            .is_err()
        );
        assert!(replace_batch("mf_priorities", &[]).is_err());
        assert!(
            replace_batch(
                "mf_priorities",
                &[SetUpdate {
                    set: "",
                    elements: &[]
                }]
            )
            .is_err()
        );
        assert!(
            replace_batch(
                "mf_priorities",
                &[SetUpdate {
                    set: "bulk4",
                    elements: &[Element {
                        key: &[],
                        timeout_ms: Some(1000)
                    }]
                }]
            )
            .is_err()
        );
        assert!(
            replace_batch(
                "mf_priorities",
                &[SetUpdate {
                    set: "bulk4",
                    elements: &[Element {
                        key: &key,
                        timeout_ms: Some(0)
                    }]
                }]
            )
            .is_err()
        );
        assert!(
            update_batch(
                "fw4",
                &[SetDelta {
                    set: "devctl_paused",
                    destroy: &[&[]],
                    add: &[],
                }]
            )
            .is_err()
        );
    }

    #[test]
    fn fake_nft_records_and_scripts_answers() {
        let fake = FakeNft::new()
            .answer(Ok(()))
            .answer(Err(io::Error::from_raw_os_error(22)));
        assert!(fake.send_batch(&[1, 2, 3], 1).is_ok());
        assert_eq!(
            fake.send_batch(&[4, 5], 2).unwrap_err().raw_os_error(),
            Some(22)
        );
        assert!(fake.send_batch(&[6], 3).is_ok());
        assert_eq!(fake.seen().len(), 3);
    }

    #[test]
    fn parses_acks_errors_and_truncated_errors() {
        let make_err = |seq: u32, code: i32, claimed_len: u32| {
            let mut m = Vec::new();
            m.extend_from_slice(&claimed_len.to_ne_bytes());
            m.extend_from_slice(&NLMSG_ERROR.to_ne_bytes());
            m.extend_from_slice(&0_u16.to_ne_bytes());
            m.extend_from_slice(&seq.to_ne_bytes());
            m.extend_from_slice(&0_u32.to_ne_bytes());
            m.extend_from_slice(&code.to_ne_bytes());
            m.extend_from_slice(&20_u32.to_ne_bytes());
            m.extend_from_slice(&NFNL_MSG_BATCH_END.to_ne_bytes());
            m.extend_from_slice(&NLM_F_REQUEST.to_ne_bytes());
            m.extend_from_slice(&seq.to_ne_bytes());
            m.extend_from_slice(&0_u32.to_ne_bytes());
            m
        };

        let ack_other = make_err(1, 0, 36);
        assert_eq!(parse_reply(&ack_other, 3), Reply::default());

        let ack_target = make_err(3, 0, 36);
        assert_eq!(
            parse_reply(&ack_target, 3),
            Reply {
                acked: true,
                error: None
            }
        );

        let enoent = make_err(1, -2, 36);
        assert_eq!(
            parse_reply(&enoent, 3),
            Reply {
                acked: false,
                error: Some(-2)
            }
        );

        for n in 0..ack_target.len() {
            assert_eq!(parse_reply(&ack_target[..n], 3), Reply::default());
        }
        for n in [16, 19, 20, 35, 37, u32::MAX] {
            assert!(!parse_reply(&make_err(3, 0, n), 3).acked);
        }
        let mut wrong = ack_target.clone();
        wrong[24..26].copy_from_slice(&NFT_MSG_NEWSETELEM.to_ne_bytes());
        assert!(!parse_reply(&wrong, 3).acked);
        wrong.clone_from(&ack_target);
        wrong[28..32].copy_from_slice(&2_u32.to_ne_bytes());
        assert!(!parse_reply(&wrong, 3).acked);
        for pair in [[&ack_target[..], &enoent], [&enoent, &ack_target[..]]] {
            assert_eq!(
                parse_reply(&pair.concat(), 3),
                Reply {
                    acked: false,
                    error: Some(-2)
                }
            );
        }

        let truncated_err = make_err(2, -28, 40_000);
        assert_eq!(
            parse_reply(&truncated_err, 3),
            Reply {
                acked: false,
                error: Some(-28)
            }
        );
    }

    proptest! {
        #[test]
        fn arbitrary_reply_bytes_never_panic_or_contradict(
            bytes in prop::collection::vec(any::<u8>(), 0..512),
            ack_seq in any::<u32>(),
        ) {
            let reply = parse_reply(&bytes, ack_seq);
            prop_assert!(!(reply.acked && reply.error.is_some()));
            if reply.acked {
                prop_assert!(bytes.len() >= 2 * NLMSG_HDRLEN + 4);
            }
        }

        #[test]
        fn arbitrary_batch_inputs_frame_cleanly(
            table in "\\PC{0,32}",
            set in "\\PC{0,32}",
            keys in prop::collection::vec(prop::collection::vec(any::<u8>(), 0..48), 0..10),
            timeouts in prop::collection::vec(prop_oneof![Just(None), Just(Some(0_u64)), (1_u64..100_000).prop_map(Some)], 0..10),
        ) {
            let elems: Vec<Element<'_>> = keys
                .iter()
                .enumerate()
                .map(|(i, k)| Element {
                    key: k,
                    timeout_ms: timeouts.get(i).copied().flatten(),
                })
                .collect();
            let destroy: Vec<&[u8]> = keys.iter().map(Vec::as_slice).collect();
            if let Ok((batch, ack_seq)) = replace_batch(&table, &[SetUpdate { set: &set, elements: &elems }]) {
                let msgs = nl_messages(&batch);
                prop_assert!(msgs.len() >= 3);
                prop_assert_eq!(msgs[0].0, NFNL_MSG_BATCH_BEGIN);
                prop_assert_eq!(msgs[0].2, 0);
                let last = msgs.last().unwrap();
                prop_assert_eq!((last.0, last.1, last.2), (NFNL_MSG_BATCH_END, NLM_F_REQUEST | NLM_F_ACK, ack_seq));
                for &(_, flags, _, _) in &msgs[..msgs.len() - 1] {
                    prop_assert_eq!(flags & NLM_F_ACK, 0);
                }
            }
            if let Ok(Some((batch, ack_seq))) = update_batch(&table, &[SetDelta { set: &set, destroy: &destroy, add: &elems }]) {
                let msgs = nl_messages(&batch);
                prop_assert!(msgs.len() >= 3);
                prop_assert_eq!(msgs[0].0, NFNL_MSG_BATCH_BEGIN);
                let last = msgs.last().unwrap();
                prop_assert_eq!((last.0, last.1, last.2), (NFNL_MSG_BATCH_END, NLM_F_REQUEST | NLM_F_ACK, ack_seq));
                for &(_, flags, _, _) in &msgs[..msgs.len() - 1] {
                    prop_assert_eq!(flags & NLM_F_ACK, 0);
                }
            }
        }
    }
}
