//! What Smart Queue makes of the marks, from its settings.
use std::collections::BTreeSet;

use milkflint_sys::uci::{Package, Section};

use super::lan::Ways;

/// The most a line's speed can be set to, kbit/s.
const MOST_KBIT: u64 = 10_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Queue {
    /// Nothing queues the internet connection.
    Off,
    /// CAKE sorts both directions by the marks and puts a download's back
    /// before it queues it. Its download speed, kbit/s.
    Sorted(u64),
    /// CAKE runs with other settings, from LuCI say. Its download speed,
    /// when it shapes that way.
    Unsorted(Option<u64>),
}

impl Queue {
    pub(super) const fn name(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Sorted(_) => "sorted",
            Self::Unsorted(_) => "unsorted",
        }
    }

    pub(super) const fn ways(self) -> Ways {
        match self {
            Self::Sorted(_) => Ways::Queue,
            Self::Off | Self::Unsorted(_) => Ways::Any,
        }
    }

    /// The speed large downloads are measured against, 0 when none is known:
    /// the queue's, or without one the line speed set for the priorities.
    pub(super) fn line(self, milk: &Package) -> Result<u64, &'static str> {
        if let Self::Sorted(kbit) | Self::Unsorted(Some(kbit)) = self {
            return Ok(kbit);
        }
        milk.get("priorities", "line_down").map_or(Ok(0), |v| {
            v.as_str()
                .and_then(speed)
                .ok_or("Check the line speed for large downloads.")
        })
    }

    /// `wans` are the devices with a default route. A queue is looked for by
    /// its name, then by the device saved with the priorities (a PPPoE
    /// change moves the same section from the port to the session), and last
    /// on those: Smart Queue can be set up after the priorities, or in LuCI.
    pub(super) fn read(
        sqm: Option<&Package>,
        milk: &Package,
        wans: &BTreeSet<&str>,
        multi_wan: bool,
    ) -> Self {
        let Some(sqm) = sqm else { return Self::Off };
        // During failover the primary's queue stays enabled in UCI. When
        // only the backup has a default route, that queue can neither sort
        // its packets nor restore their marks. Look for the backup's queue
        // or use LAN restoration. Leave ambiguous multi-path handling to Layout.
        let only = wans.first().filter(|_| multi_wan && wans.len() == 1);
        let enabled = |q: &Section| q.stype == "queue" && q.get_str("enabled") == Some("1");
        let its_own = |q: &Section| q.get_str("interface") == only.copied();
        let has_own = sqm.of_type("queue").any(|(_, q)| enabled(q) && its_own(q));
        // eth1's queue has eth1.35's packets too
        let on_its_port = |q: &Section, wan: &str| {
            q.get_str("interface")
                .and_then(|port| wan.strip_prefix(port))
                .is_some_and(|vlan| vlan.starts_with('.'))
        };
        let on = |q: &&Section| {
            enabled(q) && only.is_none_or(|wan| its_own(q) || (!has_own && on_its_port(q, wan)))
        };
        let named = milk
            .get_str("priorities", "queue")
            .and_then(|name| sqm.section(name))
            .filter(on);
        let queues = || sqm.of_type("queue").map(|(_, q)| q).filter(on);
        let saved = milk.get_str("priorities", "interface");
        let Some(q) = named
            .or_else(|| queues().find(|q| saved.is_some() && q.get_str("interface") == saved))
            .or_else(|| {
                queues().find(|q| q.get_str("interface").is_some_and(|dev| wans.contains(dev)))
            })
            .or_else(|| queues().find(|q| wans.iter().any(|wan| on_its_port(q, wan))))
        else {
            return Self::Off;
        };
        let kbit = q.get_str("download").and_then(speed);
        match kbit {
            Some(kbit) if sorted(q) && milk.get_str("cake", "dscp_restore") == Some("1") => {
                Self::Sorted(kbit)
            }
            _ => Self::Unsorted(kbit),
        }
    }
}

fn speed(text: &str) -> Option<u64> {
    if !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok().filter(|n| (1..=MOST_KBIT).contains(n))
}

/// Whether a queue's CAKE has Diffserv4 both ways and washes downloads,
/// which is where it puts a connection's mark back.
fn sorted(q: &Section) -> bool {
    let options = |key| q.get_str(key).unwrap_or_default().split_ascii_whitespace();
    let diffserv = |key| {
        options(key).rev().find(|k| {
            matches!(
                *k,
                "besteffort" | "precedence" | "diffserv3" | "diffserv4" | "diffserv8"
            )
        }) == Some("diffserv4")
    };
    q.get_str("script") == Some("layer_cake.qos")
        && q.get_str("qdisc") == Some("cake")
        && diffserv("iqdisc_opts")
        && diffserv("eqdisc_opts")
        && q.get_str("squash_ingress") == Some("0")
        && q.get_str("squash_dscp") != Some("0")
        && options("iqdisc_opts")
            .rev()
            .find(|k| matches!(*k, "wash" | "nowash"))
            != Some("nowash")
}
