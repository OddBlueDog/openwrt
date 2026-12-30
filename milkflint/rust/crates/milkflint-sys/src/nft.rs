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
use std::os::fd::OwnedFd;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use milkflint_core::lock;

use crate::netlink::socket::{self, Protocol, Socket};
use crate::netlink::wire::{
    F_ACK, F_REQUEST, NLMSG_ERROR, attribute, message, messages, u16_of, u32_of,
};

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

/// How long a commit may take.
const TIMEOUT: Duration = Duration::from_secs(4);
/// The least room asked for a batch on its way to the kernel.
const MIN_SEND_BUFFER: usize = 256 * 1024;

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
    /// Batch end sequence number carrying `F_ACK`.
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

/// `nfgenmsg`: the family, the version and a number (big-endian).
const fn header(family: u8, number: u16) -> [u8; 4] {
    let [high, low] = number.to_be_bytes();
    [family, NFNETLINK_V0, high, low]
}

/// A transaction's messages, numbered from its beginning's 0.
#[derive(Debug)]
struct Batch<'a> {
    table: &'a str,
    bytes: Vec<u8>,
    seq: u32,
}

impl<'a> Batch<'a> {
    fn begin(table: &'a str) -> Self {
        let begin = header(0, NFNL_SUBSYS_NFTABLES);
        Self {
            table,
            bytes: message(NFNL_MSG_BATCH_BEGIN, F_REQUEST, 0, &begin),
            seq: 0,
        }
    }

    fn push(&mut self, kind: u16, flags: u16, body: &[u8]) {
        self.seq = self.seq.wrapping_add(1);
        self.bytes
            .extend(message(kind, F_REQUEST | flags, self.seq, body));
    }

    /// A message about `set`, and these of its elements ([`element`]).
    fn about(&mut self, kind: u16, flags: u16, set: &str, elements: &[u8]) {
        let mut body = header(NFPROTO_INET, 0).to_vec();
        let name = |s: &str| [s.as_bytes(), &[0]].concat();
        attribute(&mut body, NFTA_SET_ELEM_LIST_TABLE, &name(self.table));
        attribute(&mut body, NFTA_SET_ELEM_LIST_SET, &name(set));
        if !elements.is_empty() {
            let list = NFTA_SET_ELEM_LIST_ELEMENTS | NLA_F_NESTED;
            attribute(&mut body, list, elements);
        }
        self.push(kind, flags, &body);
    }

    fn add(&mut self, set: &str, elements: &[Element<'_>]) {
        for chunk in elements.chunks(MAX_ELEMS_PER_MSG) {
            let list: Vec<u8> = chunk.iter().flat_map(element).collect();
            self.about(NFT_MSG_NEWSETELEM, NLM_F_CREATE, set, &list);
        }
    }

    fn destroy(&mut self, set: &str, keys: &[&[u8]]) {
        for chunk in keys.chunks(MAX_ELEMS_PER_MSG) {
            let timeout_ms = None;
            let list = chunk.iter().map(|key| Element { key, timeout_ms });
            let list: Vec<u8> = list.flat_map(|e| element(&e)).collect();
            self.about(NFT_MSG_DESTROYSETELEM, 0, set, &list);
        }
    }

    /// The transaction, and its end's number. Linux acknowledges single
    /// commands even when another in the transaction fails, so only its end
    /// asks for it, which is sent after the commit.
    fn end(mut self) -> (Vec<u8>, u32) {
        let end = header(0, NFNL_SUBSYS_NFTABLES);
        self.push(NFNL_MSG_BATCH_END, F_ACK, &end);
        (self.bytes, self.seq)
    }
}

/// One of a list of elements.
fn element(e: &Element<'_>) -> Vec<u8> {
    let (mut key, mut item, mut list) = (Vec::new(), Vec::new(), Vec::new());
    attribute(&mut key, NFTA_DATA_VALUE, e.key);
    if let Some(ms) = e.timeout_ms {
        attribute(&mut item, NFTA_SET_ELEM_TIMEOUT, &ms.to_be_bytes());
    }
    attribute(&mut item, NFTA_SET_ELEM_KEY | NLA_F_NESTED, &key);
    attribute(&mut list, NFTA_LIST_ELEM | NLA_F_NESTED, &item);
    list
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
    let mut batch = Batch::begin(table);
    for update in updates {
        validate_name(update.set, "set")?;
        update.elements.iter().try_for_each(validate_element)?;
        batch.about(NFT_MSG_DELSETELEM, 0, update.set, &[]);
        batch.add(update.set, update.elements);
    }
    Ok(batch.end())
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
    let mut batch = Batch::begin(table);
    for delta in deltas {
        validate_name(delta.set, "set")?;
        delta.destroy.iter().try_for_each(|key| validate_key(key))?;
        delta.add.iter().try_for_each(validate_element)?;
        batch.destroy(delta.set, delta.destroy);
        batch.add(delta.set, delta.add);
    }
    Ok((batch.seq > 0).then(|| batch.end()))
}

/// Whether a datagram of the kernel's acknowledges the end `ack_seq` of a
/// batch: a success must hold the header it is about, the end's.
///
/// # Errors
/// The kernel's, for any message.
pub fn acknowledged(datagram: &[u8], ack_seq: u32) -> io::Result<bool> {
    let mut acked = false;
    for m in messages(datagram).filter(|m| m.kind == NLMSG_ERROR) {
        m.verdict().map_err(io::Error::from_raw_os_error)?;
        // nlmsgerr: the code, then that message's length, type, flags, number
        let kind = m.body.get(8..).and_then(u16_of);
        let seq = m.body.get(12..).and_then(u32_of);
        acked |= (m.seq, seq, kind) == (ack_seq, Some(ack_seq), Some(NFNL_MSG_BATCH_END));
    }
    Ok(acked)
}

/// Sends an encoded `nf_tables` batch to the kernel and waits for its ACK or
/// error reply.
///
/// # Errors
/// Not Linux, socket setup/send/receive failure, timeout, or the kernel's
/// `nf_tables` error (`ENOENT` if the table or set is gone, `ENOSPC`, etc.).
pub fn send_batch(batch: &[u8], ack_seq: u32) -> io::Result<()> {
    send_over(socket::open(Protocol::Netfilter, 0)?, batch, ack_seq)
}

fn send_over(fd: OwnedFd, batch: &[u8], ack_seq: u32) -> io::Result<()> {
    let room = batch.len().saturating_mul(2).max(MIN_SEND_BUFFER);
    rustix::net::sockopt::set_socket_send_buffer_size(&fd, room).unwrap_or(());
    let mut socket = Socket::new(fd)?;
    socket.wait_up_to(TIMEOUT)?;
    socket.send(batch)?;
    // the socket is this batch's alone: the kernel sends it the end's
    // acknowledgement or an error, nothing else
    if acknowledged(socket.recv()?, ack_seq)? {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid netlink batch reply",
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
    use crate::netlink::wire::HEADER;
    use proptest::prelude::*;

    /// Each message's type, flags, number and body.
    fn nl_messages(buf: &[u8]) -> Vec<(u16, u16, u32, &[u8])> {
        let mut at = 0;
        let all: Vec<_> = messages(buf)
            .map(|m| {
                let flags = u16_of(&buf[at + 6..]).unwrap();
                at += HEADER + m.body.len();
                (m.kind, flags, m.seq, m.body)
            })
            .collect();
        assert_eq!(at, buf.len());
        all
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
            (NFNL_MSG_BATCH_BEGIN, F_REQUEST, 0)
        );
        assert_eq!(msgs[0].3, &[0, 0, 0, 10]);
        assert_eq!(
            (msgs[1].0, msgs[1].1, msgs[1].2),
            (NFT_MSG_DELSETELEM, F_REQUEST, 1)
        );
        assert_eq!(
            (msgs[2].0, msgs[2].1, msgs[2].2),
            (NFT_MSG_NEWSETELEM, F_REQUEST | NLM_F_CREATE, 2)
        );
        // Only the batch end carries F_ACK.
        assert_eq!(
            (msgs[3].0, msgs[3].1, msgs[3].2),
            (NFT_MSG_DELSETELEM, F_REQUEST, 3)
        );
        assert_eq!(
            (msgs[4].0, msgs[4].1, msgs[4].2),
            (NFNL_MSG_BATCH_END, F_REQUEST | F_ACK, 4)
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
            (NFT_MSG_DESTROYSETELEM, F_REQUEST, 1)
        );
        assert_eq!(
            (msgs[2].0, msgs[2].1, msgs[2].2),
            (NFT_MSG_NEWSETELEM, F_REQUEST | NLM_F_CREATE, 2)
        );
        assert_eq!(
            (msgs[3].0, msgs[3].1, msgs[3].2),
            (NFT_MSG_DESTROYSETELEM, F_REQUEST, 3)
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
            assert_eq!(flags & F_ACK != 0, seq == ack_seq);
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

    /// The kernel's answer to message `seq` (an end), with its `code`.
    fn answer(seq: u32, code: i32) -> Vec<u8> {
        let original = message(NFNL_MSG_BATCH_END, F_REQUEST, seq, &[0; 4]);
        let body = [&code.to_ne_bytes()[..], &original[..HEADER]].concat();
        message(NLMSG_ERROR, 0, seq, &body)
    }

    #[test]
    fn only_the_ends_acknowledgement_counts() {
        let done = answer(3, 0);
        let refused = answer(1, -2);
        assert!(acknowledged(&done, 3).unwrap());
        assert!(!acknowledged(&answer(1, 0), 3).unwrap());
        // an error counts wherever it is
        for datagram in [
            refused.clone(),
            [&done[..], &refused].concat(),
            [&refused[..], &done].concat(),
        ] {
            let e = acknowledged(&datagram, 3).unwrap_err();
            assert_eq!(e.kind(), io::ErrorKind::NotFound);
        }
        // a success cut short, or about another message
        for n in 0..done.len() {
            assert!(!acknowledged(&done[..n], 3).unwrap(), "{n}");
            let shorter = message(NLMSG_ERROR, 0, 3, done.get(HEADER..n).unwrap_or_default());
            assert!(n >= 32 || !acknowledged(&shorter, 3).unwrap(), "{n}");
        }
        for (at, other) in [(24, NFT_MSG_NEWSETELEM), (28, 2)] {
            let mut wrong = done.clone();
            wrong[at..at + 2].copy_from_slice(&other.to_ne_bytes());
            assert!(!acknowledged(&wrong, 3).unwrap());
        }
    }

    #[test]
    fn a_batch_sent_and_answered() {
        let send = |answer: &[u8]| {
            let (fd, kernel) = socket::pair().unwrap();
            let _ = kernel.send(answer).unwrap();
            let sent = send_over(fd, b"batch", 3);
            let mut got = [0; 8];
            assert_eq!(kernel.recv(&mut got).unwrap(), 5);
            sent.map_err(|e| e.kind())
        };
        assert_eq!(send(&answer(3, 0)), Ok(()));
        assert_eq!(send(&answer(3, -2)), Err(io::ErrorKind::NotFound));
        assert_eq!(send(&answer(2, 0)), Err(io::ErrorKind::InvalidData));
    }

    /// The container's kernel: an empty transaction is committed, and one
    /// about a table that isn't there refused.
    #[test]
    #[cfg(target_os = "linux")]
    fn the_running_kernel_answers() {
        let (batch, end) = Batch::begin("none").end();
        SystemNft.send_batch(&batch, end).unwrap();
        let updates = [SetUpdate {
            set: "none",
            elements: &[],
        }];
        let (batch, end) = replace_batch("none", &updates).unwrap();
        let refused = SystemNft.send_batch(&batch, end).unwrap_err();
        assert_eq!(refused.kind(), io::ErrorKind::NotFound);
    }

    proptest! {
        #[test]
        fn arbitrary_reply_bytes_never_panic(
            bytes in prop::collection::vec(any::<u8>(), 0..512),
            ack_seq in any::<u32>(),
        ) {
            if acknowledged(&bytes, ack_seq).unwrap_or(false) {
                prop_assert!(bytes.len() >= 2 * HEADER + 4);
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
                prop_assert_eq!((last.0, last.1, last.2), (NFNL_MSG_BATCH_END, F_REQUEST | F_ACK, ack_seq));
                for &(_, flags, _, _) in &msgs[..msgs.len() - 1] {
                    prop_assert_eq!(flags & F_ACK, 0);
                }
            }
            if let Ok(Some((batch, ack_seq))) = update_batch(&table, &[SetDelta { set: &set, destroy: &destroy, add: &elems }]) {
                let msgs = nl_messages(&batch);
                prop_assert!(msgs.len() >= 3);
                prop_assert_eq!(msgs[0].0, NFNL_MSG_BATCH_BEGIN);
                let last = msgs.last().unwrap();
                prop_assert_eq!((last.0, last.1, last.2), (NFNL_MSG_BATCH_END, F_REQUEST | F_ACK, ack_seq));
                for &(_, flags, _, _) in &msgs[..msgs.len() - 1] {
                    prop_assert_eq!(flags & F_ACK, 0);
                }
            }
        }
    }
}
