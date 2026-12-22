//! A download's mark, put back as it goes out to the local network.
//!
//! Providers clear or replace the marks of what comes in, so a reply doesn't
//! have its connection's. Smart Queue's CAKE puts them back before it queues
//! a download. Without it nothing in the kernel does, so this table notes
//! the mark each connection sends with, after the classifier, and writes it
//! on the replies on the same device's way out. Wi-Fi then picks the category
//! and a switch or access point further on sees the mark.
//!
//! It goes by addresses and ports as the local network has them, so NAT, the
//! internet connection's kind (`PPPoE`, a VPN, one of several) and flow
//! offloading don't matter: an offloaded packet skips forwarding and carries
//! no conntrack entry, but still leaves through its network's device. A mark
//! that changes with the connection open is followed. Replies of connections
//! that send without a mark are left as they came.
//!
//! `nft` can't write a DSCP it looked up: that takes register to register
//! bitwise operations, new in Linux 6.13. A mark is kept as its six bits
//! instead, one set each, which writes any of the 64.
//!
//! Needs the kernel's netdev egress hook. A kernel without it refuses the
//! table, and the classifier goes on alone.
use std::fmt::Write as _;

use super::lan::Layout;
use super::nft::{TABLE, local};

/// The bits of a mark, the header's first one first.
const BITS: [u8; 6] = [32, 16, 8, 4, 2, 1];
/// Connections noted at once. A bit's set is larger, as it can still hold
/// ones that have just left.
const MOST: u32 = 8192;
/// For a check only: a hook the table can't do without, on a device that's
/// always there.
pub(super) const PROBE: &str = "table netdev mf_priorities_probe {
chain out { type filter hook egress device \"lo\" priority 0; policy accept; }
}
";

pub(super) fn render(layout: &Layout) -> String {
    let mut out = format!("destroy table netdev {TABLE}\ntable netdev {TABLE} {{\n");
    for (ip, family, ty, mark) in [("ip", "4", "ipv4_addr", 8), ("ip6", "6", "ipv6_addr", 4)] {
        family_rules(&mut out, layout, ip, family, ty, mark);
    }
    for (i, (dev, lan)) in layout.lans.iter().enumerate() {
        // Straight after the classifier, whose hook is at -10, and before
        // the flow table's at 0.
        write!(
            out,
            "chain in_{i} {{\ntype filter hook ingress device \"{dev}\" priority -9; policy accept;\n\
             meta pkttype != host return\nmeta l4proto != {{ tcp, udp }} return\n\
             ip daddr @local4 return\nip6 daddr @local6 return\n"
        )
        .unwrap_or(());
        for n in &lan.sources {
            let (ip, family) = if n.0.is_ipv4() {
                ("ip", "4")
            } else {
                ("ip6", "6")
            };
            writeln!(out, "{ip} saddr {} goto learn{family}", n.cidr()).unwrap_or(());
        }
        write!(
            out,
            "}}\nchain out_{i} {{\ntype filter hook egress device \"{dev}\" priority 0; policy accept;\n"
        )
        .unwrap_or(());
        for (ip, family) in [("ip", "4"), ("ip6", "6")] {
            writeln!(out, "{} @marked{family} goto restore{family}", reply(ip)).unwrap_or(());
        }
        out.push_str("}\n");
    }
    out.push_str("}\n");
    out
}

/// A reply's addresses and ports, as the sets have them.
fn reply(ip: &str) -> String {
    format!("{ip} saddr . {ip} daddr . meta l4proto . th sport . th dport")
}

/// `mark` is where the header has the DSCP, in bits from its start.
fn family_rules(out: &mut String, layout: &Layout, ip: &str, family: &str, ty: &str, mark: usize) {
    let key = format!("type {ty} . {ty} . inet_proto . inet_service . inet_service");
    let life = "flags dynamic,timeout; timeout 3m;";
    // The same as reply(), read from a packet going the other way.
    let sent = format!("{ip} daddr . {ip} saddr . meta l4proto . th dport . th sport");
    let reply = reply(ip);
    let bits = MOST.saturating_mul(2);
    writeln!(
        out,
        "set local{family} {{ type {ty}; flags interval; elements = {{ {} }}; }}\n\
         set marked{family} {{ {key}; {life} size {MOST}; }}",
        local(layout, family == "6")
    )
    .unwrap_or(());
    for bit in BITS {
        writeln!(
            out,
            "set bit{bit}_{family} {{ {key}; {life} size {bits}; }}"
        )
        .unwrap_or(());
    }
    // What was noted within the last two seconds isn't written again, so a
    // packet mostly costs two lookups, and a changed mark takes that long to
    // follow. The mark isn't in the key: nft 1.1 aborts listing a set that
    // has one there, and the whole ruleset with it.
    writeln!(
        out,
        "set noted{family} {{ {key}; flags dynamic,timeout; timeout 2s; size {MOST}; }}"
    )
    .unwrap_or(());
    writeln!(
        out,
        "chain forget{family} {{\ndelete @marked{family} {{ {sent} }}\ndelete @noted{family} {{ {sent} }}"
    )
    .unwrap_or(());
    for bit in BITS {
        writeln!(out, "delete @bit{bit}_{family} {{ {sent} }}").unwrap_or(());
    }
    write!(
        out,
        "}}\nchain learn{family} {{\n\
         {ip} dscp 0 {sent} @marked{family} goto forget{family}\n\
         {ip} dscp 0 return\n\
         {sent} @noted{family} return\n"
    )
    .unwrap_or(());
    // Each bit straight from the header: `ip6 dscp & 32` never matches, as
    // nft 1.1 doesn't put the two bytes it's in in order first.
    for (at, bit) in (mark..).zip(BITS) {
        writeln!(
            out,
            "@nh,{at},1 1 update @bit{bit}_{family} {{ {sent} }}\n\
             @nh,{at},1 0 delete @bit{bit}_{family} {{ {sent} }}"
        )
        .unwrap_or(());
    }
    write!(
        out,
        "update @marked{family} {{ {sent} }}\n\
         update @noted{family} {{ {sent} }}\n}}\n\
         chain restore{family} {{\n{ip} dscp set 0\n"
    )
    .unwrap_or(());
    for bit in BITS {
        writeln!(
            out,
            "{reply} @bit{bit}_{family} {ip} dscp set {ip} dscp | {bit}"
        )
        .unwrap_or(());
    }
    out.push_str("}\n");
}
