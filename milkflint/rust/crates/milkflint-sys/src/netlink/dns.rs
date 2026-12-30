//! UDP DNS sockets in connection tracking when a local resolver takes over.
//!
//! A NAT rule runs only on the first packet. A client reusing its socket
//! can therefore keep a dead redirect alive indefinitely, or stay on
//! unfiltered dnsmasq after the resolver comes back. Only retire mappings
//! to the old local listener, by their exact tuple and connection id.

use std::io;
use std::net::IpAddr;
use std::ops::RangeInclusive;
use std::time::Duration;

use super::socket::{self, Protocol, Socket};
use super::wire::{
    F_ACK, F_DUMP, F_DUMP_INTR, F_REQUEST, NLMSG_DONE, NLMSG_ERROR, attribute, attributes, message,
    messages,
};
use super::{AF_INET, AF_INET6, all_addresses, ip};

// linux/netfilter/nfnetlink_conntrack.h. Subsystem NFNL_SUBSYS_CTNETLINK.
const CT_NEW: u16 = 0x100;
const CT_GET: u16 = 0x101;
const CT_DELETE: u16 = 0x102;
const NESTED: u16 = 0x8000;
const ORIGINAL: u16 = 1;
const REPLY: u16 = 2;
const ID: u16 = 12;
const ZONE: u16 = 18;
const FILTER: u16 = 25;
const TUPLE_IP: u16 = 1;
const TUPLE_PROTO: u16 = 2;
const TUPLE_ZONE: u16 = 3;
const PROTO_NUM: u16 = 1;
const PROTO_SRC: u16 = 2;
const PROTO_DST: u16 = 3;
const UDP: u8 = 17;
const DNS: u16 = 53;

/// Which local listeners could have stale mappings after a rule change.
#[derive(Debug)]
pub enum Previous {
    /// A newly installed redirect takes over from dnsmasq.
    Dnsmasq,
    /// A redirect was removed. Include the filter's VPN listeners.
    Filter(RangeInclusive<u16>),
    /// A zone or tunnel change can move clients in either direction.
    Both(RangeInclusive<u16>),
}

impl Previous {
    fn includes(&self, port: u16) -> bool {
        match self {
            Self::Dnsmasq => port == DNS,
            Self::Filter(ports) => ports.contains(&port),
            Self::Both(ports) => port == DNS || ports.contains(&port),
        }
    }
}

// Limit the dump itself to UDP requests to port 53, even on a busy router.
// CTA_FILTER_ORIG_FLAGS takes the native-endian flags in nf_internals.h.
fn request(family: u8) -> Vec<u8> {
    let mut proto = Vec::new();
    attribute(&mut proto, PROTO_NUM, &[UDP]);
    attribute(&mut proto, PROTO_DST, &DNS.to_be_bytes());
    let mut tuple = Vec::new();
    attribute(&mut tuple, TUPLE_PROTO | NESTED, &proto);
    let mut flags = Vec::new();
    attribute(&mut flags, 1, &((1_u32 << 3) | (1 << 5)).to_ne_bytes());
    let mut body = vec![family, 0, 0, 0];
    attribute(&mut body, ORIGINAL | NESTED, &tuple);
    attribute(&mut body, FILTER | NESTED, &flags);
    message(CT_GET, F_REQUEST | F_DUMP, 1, &body)
}

fn get(data: &[u8], kind: u16) -> Option<&[u8]> {
    attributes(data)
        .find(|(key, _)| *key == kind)
        .map(|(_, v)| v)
}

struct Endpoint {
    address: IpAddr,
    port: u16,
}

fn endpoints(family: u8, tuple: &[u8]) -> Option<(Endpoint, Endpoint)> {
    let addresses = get(tuple, TUPLE_IP)?;
    let proto = get(tuple, TUPLE_PROTO)?;
    if get(tuple, TUPLE_ZONE).is_some() || get(proto, PROTO_NUM)? != [UDP] {
        return None;
    }
    let endpoint = |v4, v6, port| {
        let address = ip(get(addresses, if family == AF_INET { v4 } else { v6 })?)?;
        (address.is_ipv4() == (family == AF_INET)).then_some(Endpoint {
            address,
            port: u16::from_be_bytes(get(proto, port)?.try_into().ok()?),
        })
    };
    Some((endpoint(1, 3, PROTO_SRC)?, endpoint(2, 4, PROTO_DST)?))
}

fn deletion(family: u8, body: &[u8], local: &[IpAddr], previous: &Previous) -> Option<Vec<u8>> {
    let (header, attrs) = body.split_at_checked(4)?;
    if header.first() != Some(&family) || get(attrs, ZONE).is_some() {
        return None;
    }
    let original = get(attrs, ORIGINAL)?;
    let (client, target) = endpoints(family, original)?;
    let (server, back) = endpoints(family, get(attrs, REPLY)?)?;
    if target.port != DNS
        || !previous.includes(server.port)
        || client.address != back.address
        || client.port != back.port
        || client.address.is_loopback()
        || local.contains(&client.address)
        || !local.contains(&server.address)
    {
        return None;
    }
    // A delete without a tuple, or with a dump filter, is a flush. Never
    // copy top-level attributes. The id protects a replacement mapping
    // that was made between this snapshot and the delete.
    let id: &[u8; 4] = get(attrs, ID)?.try_into().ok()?;
    let mut key = vec![family, 0, 0, 0];
    attribute(&mut key, ORIGINAL | NESTED, original);
    attribute(&mut key, ID, id);
    Some(message(CT_DELETE, F_REQUEST | F_ACK, 2, &key))
}

fn refresh(
    socket: &mut Socket,
    family: u8,
    local: &[IpAddr],
    previous: &Previous,
) -> io::Result<()> {
    socket.send(&request(family))?;
    let mut stale = Vec::new();
    // Finish the dump before modifying the table it is walking.
    'dump: loop {
        for m in messages(socket.recv()?).filter(|m| m.seq == 1) {
            if m.flags & F_DUMP_INTR != 0 {
                return Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "incomplete conntrack dump",
                ));
            }
            match m.kind {
                NLMSG_DONE | NLMSG_ERROR => {
                    m.verdict().map_err(io::Error::from_raw_os_error)?;
                    break 'dump;
                }
                CT_NEW => stale.extend(deletion(family, m.body, local, previous)),
                _ => {}
            }
        }
    }
    for packet in stale {
        socket.send(&packet)?;
        let ack = messages(socket.recv()?)
            .find(|m| m.seq == 2 && m.kind == NLMSG_ERROR)
            .ok_or_else(|| io::Error::other("missing conntrack acknowledgement"))?;
        if let Err(e) = ack.verdict().map_err(io::Error::from_raw_os_error)
            && e.kind() != io::ErrorKind::NotFound
        {
            return Err(e);
        }
    }
    Ok(())
}

/// After changing a DNS redirect, have the next client datagram recheck
/// the rules if the previous reply came from these ports on this router.
///
/// # Errors
/// Failure to read or update the kernel's connection tracking table.
pub fn refresh_local(previous: &Previous) -> io::Result<()> {
    let local: Vec<_> = all_addresses()
        .iter()
        .filter_map(super::Address::own)
        .collect();
    let mut socket = Socket::new(socket::open(Protocol::Netfilter, 0)?)?;
    socket.wait_up_to(Duration::from_millis(250))?;
    for family in [AF_INET, AF_INET6] {
        refresh(&mut socket, family, &local, previous)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROUTER: &[u8] = &[192, 168, 1, 1];
    const CLIENT: &[u8] = &[192, 168, 1, 23];
    const OTHER: &[u8] = &[192, 0, 2, 40];
    const TOKEN: &[u8] = &[17, 73, 8, 42];

    fn tuple(src: (&[u8], u16), dst: (&[u8], u16), protocol: u8) -> Vec<u8> {
        let mut addresses = Vec::new();
        let mut ports = Vec::new();
        let mut tuple = Vec::new();
        attribute(&mut addresses, if src.0.len() == 4 { 1 } else { 3 }, src.0);
        attribute(&mut addresses, if dst.0.len() == 4 { 2 } else { 4 }, dst.0);
        attribute(&mut ports, 1, &[protocol]);
        attribute(&mut ports, 2, &src.1.to_be_bytes());
        attribute(&mut ports, 3, &dst.1.to_be_bytes());
        attribute(&mut tuple, 1 | NESTED, &addresses);
        attribute(&mut tuple, 2 | NESTED, &ports);
        tuple
    }

    fn entry(family: u8, orig: &[u8], reply: &[u8], id: &[u8]) -> Vec<u8> {
        let mut packet = vec![family, 0, 0, 0];
        attribute(&mut packet, 1 | NESTED, orig);
        attribute(&mut packet, 2 | NESTED, reply);
        attribute(&mut packet, 12, id);
        packet
    }

    #[test]
    fn kernel_filter_is_for_udp_dns_in_the_original_direction() {
        for family in [AF_INET, AF_INET6] {
            let query = request(family);
            let m = messages(&query).next().unwrap();
            assert_eq!((m.kind, m.flags, m.seq), (0x101, 0x301, 1));
            let (header, rest) = m.body.split_at(4);
            assert_eq!(header, [family, 0, 0, 0]);
            let proto = get(get(rest, 1).unwrap(), 2).unwrap();
            assert_eq!(get(proto, 1).unwrap(), [17]);
            assert_eq!(get(proto, 3).unwrap(), [0, 53]);
            assert_eq!(
                get(get(rest, 25).unwrap(), 1).unwrap(),
                40_u32.to_ne_bytes()
            );
        }
    }

    #[test]
    fn only_the_exact_original_and_id_go_back_to_the_kernel() {
        let v6 = [0xfd, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1];
        let mut client6 = v6;
        client6[15] = 23;
        for (family, client, target, router, port, old) in [
            (AF_INET, CLIENT, ROUTER, ROUTER, 53, Previous::Dnsmasq),
            (
                AF_INET,
                CLIENT,
                ROUTER,
                ROUTER,
                53,
                Previous::Both(3053..=3053),
            ),
            (
                AF_INET,
                CLIENT,
                OTHER,
                ROUTER,
                3053,
                Previous::Filter(3053..=3053),
            ),
            (
                AF_INET6,
                &client6,
                &v6,
                &v6,
                5470,
                Previous::Filter(5470..=5485),
            ),
            (
                AF_INET6,
                &client6,
                &v6,
                &v6,
                5485,
                Previous::Both(5470..=5485),
            ),
        ] {
            let original = tuple((client, 24107), (target, 53), UDP);
            let reply = tuple((router, port), (client, 24107), UDP);
            let mut body = entry(family, &original, &reply, TOKEN);
            attribute(&mut body, FILTER | NESTED, &[0; 4]);
            let packet = deletion(family, &body, &[ip(router).unwrap()], &old).unwrap();
            let m = messages(&packet).next().unwrap();
            assert_eq!((m.kind, m.flags, m.seq), (0x102, 5, 2));
            let (header, key) = m.body.split_at(4);
            assert_eq!(header, [family, 0, 0, 0]);
            assert_eq!(
                attributes(key).collect::<Vec<_>>(),
                [(1, original.as_slice()), (12, TOKEN)]
            );
        }
    }

    #[test]
    fn unrelated_traffic_and_partial_entries_are_left_alone() {
        let from_client = (CLIENT, 24107);
        let resolver = (ROUTER, 3053);
        let router = (ROUTER, 53);
        let original = tuple(from_client, router, UDP);
        let reply = tuple(resolver, from_client, UDP);
        let old = Previous::Filter(3053..=3053);
        let local = [ip(ROUTER).unwrap()];
        let kept = |body: &[u8]| deletion(AF_INET, body, &local, &old).is_none();
        let mut body = entry(AF_INET, &original, &reply, TOKEN);
        assert!(!kept(&body));
        assert!(deletion(AF_INET, &body, &local, &Previous::Dnsmasq).is_none());
        assert!(deletion(AF_INET, &body, &local, &Previous::Both(5470..=5485)).is_none());
        for n in 0..body.len() {
            assert!(kept(&body[..n]));
        }
        attribute(&mut body, ZONE, &[0, 1]);
        assert!(kept(&body));
        assert!(kept(&entry(AF_INET6, &original, &reply, TOKEN)));
        assert!(kept(&entry(AF_INET, &original, &reply, &[1, 2, 3])));
        let mut zoned = original.clone();
        attribute(&mut zoned, TUPLE_ZONE, &[0, 1]);
        for query in [
            zoned,
            tuple(from_client, router, 6),
            tuple(from_client, resolver, UDP),
            tuple((CLIENT, 24108), router, UDP),
            tuple((OTHER, 24107), router, UDP),
        ] {
            assert!(kept(&entry(AF_INET, &query, &reply, TOKEN)));
        }
        for response in [
            tuple(resolver, from_client, 6),
            tuple((OTHER, 3053), from_client, UDP),
            tuple((ROUTER, 5470), from_client, UDP),
            tuple(router, from_client, UDP),
        ] {
            assert!(kept(&entry(AF_INET, &original, &response, TOKEN)));
        }
        for addr in [ROUTER, &[127, 0, 0, 1]] {
            let origin = (addr, 24107);
            let query = tuple(origin, router, UDP);
            let response = tuple(resolver, origin, UDP);
            assert!(kept(&entry(AF_INET, &query, &response, TOKEN)));
        }
    }

    fn sample() -> Vec<u8> {
        let client = (CLIENT, 24107);
        let orig = tuple(client, (ROUTER, 53), UDP);
        let reply = tuple((ROUTER, 3053), client, UDP);
        entry(AF_INET, &orig, &reply, TOKEN)
    }

    fn send(kernel: &std::os::unix::net::UnixDatagram, packet: &[u8]) {
        assert_eq!(kernel.send(packet).unwrap(), packet.len());
    }

    #[test]
    fn interrupted_dump_never_causes_a_delete() {
        for last in [
            message(NLMSG_DONE, F_DUMP_INTR, 1, &[0; 4]),
            message(NLMSG_ERROR, 0, 1, &(-1_i32).to_ne_bytes()),
            message(NLMSG_DONE, 0, 1, &(-4_i32).to_ne_bytes()),
        ] {
            let (fd, kernel) = socket::pair().unwrap();
            let mut conn = Socket::new(fd).unwrap();
            send(&kernel, &message(CT_NEW, 0, 1, &sample()));
            send(&kernel, &last);
            let old = Previous::Filter(3053..=3053);
            assert!(refresh(&mut conn, AF_INET, &[ip(ROUTER).unwrap()], &old).is_err());
            let mut asked = [0; 256];
            kernel.set_nonblocking(true).unwrap();
            let n = kernel.recv(&mut asked).unwrap();
            assert_eq!(asked[..n], request(AF_INET));
            assert_eq!(
                kernel.recv(&mut asked).unwrap_err().kind(),
                io::ErrorKind::WouldBlock
            );
        }
    }

    #[test]
    fn concurrent_expiration_is_harmless_but_other_errors_surface() {
        let local = [ip(ROUTER).unwrap()];
        let old = Previous::Filter(3053..=3053);
        let body = sample();
        for (code, seq, ok) in [
            (0_i32, 2, true),
            (-2, 2, true),
            (-1, 2, false),
            (0, 3, false),
        ] {
            let (fd, kernel) = socket::pair().unwrap();
            let mut conn = Socket::new(fd).unwrap();
            let mut entries = message(CT_NEW, 0, 9, &body);
            entries.extend(message(CT_NEW, 0, 1, &body));
            entries.extend(message(99, 0, 1, &body));
            send(&kernel, &entries);
            send(&kernel, &message(NLMSG_DONE, 0, 1, &[0; 4]));
            send(&kernel, &message(NLMSG_ERROR, 0, seq, &code.to_ne_bytes()));
            let result = refresh(&mut conn, AF_INET, &local, &old);
            assert_eq!(result.is_ok(), ok);
            kernel.set_nonblocking(true).unwrap();
            let mut asked = [0; 256];
            for packet in [
                request(AF_INET),
                deletion(AF_INET, &body, &local, &old).unwrap(),
            ] {
                let n = kernel.recv(&mut asked).unwrap();
                assert_eq!(asked[..n], packet);
            }
            assert_eq!(
                kernel.recv(&mut asked).unwrap_err().kind(),
                io::ErrorKind::WouldBlock
            );
        }
    }
}
