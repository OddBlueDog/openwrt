//! rtnetlink, as ucode's `rtnl` module asks it: the neighbour table
//! (`RTM_GETNEIGH` dump) and the interfaces' addresses (`RTM_GETADDR`), read
//! straight from the kernel, no program run.
//!
//! It follows the neighbour table's changes as they happen
//! ([`NeighbourEvents`]), and makes two of its own: a neighbour entry
//! deleted (`RTM_DELNEIGH`, as `ip neigh del` does) and a CAKE's speed set
//! ([`cake`]).
//!
//! The parser is plain code over bytes (and tested on any machine); opening
//! the socket is Linux's. Messages have host-endian headers (`wire`; `ndmsg`,
//! `ifaddrmsg`: `linux/neighbour.h`, `linux/if_addr.h`). The DNS handover
//! ([`dns`]) uses netfilter's connection tracking over the same transport.

pub mod cake;
pub mod dns;
pub(crate) mod socket;
pub(crate) mod wire;

use std::collections::HashMap;
use std::io;
use std::net::IpAddr;
use std::os::fd::OwnedFd;

use tokio::io::Interest;
use tokio::io::unix::AsyncFd;

use socket::{Protocol, Socket};
use wire::{
    F_ACK, F_DUMP, F_REQUEST, NLMSG_DONE, NLMSG_ERROR, attribute, attributes, i32_of, message,
    messages, u16_of, u32_of,
};

/// `AF_INET`.
pub const AF_INET: u8 = 2;
/// `AF_INET6`.
pub const AF_INET6: u8 = 10;

const RTM_NEWADDR: u16 = 20;
const RTM_GETADDR: u16 = 22;
const RTM_NEWNEIGH: u16 = 28;
const RTM_DELNEIGH: u16 = 29;
const RTM_GETNEIGH: u16 = 30;
const NDA_DST: u16 = 1;
const NDA_LLADDR: u16 = 2;
const NDA_CACHEINFO: u16 = 3;
const IFA_ADDRESS: u16 = 1;
const IFA_LOCAL: u16 = 2;
const NDMSG_LEN: usize = 12;
const IFADDRMSG_LEN: usize = 8;

/// A neighbour table entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Neighbor {
    /// `AF_INET` or `AF_INET6`.
    pub family: u8,
    /// The device's index.
    pub ifindex: i32,
    /// The kernel's state bits (`NUD_REACHABLE` is 2, `NUD_STALE` 4, ...).
    pub state: u16,
    /// Its address.
    pub dst: Option<IpAddr>,
    /// Its hardware address.
    pub lladdr: Option<Vec<u8>>,
    /// `NDA_CACHEINFO.ndm_confirmed` in centiseconds (clock ticks since last confirmation).
    pub confirmed: Option<u32>,
}

/// `NUD_NOARP`: a neighbour that needs no resolving (multicast, broadcast).
pub const NUD_NOARP: u16 = 0x40;
/// `NUD_PERMANENT`: a neighbour set by hand (`ip neigh add … permanent`).
pub const NUD_PERMANENT: u16 = 0x80;

impl Neighbor {
    /// Whether `ip neigh show` lists it: its default filter is every state
    /// but `NOARP` (`0xFF & ~NUD_NOARP`), so neither a `NOARP`-only entry
    /// nor one with no state.
    pub const fn listed_by_ip_neigh(&self) -> bool {
        self.state & 0xFF & !NUD_NOARP != 0
    }

    /// The hardware address as `aa:bb:…` (rtnl's `lladdr`).
    pub fn lladdr_text(&self) -> Option<String> {
        self.lladdr
            .as_deref()
            .map(milkflint_core::names::format_mac)
    }
}

/// An interface address (`ifaddrmsg` and its attributes).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Address {
    /// `AF_INET` or `AF_INET6`.
    pub family: u8,
    /// The prefix length.
    pub prefixlen: u8,
    /// The device's index.
    pub ifindex: u32,
    /// `IFA_ADDRESS`: the address, or a point-to-point link's peer.
    pub address: Option<Vec<u8>>,
    /// `IFA_LOCAL`: the router's own end (IPv4 always has it).
    pub local: Option<Vec<u8>>,
}

impl Address {
    /// The router's own end.
    pub fn own(&self) -> Option<IpAddr> {
        self.local
            .as_deref()
            .or(self.address.as_deref())
            .and_then(ip)
    }

    /// Whether `other` is in its network. Not a broadcast address (a /31
    /// or a /32 has none), nor one that only means something on its link
    /// (`fe80::`), as every link has that network.
    pub fn has_in_network(&self, other: IpAddr) -> bool {
        let prefix = u32::from(self.prefixlen);
        match (self.own(), other) {
            (Some(IpAddr::V4(own)), IpAddr::V4(other)) => {
                let (own, other) = (own.to_bits(), other.to_bits());
                (own ^ other).leading_zeros() >= prefix
                    && (prefix >= 31 || other.trailing_ones() < u32::BITS.saturating_sub(prefix))
            }
            (Some(IpAddr::V6(own)), IpAddr::V6(other)) => {
                (own.to_bits() ^ other.to_bits()).leading_zeros() >= prefix
                    && !other.is_unicast_link_local()
            }
            _ => false,
        }
    }
}

/// What the kernel's answer held.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Batch {
    /// The neighbours in it.
    neighbors: Vec<Neighbor>,
    /// The addresses in it.
    addresses: Vec<Address>,
    /// The root CAKEs in it.
    cakes: Vec<cake::Cake>,
    /// It's whole: the dump ended, or the request was acknowledged.
    done: bool,
}

impl Batch {
    /// Adds one datagram's messages.
    ///
    /// # Errors
    /// The kernel's.
    pub fn read(&mut self, datagram: &[u8]) -> io::Result<()> {
        for m in messages(datagram) {
            match m.kind {
                NLMSG_DONE | NLMSG_ERROR => {
                    self.done = true;
                    return m.verdict().map_err(io::Error::from_raw_os_error);
                }
                RTM_NEWNEIGH => self.neighbors.extend(neighbor(m.body)),
                RTM_NEWADDR => self.addresses.extend(address(m.body)),
                cake::RTM_NEWQDISC => self.cakes.extend(cake::parse(m.body)),
                _ => {}
            }
        }
        Ok(())
    }
}

/// An IPv4 or IPv6 address, by its length.
fn ip(data: &[u8]) -> Option<IpAddr> {
    let v4 = <[u8; 4]>::try_from(data).map(IpAddr::from);
    v4.or_else(|_| <[u8; 16]>::try_from(data).map(IpAddr::from))
        .ok()
}

fn neighbor(body: &[u8]) -> Option<Neighbor> {
    let (nd, attrs) = body.split_at_checked(NDMSG_LEN)?;
    let mut n = Neighbor {
        family: *nd.first()?,
        ifindex: i32_of(nd.get(4..)?)?,
        state: u16_of(nd.get(8..)?)?,
        dst: None,
        lladdr: None,
        confirmed: None,
    };
    for (kind, data) in attributes(attrs) {
        match kind {
            NDA_DST => n.dst = ip(data),
            NDA_LLADDR => n.lladdr = Some(data.to_vec()),
            // struct nda_cacheinfo { __u32 ndm_confirmed; ... }
            NDA_CACHEINFO => n.confirmed = u32_of(data),
            _ => {}
        }
    }
    Some(n)
}

/// Interface index -> device name, read from `/sys/class/net/*/ifindex`.
pub fn ifnames(root: &crate::Root) -> HashMap<i32, String> {
    let mut out = HashMap::new();
    for dev in root.list("/sys/class/net") {
        if let Some(idx) = root
            .read_line(format!("/sys/class/net/{dev}/ifindex"))
            .and_then(|s| s.parse::<i32>().ok())
        {
            drop(out.insert(idx, dev));
        }
    }
    out
}

fn address(body: &[u8]) -> Option<Address> {
    let (ifa, attrs) = body.split_at_checked(IFADDRMSG_LEN)?;
    let mut a = Address {
        family: *ifa.first()?,
        prefixlen: *ifa.get(1)?,
        ifindex: u32_of(ifa.get(4..)?)?,
        address: None,
        local: None,
    };
    for (kind, data) in attributes(attrs) {
        let ip = matches!(data.len(), 4 | 16).then(|| data.to_vec());
        match kind {
            IFA_ADDRESS => a.address = ip,
            IFA_LOCAL => a.local = ip,
            _ => {}
        }
    }
    Some(a)
}

/// A dump request: `kind` with its header (`len` bytes, the family first,
/// the rest zero).
fn dump_request(kind: u16, len: usize, family: u8, seq: u32) -> Vec<u8> {
    let mut body = vec![family];
    body.resize(len, 0);
    message(kind, F_REQUEST | F_DUMP, seq, &body)
}

/// The `RTM_GETNEIGH` dump request for `family` (an `ndmsg`: family, pad,
/// pad, ifindex, state, flags, type).
fn request(family: u8, seq: u32) -> Vec<u8> {
    dump_request(RTM_GETNEIGH, NDMSG_LEN, family, seq)
}

/// The `RTM_GETADDR` dump request for `family` (an `ifaddrmsg`).
fn address_request(family: u8, seq: u32) -> Vec<u8> {
    dump_request(RTM_GETADDR, IFADDRMSG_LEN, family, seq)
}

/// The `RTM_DELNEIGH` request for the entry of `dst` on device `ifindex`,
/// acknowledged (an `ndmsg` and its `NDA_DST`).
fn delete_request(ifindex: i32, dst: IpAddr, seq: u32) -> Vec<u8> {
    let (family, addr) = match dst {
        IpAddr::V4(a) => (AF_INET, a.octets().to_vec()),
        IpAddr::V6(a) => (AF_INET6, a.octets().to_vec()),
    };
    // ndmsg: family, 3 pad bytes, ifindex, state, flags, type
    let mut body = vec![family, 0, 0, 0];
    body.extend_from_slice(&ifindex.to_ne_bytes());
    body.extend_from_slice(&[0; 4]);
    attribute(&mut body, NDA_DST, &addr);
    message(RTM_DELNEIGH, F_REQUEST | F_ACK, seq, &body)
}

/// Sends `request` and reads the kernel's whole answer.
///
/// # Errors
/// No netlink socket (not Linux), or the kernel's error.
fn ask(request: &[u8]) -> io::Result<Batch> {
    ask_over(socket::open(Protocol::Route, 0)?, request)
}

fn ask_over(fd: OwnedFd, request: &[u8]) -> io::Result<Batch> {
    let mut socket = Socket::new(fd)?;
    socket.send(request)?;
    let mut all = Batch::default();
    while !all.done {
        all.read(socket.recv()?)?;
    }
    Ok(all)
}

/// `RTMGRP_NEIGH`: the multicast group of the neighbour table's changes.
const RTMGRP_NEIGH: u32 = 4;

/// What [`NeighbourEvents::next`] heard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Heard {
    /// These entries were added or changed.
    Changed(Vec<Neighbor>),
    /// More happened than the socket could hold: read the table again.
    Lost,
}

/// The kernel's neighbour table for `family`, in its order.
///
/// # Errors
/// No netlink socket (not Linux), or the kernel's error.
pub fn neighbors(family: u8) -> io::Result<Vec<Neighbor>> {
    ask(&request(family, 1)).map(|b| b.neighbors)
}

/// The kernel's neighbour table, IPv4's then IPv6's; of a family that can't
/// be read, nothing.
pub fn all_neighbors() -> Vec<Neighbor> {
    let mut all = neighbors(AF_INET).unwrap_or_default();
    all.extend(neighbors(AF_INET6).unwrap_or_default());
    all
}

/// Deletes the neighbour entry of `dst` on device `ifindex` (`ip neigh del
/// <dst> dev <dev>`). Needs `CAP_NET_ADMIN`.
///
/// # Errors
/// No netlink socket (not Linux), or the kernel's error (`ENOENT`: no such
/// entry).
pub fn delete_neighbor(ifindex: i32, dst: IpAddr) -> io::Result<()> {
    ask(&delete_request(ifindex, dst, 1)).map(drop)
}

/// The addresses of every interface for `family`, in the kernel's order.
///
/// # Errors
/// No netlink socket (not Linux), or the kernel's error.
pub fn addresses(family: u8) -> io::Result<Vec<Address>> {
    ask(&address_request(family, 1)).map(|b| b.addresses)
}

/// The addresses of every interface, IPv4's then IPv6's; of a family that
/// can't be read, none.
pub fn all_addresses() -> Vec<Address> {
    let mut all = addresses(AF_INET).unwrap_or_default();
    all.extend(addresses(AF_INET6).unwrap_or_default());
    all
}

/// The neighbour table's changes, as the kernel tells them.
#[derive(Debug)]
pub struct NeighbourEvents(AsyncFd<OwnedFd>);

impl NeighbourEvents {
    /// Starts listening.
    ///
    /// # Errors
    /// No netlink socket (not Linux).
    pub fn open() -> io::Result<Self> {
        Self::over(socket::open(Protocol::Route, RTMGRP_NEIGH)?)
    }

    #[allow(
        unsafe_code,
        reason = "tokio's registration of a descriptor is unsafe since 1.54 (its I/O safety)"
    )]
    fn over(fd: OwnedFd) -> io::Result<Self> {
        rustix::io::ioctl_fionbio(&fd, true)?;
        // SAFETY: the registration owns the descriptor moved into it, so
        // it stays open, and is no other resource, for as long as it is
        // registered.
        let fd = unsafe { AsyncFd::register_with_interest(fd, Interest::READABLE) }?;
        Ok(Self(fd))
    }

    /// The next changes. Safe to drop while it waits.
    ///
    /// # Errors
    /// The socket fails; it will not recover.
    pub async fn next(&mut self) -> io::Result<Heard> {
        let mut buf = vec![0_u8; 8 * 1024];
        loop {
            let mut ready = self.0.readable().await?;
            // not readable after all: wait again
            if let Ok(read) = ready.try_io(|fd| socket::recv(fd.get_ref(), &mut buf)) {
                return heard(read, &buf);
            }
        }
    }
}

/// What a read of the changes into `buf` says: lost, where the kernel had
/// no room for more (`ENOBUFS`) or `buf` hadn't.
fn heard(read: io::Result<(usize, usize)>, buf: &[u8]) -> io::Result<Heard> {
    match read {
        Ok((n, full)) if full <= n => {
            let mut batch = Batch::default();
            batch.read(buf.get(..n).unwrap_or_default())?;
            Ok(Heard::Changed(batch.neighbors))
        }
        Ok(_) => Ok(Heard::Lost),
        Err(e) if e.raw_os_error() == Some(rustix::io::Errno::NOBUFS.raw_os_error()) => {
            Ok(Heard::Lost)
        }
        Err(e) => Err(e),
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
    use proptest::prelude::*;

    fn rta(kind: u16, data: &[u8]) -> Vec<u8> {
        let mut v = Vec::new();
        attribute(&mut v, kind, data);
        v
    }

    fn msg(kind: u16, body: &[u8]) -> Vec<u8> {
        message(kind, 0, 1, body)
    }

    fn u16_at(b: &[u8], at: usize) -> Option<u16> {
        u16_of(b.get(at..)?)
    }

    fn u32_at(b: &[u8], at: usize) -> Option<u32> {
        u32_of(b.get(at..)?)
    }

    fn parse(buf: &[u8]) -> Batch {
        let mut b = Batch::default();
        b.read(buf).unwrap();
        b
    }

    /// The kernel's error in `buf`, and whether that ended it.
    fn refused(buf: &[u8]) -> (Option<i32>, bool) {
        let mut b = Batch::default();
        let e = b.read(buf).err();
        (e.and_then(|e| e.raw_os_error()), b.done)
    }

    fn ndmsg(family: u8, ifindex: i32, state: u16) -> Vec<u8> {
        let mut v = vec![family, 0, 0, 0];
        v.extend_from_slice(&ifindex.to_ne_bytes());
        v.extend_from_slice(&state.to_ne_bytes());
        v.extend_from_slice(&[0, 0]);
        v
    }

    #[test]
    fn reads_a_dump() {
        let mut body = ndmsg(AF_INET, 5, 2);
        body.extend(rta(NDA_DST, &[192, 168, 1, 2]));
        body.extend(rta(NDA_LLADDR, &[0x52, 0x55, 0xc0, 0xa8, 1, 2]));
        let mut buf = msg(RTM_NEWNEIGH, &body);
        buf.extend(msg(NLMSG_DONE, &[0, 0, 0, 0]));
        let b = parse(&buf);
        assert!(b.done);
        assert_eq!(b.neighbors.len(), 1);
        let n = &b.neighbors[0];
        assert_eq!(n.dst, Some(IpAddr::from([192, 168, 1, 2])));
        assert_eq!(n.lladdr_text().as_deref(), Some("52:55:c0:a8:01:02"));
        assert_eq!((n.ifindex, n.state), (5, 2));
    }

    #[test]
    fn reads_neighbours_as_devices_seen_reads_them() {
        // (from milkflint-collectors' own reader, which devices-seen used)
        let neigh = |ifindex: i32, state: u16, mac: Option<&[u8]>| {
            let mut body = ndmsg(AF_INET, ifindex, state);
            body.extend(rta(NDA_DST, &[192, 168, 1, 231]));
            if let Some(m) = mac {
                body.extend(rta(NDA_LLADDR, m));
            }
            msg(RTM_NEWNEIGH, &body)
        };
        let mut buf = neigh(5, 0x02, Some(&[2, 0xff, 0, 0, 0, 1]));
        buf.extend(neigh(3, 0x04, None));
        buf.extend(msg(NLMSG_DONE, &[0, 0, 0, 0]));
        let b = parse(&buf);
        assert!(b.done);
        let got: Vec<(i32, u16, Option<String>)> = b
            .neighbors
            .iter()
            .map(|n| (n.ifindex, n.state, n.lladdr_text()))
            .collect();
        assert_eq!(
            got,
            vec![(5, 2, Some("02:ff:00:00:00:01".into())), (3, 4, None)]
        );
        // a kernel error: ENOENT
        let mut e = (-2_i32).to_ne_bytes().to_vec();
        e.extend_from_slice(&[0; 16]);
        assert_eq!(refused(&msg(NLMSG_ERROR, &e)), (Some(2), true));
        assert_eq!(
            io::Error::from_raw_os_error(2).kind(),
            io::ErrorKind::NotFound
        );
    }

    #[test]
    fn reads_addresses() {
        // a point-to-point IPv4 address: local is the router's end
        let mut body = vec![AF_INET, 32, 0, 0];
        body.extend_from_slice(&7_u32.to_ne_bytes());
        body.extend(rta(IFA_ADDRESS, &[10, 99, 0, 1]));
        body.extend(rta(IFA_LOCAL, &[10, 99, 0, 2]));
        let mut v6 = vec![AF_INET6, 64, 0, 0];
        v6.extend_from_slice(&3_u32.to_ne_bytes());
        v6.extend(rta(
            IFA_ADDRESS,
            &[0xfe, 0x80, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1],
        ));
        let mut buf = msg(RTM_NEWADDR, &body);
        buf.extend(msg(RTM_NEWADDR, &v6));
        buf.extend(msg(NLMSG_DONE, &[0, 0, 0, 0]));
        let b = parse(&buf);
        assert_eq!(b.addresses.len(), 2);
        assert_eq!(b.addresses[0].local.as_deref(), Some(&[10, 99, 0, 2][..]));
        assert_eq!(b.addresses[0].address.as_deref(), Some(&[10, 99, 0, 1][..]));
        assert_eq!((b.addresses[0].prefixlen, b.addresses[0].ifindex), (32, 7));
        assert_eq!(b.addresses[1].local, None);
        assert_eq!(b.addresses[1].address.as_ref().map(Vec::len), Some(16));
    }

    #[test]
    fn what_is_in_an_addresss_network() {
        let inside = |own: &str, prefixlen: u8, other: &str| {
            let own: IpAddr = own.parse().unwrap();
            let (family, bytes) = match own {
                IpAddr::V4(a) => (AF_INET, a.octets().to_vec()),
                IpAddr::V6(a) => (AF_INET6, a.octets().to_vec()),
            };
            let address = Address {
                family,
                prefixlen,
                ifindex: 1,
                address: Some(bytes),
                local: None,
            };
            address.has_in_network(other.parse().unwrap())
        };
        assert!(inside("192.0.2.1", 24, "192.0.2.254"));
        assert!(!inside("192.0.2.1", 24, "192.0.2.255"), "its broadcast");
        assert!(!inside("192.0.2.1", 24, "198.51.100.1"));
        assert!(inside("192.0.2.17", 30, "192.0.2.18"));
        assert!(!inside("192.0.2.17", 30, "192.0.2.19"), "its broadcast");
        // two addresses or one, and no broadcast among them (RFC 3021)
        assert!(inside("192.0.2.8", 31, "192.0.2.9"));
        assert!(inside("192.0.2.9", 31, "192.0.2.8"));
        assert!(!inside("192.0.2.8", 31, "192.0.2.10"));
        assert!(inside("192.0.2.8", 32, "192.0.2.8"));
        assert!(!inside("192.0.2.8", 32, "192.0.2.9"));
        assert!(inside("0.0.0.0", 0, "192.0.2.1"));
        assert!(inside("2001:db8::1", 64, "2001:db8::ffff:ffff:ffff:ffff"));
        assert!(!inside("2001:db8::1", 64, "2001:db8:0:1::1"));
        assert!(inside("2001:db8::1", 128, "2001:db8::1"));
        assert!(!inside("fe80::1", 64, "fe80::2"), "on every link");
        assert!(!inside("192.0.2.1", 24, "2001:db8::1"));
    }

    #[test]
    fn the_address_request_is_24_bytes() {
        let r = address_request(AF_INET6, 2);
        assert_eq!(r.len(), 24);
        assert_eq!(u16_at(&r, 4), Some(RTM_GETADDR));
        assert_eq!(r.get(16), Some(&AF_INET6));
    }

    #[test]
    fn a_kernel_error_ends_it() {
        for kind in [NLMSG_ERROR, NLMSG_DONE] {
            let buf = msg(kind, &(-22_i32).to_ne_bytes());
            assert_eq!(refused(&buf), (Some(22), true));
        }
    }

    #[test]
    fn an_ack_ends_a_request() {
        let b = parse(&msg(NLMSG_ERROR, &[0; 20]));
        assert_eq!(
            b,
            Batch {
                done: true,
                ..Batch::default()
            }
        );
    }

    #[test]
    fn the_delete_request_names_the_entry() {
        let r = delete_request(5, IpAddr::from([192, 168, 1, 143]), 3);
        assert_eq!(r.len(), 36);
        assert_eq!(u32_at(&r, 0), Some(36));
        assert_eq!(u16_at(&r, 4), Some(RTM_DELNEIGH));
        assert_eq!(u16_at(&r, 6), Some(F_REQUEST | F_ACK));
        assert_eq!(r.get(16), Some(&AF_INET));
        assert_eq!(u32_at(&r, 20), Some(5));
        // NDA_DST, 8 bytes, the address
        assert_eq!((u16_at(&r, 28), u16_at(&r, 30)), (Some(8), Some(NDA_DST)));
        assert_eq!(r.get(32..36), Some(&[192, 168, 1, 143][..]));
        let v6 = delete_request(2, IpAddr::V6(std::net::Ipv6Addr::LOCALHOST), 1);
        assert_eq!((v6.len(), v6.get(16)), (48, Some(&AF_INET6)));
    }

    #[test]
    fn the_request_is_28_bytes() {
        let r = request(AF_INET, 7);
        assert_eq!(r.len(), 28);
        assert_eq!(u16_at(&r, 4), Some(RTM_GETNEIGH));
        assert_eq!(r.get(16), Some(&AF_INET));
    }

    #[test]
    fn an_answer_in_several_datagrams() {
        let (fd, kernel) = socket::pair().unwrap();
        let entry = |last: u8| {
            let mut body = ndmsg(AF_INET, 5, 2);
            body.extend(rta(NDA_DST, &[192, 168, 1, last]));
            body.extend(rta(NDA_CACHEINFO, &[7, 0, 0, 0, 1, 0, 0, 0]));
            msg(RTM_NEWNEIGH, &body)
        };
        for datagram in [
            [entry(1), entry(2)].concat(),
            // a message of another kind, and an entry cut short
            [msg(99, &[1; 8]), msg(RTM_NEWNEIGH, &[2; 4]), entry(3)].concat(),
            msg(NLMSG_DONE, &[0; 4]),
        ] {
            let _ = kernel.send(&datagram).unwrap();
        }
        let all = ask_over(fd, &request(AF_INET, 1)).unwrap();
        let found: Vec<_> = all.neighbors.iter().map(|n| (n.dst, n.confirmed)).collect();
        let want = [1, 2, 3].map(|n| (Some(IpAddr::from([192, 168, 1, n])), Some(7)));
        assert_eq!(found, want);
        let mut asked = [0; 64];
        let n = kernel.recv(&mut asked).unwrap();
        assert_eq!(asked[..n], request(AF_INET, 1));
    }

    #[test]
    fn the_kernels_refusal_and_its_silence() {
        let (fd, kernel) = socket::pair().unwrap();
        let _ = kernel
            .send(&msg(NLMSG_ERROR, &(-1_i32).to_ne_bytes()))
            .unwrap();
        let refused = ask_over(fd, &request(AF_INET, 1)).unwrap_err();
        assert_eq!(refused.kind(), io::ErrorKind::PermissionDenied);
        let (fd, kernel) = socket::pair().unwrap();
        drop(kernel);
        assert!(ask_over(fd, &request(AF_INET, 1)).is_err());
    }

    #[tokio::test]
    async fn changes_are_heard_as_they_come() {
        let (fd, kernel) = socket::pair().unwrap();
        let mut events = NeighbourEvents::over(fd).unwrap();
        let mut body = ndmsg(AF_INET6, 3, 4);
        body.extend(rta(NDA_LLADDR, &[2, 0, 0, 0, 0, 1]));
        let later = async {
            tokio::task::yield_now().await;
            kernel.send(&msg(RTM_NEWNEIGH, &body)).unwrap()
        };
        let (got, _) = tokio::join!(events.next(), later);
        let Heard::Changed(changed) = got.unwrap() else {
            panic!("lost");
        };
        assert_eq!(changed.len(), 1);
        assert_eq!(
            changed[0].lladdr_text().as_deref(),
            Some("02:00:00:00:00:01")
        );
    }

    #[test]
    fn more_changes_than_there_was_room_for() {
        assert_eq!(heard(Ok((8, 9)), &[0; 8]).unwrap(), Heard::Lost);
        let full = rustix::io::Errno::NOBUFS.into();
        assert_eq!(heard(Err(full), &[]).unwrap(), Heard::Lost);
        let gone = heard(Err(io::ErrorKind::NotConnected.into()), &[]);
        assert_eq!(gone.unwrap_err().kind(), io::ErrorKind::NotConnected);
    }

    #[test]
    fn devices_by_their_index() {
        let dir = tempfile::tempdir().unwrap();
        let root = crate::Root::at(dir.path());
        for (dev, index) in [("lo", "1\n"), ("br-lan", "7\n"), ("odd", "x\n")] {
            root.mkdir_all(format!("/sys/class/net/{dev}"));
            std::fs::write(root.path(format!("/sys/class/net/{dev}/ifindex")), index).unwrap();
        }
        let want = [(1, "lo".to_owned()), (7, "br-lan".to_owned())];
        assert_eq!(ifnames(&root), HashMap::from(want));
    }

    /// The container's own kernel: it has a loopback, and nothing else.
    #[test]
    #[cfg(target_os = "linux")]
    fn the_running_kernel_answers() {
        let lo = addresses(AF_INET).unwrap();
        assert!(
            lo.iter()
                .any(|a| a.address.as_deref() == Some(&[127, 0, 0, 1]))
        );
        assert!(neighbors(AF_INET).is_ok());
        assert!(all_neighbors().iter().all(|n| n.ifindex > 0));
        assert_eq!(cake::all().unwrap(), []);
        let none = cake::Cake {
            ifindex: 1,
            handle: 0x8001_0000,
            kind: cake::Kind::Cake,
            rate: 0,
            autorate: false,
            size_table: false,
        };
        assert!(cake::set_rate(&none, 1).is_err());
        let none = delete_neighbor(1, IpAddr::from([192, 0, 2, 1])).unwrap_err();
        assert!(none.raw_os_error().is_some(), "{none}");
    }

    /// On `rust/coverage`'s link: a neighbour that never answers comes into
    /// the table, and is deleted.
    #[tokio::test]
    #[cfg(target_os = "linux")]
    async fn a_neighbour_comes_and_goes() {
        if std::env::var_os("MILKFLINT_LINUX").is_none() {
            return;
        }
        let nobody = IpAddr::from([192, 0, 2, 77]);
        let find = || {
            let all = neighbors(AF_INET).unwrap();
            all.into_iter().find(|n| n.dst == Some(nobody))
        };
        let from = std::net::UdpSocket::bind("192.0.2.1:0").unwrap();
        let _ = from.send_to(b"hello", (nobody, 9)).unwrap();
        let entry = find().unwrap();
        assert_eq!(entry.lladdr, None);
        let mut events = NeighbourEvents::open().unwrap();
        delete_neighbor(entry.ifindex, nobody).unwrap();
        let heard = tokio::time::timeout(std::time::Duration::from_secs(5), events.next());
        let Heard::Changed(changed) = heard.await.unwrap().unwrap() else {
            panic!("lost");
        };
        assert!(changed.iter().any(|n| n.dst == Some(nobody)));
        // it stays as failed (NUD_FAILED) until the kernel tidies up
        assert!(find().is_none_or(|n| n.state == 0x20));
    }

    proptest! {
        #[test]
        fn any_bytes_never_panic(bytes in prop::collection::vec(any::<u8>(), 0..512)) {
            let _ = Batch::default().read(&bytes);
        }
    }
}
