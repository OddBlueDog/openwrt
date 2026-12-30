//! Which lines to shape: sqm's queues turned on with varying speed.
//!
//! A queue's `download` and `upload` are its typical speeds (what
//! sqm itself starts it at); the rest are these options of the queue's, in
//! kbit/s and ms.

use std::net::Ipv4Addr;
use std::time::Duration;

use milkflint_sys::uci::{Package, Section, values};

use super::model::{Bounds, Pair, QUORUM};

/// The added delay that counts, unless set.
const DELAY_MS: u64 = 15;
/// The reflectors asked, unless set: public resolvers of three operators,
/// two addresses each.
pub const REFLECTORS: [Ipv4Addr; 6] = [
    Ipv4Addr::new(1, 1, 1, 1),
    Ipv4Addr::new(1, 0, 0, 1),
    Ipv4Addr::new(9, 9, 9, 9),
    Ipv4Addr::new(149, 112, 112, 112),
    Ipv4Addr::new(8, 8, 8, 8),
    Ipv4Addr::new(8, 8, 4, 4),
];
/// The most reflectors taken.
const MOST: usize = 16;

/// A line to shape.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    /// The queue's device: the uploads' CAKE. The downloads' is on its ifb.
    pub device: String,
    /// `None`: this direction isn't shaped, or its speeds make no sense.
    pub bounds: Pair<Option<Bounds>>,
    pub threshold: Duration,
    pub reflectors: Vec<Ipv4Addr>,
}

/// sqm's download device for a queue on `device`: `ifb4` and its name, cut
/// to the 15 characters a name may have.
pub fn ifb(device: &str) -> String {
    format!("ifb4{device}").chars().take(15).collect()
}

fn number<T: std::str::FromStr>(queue: &Section, option: &str) -> Option<T> {
    queue.get_str(option)?.parse().ok()
}

fn bounds(queue: &Section, direction: &str) -> Option<Bounds> {
    Bounds::new(
        number(queue, &format!("autorate_{direction}_min"))?,
        number(queue, direction)?,
        number(queue, &format!("autorate_{direction}_max"))?,
    )
}

fn reflectors(queue: &Section) -> Vec<Ipv4Addr> {
    let mut all: Vec<Ipv4Addr> = Vec::new();
    for text in values(queue.get("autorate_reflector")) {
        if let Ok(a) = text.parse::<Ipv4Addr>()
            && !(a.is_unspecified() || a.is_multicast() || a.is_broadcast())
            && !all.contains(&a)
            && all.len() < MOST
        {
            all.push(a);
        }
    }
    // too few to ever agree: the usual ones
    if all.len() < QUORUM {
        all = REFLECTORS.to_vec();
    }
    all
}

/// The lines of sqm's config to shape.
pub fn lines(sqm: &Package) -> Vec<Line> {
    sqm.of_type("queue")
        .filter(|(_, q)| q.get_str("enabled") == Some("1") && q.get_str("autorate") == Some("1"))
        .filter_map(|(_, q)| {
            let device = q.get_str("interface").filter(|d| !d.is_empty())?;
            let line = Line {
                device: device.to_owned(),
                bounds: Pair {
                    down: bounds(q, "download"),
                    up: bounds(q, "upload"),
                },
                threshold: Duration::from_millis(
                    number(q, "autorate_delay")
                        .filter(|ms| (1..=1000).contains(ms))
                        .unwrap_or(DELAY_MS),
                ),
                reflectors: reflectors(q),
            };
            (line.bounds.down.is_some() || line.bounds.up.is_some()).then_some(line)
        })
        .collect()
}

/// The speeds sqm starts the queue on `device` at, kbit/s: what it goes back
/// to when nothing varies it.
pub fn configured(sqm: &Package, device: &str) -> Pair<Option<u32>> {
    let queue = sqm
        .of_type("queue")
        .map(|(_, q)| q)
        .find(|q| q.get_str("enabled") == Some("1") && q.get_str("interface") == Some(device));
    let speed = |option| {
        queue
            .and_then(|q| number::<u32>(q, option))
            .filter(|k| *k > 0)
    };
    Pair {
        down: speed("download"),
        up: speed("upload"),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    fn sqm(text: &str) -> Package {
        Package::parse("sqm", text).unwrap()
    }

    const QUEUE: &str = "
config queue 'eth1'
	option interface 'eth1'
	option enabled '1'
	option download '80000'
	option upload '20000'
	option autorate '1'
	option autorate_download_min '20000'
	option autorate_download_max '200000'
	option autorate_upload_min '5000'
	option autorate_upload_max '40000'
";

    #[test]
    fn reads_a_queue_with_its_defaults() {
        let found = lines(&sqm(QUEUE));
        assert_eq!(
            found,
            [Line {
                device: "eth1".to_owned(),
                bounds: Pair {
                    down: Bounds::new(20_000, 80_000, 200_000),
                    up: Bounds::new(5_000, 20_000, 40_000),
                },
                threshold: Duration::from_millis(15),
                reflectors: REFLECTORS.to_vec(),
            }]
        );
        assert_eq!(
            configured(&sqm(QUEUE), "eth1"),
            Pair {
                down: Some(80_000),
                up: Some(20_000)
            }
        );
        assert_eq!(configured(&sqm(QUEUE), "eth2"), Pair::default());
    }

    #[test]
    fn takes_its_own_delay_and_reflectors() {
        let text = format!(
            "{QUEUE}\toption autorate_delay '25'\n\tlist autorate_reflector '10.0.0.1'\n\
             \tlist autorate_reflector 'example.org'\n\tlist autorate_reflector '224.0.0.1'\n\
             \tlist autorate_reflector '10.0.0.1'\n\tlist autorate_reflector '10.0.0.2'\n"
        );
        let line = &lines(&sqm(&text))[0];
        assert_eq!(line.threshold, Duration::from_millis(25));
        assert_eq!(
            line.reflectors,
            [Ipv4Addr::new(10, 0, 0, 1), Ipv4Addr::new(10, 0, 0, 2)]
        );
        // one alone can never agree with another
        let one =
            format!("{QUEUE}\tlist autorate_reflector '10.0.0.1'\n\toption autorate_delay '0'\n");
        let alone = &lines(&sqm(&one))[0];
        assert_eq!(
            (alone.reflectors.len(), alone.threshold.as_millis()),
            (6, 15)
        );
    }

    #[test]
    fn fixed_speed_off_and_nonsense_are_left_alone() {
        for (from, to) in [
            ("option autorate '1'", "option autorate '0'"),
            ("option enabled '1'", "option enabled '0'"),
            ("option interface 'eth1'", "option interface ''"),
        ] {
            assert_eq!(lines(&sqm(&QUEUE.replace(from, to))), [], "{to}");
        }
        // a direction whose speeds are out of order isn't varied; the other is
        let line = &lines(&sqm(&QUEUE.replace(
            "'20000'\n\toption autorate_download_max",
            "'90000'\n\toption autorate_download_max",
        )))[0];
        assert_eq!(line.bounds.down, None);
        assert!(line.bounds.up.is_some());
        let off = QUEUE
            .replace("download '80000'", "download '0'")
            .replace("upload '20000'", "upload '0'");
        assert_eq!(lines(&sqm(&off)), []);
    }

    #[test]
    fn names_the_download_s_device() {
        assert_eq!(ifb("eth1"), "ifb4eth1");
        assert_eq!(ifb("pppoe-wan"), "ifb4pppoe-wan");
        assert_eq!(ifb("pppoe-internet1"), "ifb4pppoe-inter");
    }
}
