//! rtnetlink, as ucode's `rtnl` module asks it: the neighbour table
//! (`RTM_GETNEIGH` dump) and the interfaces' addresses (`RTM_GETADDR`), read
//! straight from the kernel, no program run.
//!
//! And one change: a neighbour entry deleted (`RTM_DELNEIGH`, as `ip neigh
//! del` does).
//!
//! The parser is plain code over bytes (and tested on any machine); the
//! socket is Linux's. Messages are host-endian (`nlmsghdr`, `ndmsg`,
//! `rtattr`: `linux/netlink.h`, `linux/neighbour.h`).

use std::collections::HashMap;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// `AF_INET`.
pub const AF_INET: u8 = 2;
/// `AF_INET6`.
pub const AF_INET6: u8 = 10;
/// `AF_BRIDGE`: a bridge's forwarding database (`bridge fdb`).
pub const AF_BRIDGE: u8 = 7;

const NLMSG_ERROR: u16 = 2;
const NLMSG_DONE: u16 = 3;
const RTM_NEWADDR: u16 = 20;
const RTM_GETADDR: u16 = 22;
const RTM_NEWNEIGH: u16 = 28;
const RTM_DELNEIGH: u16 = 29;
const RTM_GETNEIGH: u16 = 30;
const NLM_F_REQUEST: u16 = 0x1;
const NLM_F_ACK: u16 = 0x4;
const NLM_F_DUMP: u16 = 0x300;
const NDA_DST: u16 = 1;
const NDA_LLADDR: u16 = 2;
const NDA_CACHEINFO: u16 = 3;
const NDA_VLAN: u16 = 5;
const NDA_MASTER: u16 = 9;
const IFA_ADDRESS: u16 = 1;
const IFA_LOCAL: u16 = 2;
const NLMSG_HDRLEN: usize = 16;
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

/// A bridge's forwarding database entry (an `AF_BRIDGE` neighbour): the
/// port a hardware address was learned on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BridgeEntry {
    /// The port's index.
    pub ifindex: i32,
    /// The kernel's state bits (`NUD_PERMANENT`, 0x80: the bridge's own).
    pub state: u16,
    /// The hardware address.
    pub lladdr: Option<Vec<u8>>,
    /// `NDA_MASTER`: the bridge's index.
    pub master: Option<u32>,
    /// `NDA_VLAN`: the entry's VLAN, if it has one.
    pub vlan: Option<u16>,
}

impl BridgeEntry {
    /// The hardware address as `aa:bb:…`.
    pub fn lladdr_text(&self) -> Option<String> {
        self.lladdr
            .as_deref()
            .map(milkflint_core::names::format_mac)
    }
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

/// What a buffer of netlink messages held.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Batch {
    /// The neighbours in it.
    pub neighbors: Vec<Neighbor>,
    /// Its bridge forwarding entries (`AF_BRIDGE` neighbours, also in
    /// `neighbors`).
    pub bridge: Vec<BridgeEntry>,
    /// The addresses in it.
    pub addresses: Vec<Address>,
    /// The dump ended (`NLMSG_DONE`).
    pub done: bool,
    /// The kernel's error (`NLMSG_ERROR` with a nonzero code).
    pub error: Option<i32>,
    /// The kernel acknowledged a request (`NLMSG_ERROR` with code 0); that
    /// ends it, as `done` ends a dump.
    pub acked: bool,
}

/// Reads one `recv`'s worth of netlink messages. Malformed messages end
/// the batch (the rest of the buffer can't be trusted); it never panics.
pub fn parse(buf: &[u8]) -> Batch {
    let mut out = Batch::default();
    let mut at = 0_usize;
    while let Some(len) = u32_at(buf, at).and_then(|l| usize::try_from(l).ok()) {
        let Some(msg) = at.checked_add(len).and_then(|end| buf.get(at..end)) else {
            break;
        };
        if len < NLMSG_HDRLEN {
            break;
        }
        match u16_at(msg, 4) {
            Some(NLMSG_DONE) => {
                if let Some(c) = u32_at(msg, NLMSG_HDRLEN)
                    .map(|c| i32::from_ne_bytes(c.to_ne_bytes()))
                    .filter(|c| *c < 0)
                {
                    out.error = Some(c);
                }
                out.done = true;
                break;
            }
            Some(NLMSG_ERROR) => {
                let code = u32_at(msg, NLMSG_HDRLEN).map(|c| i32::from_ne_bytes(c.to_ne_bytes()));
                if let Some(c) = code.filter(|c| *c != 0) {
                    out.error = Some(c);
                    out.done = true;
                    break;
                }
                if code == Some(0) {
                    out.acked = true;
                    out.done = true;
                    break;
                }
            }
            Some(RTM_NEWNEIGH) => {
                let body = msg.get(NLMSG_HDRLEN..).unwrap_or_default();
                if let Some(n) = neighbor(body) {
                    if n.family == AF_BRIDGE
                        && let Some(b) = bridge_entry(body)
                    {
                        out.bridge.push(b);
                    }
                    out.neighbors.push(n);
                }
            }
            Some(RTM_NEWADDR) => {
                if let Some(a) = address(msg.get(NLMSG_HDRLEN..).unwrap_or_default()) {
                    out.addresses.push(a);
                }
            }
            _ => {}
        }
        match align4(len).and_then(|l| at.checked_add(l)) {
            Some(next) => at = next,
            None => break,
        }
    }
    out
}

fn neighbor(body: &[u8]) -> Option<Neighbor> {
    let nd = body.get(..NDMSG_LEN)?;
    let family = *nd.first()?;
    let ifindex = i32::from_ne_bytes(*nd.get(4..8)?.first_chunk::<4>()?);
    let state = u16_at(nd, 8)?;
    let mut n = Neighbor {
        family,
        ifindex,
        state,
        dst: None,
        lladdr: None,
        confirmed: None,
    };
    let mut at = NDMSG_LEN;
    while let Some(rta_len) = u16_at(body, at).map(usize::from) {
        let rta_type = u16_at(body, at.checked_add(2)?)?;
        if rta_len < 4 {
            break;
        }
        let data = body.get(at.checked_add(4)?..at.checked_add(rta_len)?)?;
        match rta_type {
            NDA_DST => {
                n.dst = match data.len() {
                    4 => data
                        .first_chunk::<4>()
                        .map(|b| IpAddr::V4(Ipv4Addr::from(*b))),
                    16 => data
                        .first_chunk::<16>()
                        .map(|b| IpAddr::V6(Ipv6Addr::from(*b))),
                    _ => None,
                };
            }
            NDA_LLADDR => n.lladdr = Some(data.to_vec()),
            NDA_CACHEINFO => {
                // struct nda_cacheinfo { __u32 ndm_confirmed; ... }
                n.confirmed = u32_at(data, 0);
            }
            _ => {}
        }
        at = at.checked_add(align4(rta_len)?)?;
    }
    Some(n)
}

fn bridge_entry(body: &[u8]) -> Option<BridgeEntry> {
    let nd = body.get(..NDMSG_LEN)?;
    let mut e = BridgeEntry {
        ifindex: i32::from_ne_bytes(*nd.get(4..8)?.first_chunk::<4>()?),
        state: u16_at(nd, 8)?,
        lladdr: None,
        master: None,
        vlan: None,
    };
    let mut at = NDMSG_LEN;
    while let Some(rta_len) = u16_at(body, at).map(usize::from) {
        let rta_type = u16_at(body, at.checked_add(2)?)?;
        if rta_len < 4 {
            break;
        }
        let data = body.get(at.checked_add(4)?..at.checked_add(rta_len)?)?;
        match rta_type {
            NDA_LLADDR => e.lladdr = Some(data.to_vec()),
            NDA_MASTER => e.master = u32_at(data, 0),
            NDA_VLAN => e.vlan = u16_at(data, 0),
            _ => {}
        }
        at = at.checked_add(align4(rta_len)?)?;
    }
    Some(e)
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
    let ifa = body.get(..IFADDRMSG_LEN)?;
    let mut a = Address {
        family: *ifa.first()?,
        prefixlen: *ifa.get(1)?,
        ifindex: u32_at(ifa, 4)?,
        address: None,
        local: None,
    };
    let mut at = IFADDRMSG_LEN;
    while let Some(rta_len) = u16_at(body, at).map(usize::from) {
        let rta_type = u16_at(body, at.checked_add(2)?)?;
        if rta_len < 4 {
            break;
        }
        let data = body.get(at.checked_add(4)?..at.checked_add(rta_len)?)?;
        let ip = matches!(data.len(), 4 | 16).then(|| data.to_vec());
        match rta_type {
            IFA_ADDRESS => a.address = ip,
            IFA_LOCAL => a.local = ip,
            _ => {}
        }
        at = at.checked_add(align4(rta_len)?)?;
    }
    Some(a)
}

/// A dump request: `kind` with its header (`body_len` bytes, the family
/// first, the rest zero).
fn dump_request(kind: u16, body_len: usize, family: u8, seq: u32) -> Vec<u8> {
    let total = NLMSG_HDRLEN.saturating_add(body_len);
    let len = u32::try_from(total).unwrap_or(u32::MAX);
    let mut m = Vec::with_capacity(total);
    m.extend_from_slice(&len.to_ne_bytes());
    m.extend_from_slice(&kind.to_ne_bytes());
    m.extend_from_slice(&(NLM_F_REQUEST | NLM_F_DUMP).to_ne_bytes());
    m.extend_from_slice(&seq.to_ne_bytes());
    m.extend_from_slice(&0_u32.to_ne_bytes());
    m.push(family);
    m.resize(total, 0);
    m
}

/// The `RTM_GETNEIGH` dump request for `family` (an `ndmsg`: family, pad,
/// pad, ifindex, state, flags, type).
pub fn request(family: u8, seq: u32) -> Vec<u8> {
    dump_request(RTM_GETNEIGH, NDMSG_LEN, family, seq)
}

/// The `RTM_GETADDR` dump request for `family` (an `ifaddrmsg`).
pub fn address_request(family: u8, seq: u32) -> Vec<u8> {
    dump_request(RTM_GETADDR, IFADDRMSG_LEN, family, seq)
}

/// The `RTM_DELNEIGH` request for the entry of `dst` on device `ifindex`,
/// acknowledged (an `ndmsg` and its `NDA_DST`).
pub fn delete_request(ifindex: i32, dst: IpAddr, seq: u32) -> Vec<u8> {
    let (family, addr) = match dst {
        IpAddr::V4(a) => (AF_INET, a.octets().to_vec()),
        IpAddr::V6(a) => (AF_INET6, a.octets().to_vec()),
    };
    // the attribute: length (header + address), type, the address (4 or 16 bytes: aligned)
    let rta_len = 4_usize.saturating_add(addr.len());
    let total = NLMSG_HDRLEN
        .saturating_add(NDMSG_LEN)
        .saturating_add(rta_len);
    let mut m = Vec::with_capacity(total);
    m.extend_from_slice(&u32::try_from(total).unwrap_or(u32::MAX).to_ne_bytes());
    m.extend_from_slice(&RTM_DELNEIGH.to_ne_bytes());
    m.extend_from_slice(&(NLM_F_REQUEST | NLM_F_ACK).to_ne_bytes());
    m.extend_from_slice(&seq.to_ne_bytes());
    m.extend_from_slice(&0_u32.to_ne_bytes());
    // ndmsg: family, 3 pad bytes, ifindex, state, flags, type
    m.push(family);
    m.extend_from_slice(&[0, 0, 0]);
    m.extend_from_slice(&ifindex.to_ne_bytes());
    m.extend_from_slice(&[0, 0, 0, 0]);
    m.extend_from_slice(&u16::try_from(rta_len).unwrap_or(u16::MAX).to_ne_bytes());
    m.extend_from_slice(&NDA_DST.to_ne_bytes());
    m.extend_from_slice(&addr);
    m
}

/// The kernel's neighbour table for `family`, in its order.
///
/// # Errors
/// No netlink socket (not Linux), or the kernel's error.
pub fn neighbors(family: u8) -> io::Result<Vec<Neighbor>> {
    imp::dump(&request(family, 1)).map(|b| b.neighbors)
}

/// Deletes the neighbour entry of `dst` on device `ifindex` (`ip neigh del
/// <dst> dev <dev>`). Needs `CAP_NET_ADMIN`.
///
/// # Errors
/// No netlink socket (not Linux), or the kernel's error (`ENOENT`: no such
/// entry).
pub fn delete_neighbor(ifindex: i32, dst: IpAddr) -> io::Result<()> {
    imp::dump(&delete_request(ifindex, dst, 1)).map(drop)
}

/// The bridges' forwarding databases, in the kernel's order.
///
/// # Errors
/// No netlink socket (not Linux), or the kernel's error.
pub fn bridge_entries() -> io::Result<Vec<BridgeEntry>> {
    imp::dump(&request(AF_BRIDGE, 1)).map(|b| b.bridge)
}

/// The addresses of every interface for `family`, in the kernel's order.
///
/// # Errors
/// No netlink socket (not Linux), or the kernel's error.
pub fn addresses(family: u8) -> io::Result<Vec<Address>> {
    imp::dump(&address_request(family, 1)).map(|b| b.addresses)
}

#[cfg(target_os = "linux")]
mod imp {
    use std::io;
    use std::time::Duration;

    use rustix::net::{
        AddressFamily, RecvFlags, SendFlags, SocketFlags, SocketType, netlink, recv, sendto,
        socket_with, sockopt,
    };

    pub(super) fn dump(req: &[u8]) -> io::Result<super::Batch> {
        let fd = socket_with(
            AddressFamily::NETLINK,
            SocketType::RAW,
            SocketFlags::CLOEXEC,
            None,
        )?;
        sockopt::set_socket_timeout(&fd, sockopt::Timeout::Recv, Some(Duration::from_secs(2)))?;
        let kernel = netlink::SocketAddrNetlink::new(0, 0);
        let _: usize = sendto(&fd, req, SendFlags::empty(), &kernel)?;
        let mut all = super::Batch::default();
        let mut buf = vec![0_u8; 32 * 1024];
        // (no protocol is NETLINK_ROUTE)
        // a dump this size ends long before; a kernel that never says done doesn't hang us
        for _ in 0..4096 {
            let (n, full) = match recv(&fd, &mut buf, RecvFlags::TRUNC) {
                Ok(v) => v,
                Err(e) if e == rustix::io::Errno::INTR => continue,
                Err(e) => return Err(e.into()),
            };
            if full > n {
                return Err(io::Error::other("netlink dump truncated"));
            }
            let batch = super::parse(buf.get(..n).unwrap_or_default());
            all.neighbors.extend(batch.neighbors);
            all.bridge.extend(batch.bridge);
            all.addresses.extend(batch.addresses);
            if let Some(e) = batch.error {
                return Err(io::Error::from_raw_os_error(e.saturating_neg()));
            }
            all.acked |= batch.acked;
            if batch.done || n == 0 {
                all.done = true;
                return Ok(all);
            }
        }
        Ok(all)
    }
}

#[cfg(not(target_os = "linux"))]
mod imp {
    use std::io;

    pub(super) fn dump(_: &[u8]) -> io::Result<super::Batch> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "netlink is Linux's",
        ))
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

    fn rta(t: u16, data: &[u8]) -> Vec<u8> {
        let len = 4 + data.len();
        let mut v = Vec::new();
        v.extend_from_slice(&(u16::try_from(len).unwrap()).to_ne_bytes());
        v.extend_from_slice(&t.to_ne_bytes());
        v.extend_from_slice(data);
        while v.len() % 4 != 0 {
            v.push(0);
        }
        v
    }

    fn msg(ty: u16, body: &[u8]) -> Vec<u8> {
        let len = NLMSG_HDRLEN + body.len();
        let mut v = Vec::new();
        v.extend_from_slice(&(u32::try_from(len).unwrap()).to_ne_bytes());
        v.extend_from_slice(&ty.to_ne_bytes());
        v.extend_from_slice(&0_u16.to_ne_bytes());
        v.extend_from_slice(&1_u32.to_ne_bytes());
        v.extend_from_slice(&0_u32.to_ne_bytes());
        v.extend_from_slice(body);
        while v.len() % 4 != 0 {
            v.push(0);
        }
        v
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
        assert_eq!(n.dst, Some(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 2))));
        assert_eq!(n.lladdr_text().as_deref(), Some("52:55:c0:a8:01:02"));
        assert_eq!((n.ifindex, n.state), (5, 2));
        assert_eq!(b.bridge, Vec::new());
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
        let b = parse(&msg(NLMSG_ERROR, &e));
        assert_eq!(b.error, Some(-2));
        assert_eq!(
            io::Error::from_raw_os_error(2).kind(),
            io::ErrorKind::NotFound
        );
    }

    #[test]
    fn reads_bridge_entries() {
        let mut body = ndmsg(AF_BRIDGE, 7, 0x80);
        body.extend(rta(NDA_LLADDR, &[2, 0, 0, 0, 1, 0]));
        body.extend(rta(NDA_MASTER, &3_u32.to_ne_bytes()));
        body.extend(rta(NDA_VLAN, &1_u16.to_ne_bytes()));
        let b = parse(&msg(RTM_NEWNEIGH, &body));
        assert_eq!(b.neighbors.len(), 1);
        let e = &b.bridge[0];
        assert_eq!(
            (e.ifindex, e.state, e.master, e.vlan),
            (7, 0x80, Some(3), Some(1))
        );
        assert_eq!(e.lladdr_text().as_deref(), Some("02:00:00:00:01:00"));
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
    fn the_address_request_is_24_bytes() {
        let r = address_request(AF_INET6, 2);
        assert_eq!(r.len(), 24);
        assert_eq!(u16_at(&r, 4), Some(RTM_GETADDR));
        assert_eq!(r.get(16), Some(&AF_INET6));
    }

    #[test]
    fn a_kernel_error_ends_it() {
        let b = parse(&msg(NLMSG_ERROR, &(-22_i32).to_ne_bytes()));
        assert_eq!(b.error, Some(-22));
    }

    #[test]
    fn an_ack_ends_a_request() {
        let b = parse(&msg(NLMSG_ERROR, &[0; 20]));
        assert_eq!((b.acked, b.done, b.error), (true, true, None));
    }

    #[test]
    fn the_delete_request_names_the_entry() {
        let r = delete_request(5, IpAddr::V4(Ipv4Addr::new(192, 168, 1, 143)), 3);
        assert_eq!(r.len(), 36);
        assert_eq!(u32_at(&r, 0), Some(36));
        assert_eq!(u16_at(&r, 4), Some(RTM_DELNEIGH));
        assert_eq!(u16_at(&r, 6), Some(NLM_F_REQUEST | NLM_F_ACK));
        assert_eq!(r.get(16), Some(&AF_INET));
        assert_eq!(u32_at(&r, 20), Some(5));
        // NDA_DST, 8 bytes, the address
        assert_eq!((u16_at(&r, 28), u16_at(&r, 30)), (Some(8), Some(NDA_DST)));
        assert_eq!(r.get(32..36), Some(&[192, 168, 1, 143][..]));
        let v6 = delete_request(2, IpAddr::V6(Ipv6Addr::LOCALHOST), 1);
        assert_eq!((v6.len(), v6.get(16)), (48, Some(&AF_INET6)));
    }

    #[test]
    fn the_request_is_28_bytes() {
        let r = request(AF_INET, 7);
        assert_eq!(r.len(), 28);
        assert_eq!(u16_at(&r, 4), Some(RTM_GETNEIGH));
        assert_eq!(r.get(16), Some(&AF_INET));
    }

    proptest! {
        #[test]
        fn any_bytes_never_panic(bytes in prop::collection::vec(any::<u8>(), 0..512)) {
            let _ = parse(&bytes);
        }
    }
}
