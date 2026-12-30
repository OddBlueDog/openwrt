//! Feature "mdns": discovery between subnets.
//!
//! Multicast DNS (RFC 6762) never leaves its subnet, so a phone on the main
//! network doesn't find a speaker or printer on another. This reflector
//! passes it between the two ends of each pair set up in
//! `/etc/config/milkflint`, and nowhere else:
//!
//! ```text
//! config mdns 'mdns'
//!     option enabled '1'
//! config mdns_link 'mdns_net1'
//!     list network 'lan'
//!     list network 'net1'
//!     option services 'common'        # or 'all', or 'custom' with:
//!     list service '_ipp._tcp'
//! ```
//!
//! It reads packets from any device on a subnet that may be kept apart, so
//! it forwards none of their bytes as they came: each message is read in
//! full ([`packet`]), cut to what may cross ([`cross`]) and written afresh.
//! It runs as nobody, and only while there's a pair to serve: its init asks
//! `plan` for the pairs and hands them to `run`, so it reads no file.
//!
//! ```text
//! mdns-reflector plan           print a line per pair; exit 1 with none
//! mdns-reflector run <pair>...  the reflector (procd's instance)
//! ```

pub mod cross;
pub mod guard;
pub mod model;
pub mod packet;
pub mod reflector;
pub mod service;

use std::ffi::OsString;
use std::io::{self, Write};

use milkflint_sys::{Root, SystemClock, uci};

use model::Link;
use reflector::Reflector;

/// `mdns-reflector plan`: the pairs to serve, one a line, as `run` takes
/// them. Exit 0 with any, 1 with none (off, access point mode, no pair).
pub fn plan_main() -> u8 {
    plan(&Root::system(), &mut io::stdout().lock())
}

fn plan(root: &Root, out: &mut dyn Write) -> u8 {
    let load = |name| uci::load(root, name);
    let links = model::plan(load("milkflint").as_ref(), load("network").as_ref());
    for link in &links {
        if writeln!(out, "{}", link.to_arg()).is_err() {
            return 1;
        }
    }
    u8::from(links.is_empty())
}

/// The reflector for the pairs in `args` (`run <pair>...`), until `stop`.
pub async fn run(args: &[OsString], stop: impl Future<Output = ()> + Send) -> u8 {
    let links: Option<Vec<Link>> = match args.split_first() {
        Some((verb, pairs)) if verb == "run" && !pairs.is_empty() => pairs
            .iter()
            .map(|a| a.to_str().and_then(Link::from_arg))
            .collect(),
        _ => None,
    };
    let Some(links) = links else {
        tracing::error!("usage: mdns-reflector plan | run <pair>...");
        return 2;
    };
    service::run(Reflector::new(&links), service::System, SystemClock, stop).await;
    0
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "tests")]
mod tests {
    use super::*;
    use crate::tests::write;

    #[test]
    fn the_init_gets_a_line_for_each_pair() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        let lines = |out: &mut dyn Write| plan(&root, out);
        let mut out = Vec::new();
        assert_eq!((lines(&mut out), out.as_slice()), (1, b"".as_slice()));

        write(
            &root,
            "/etc/config/network",
            "config interface 'lan'\n\toption device 'br-lan'\n\
             config interface 'net1'\n\toption device 'br-lan.20'\n",
        );
        let on = "config mdns 'mdns'\n\toption enabled '1'\n\
                  config mdns_link 'mdns_net1'\n\tlist network 'lan'\n\tlist network 'net1'\n";
        write(&root, "/etc/config/milkflint", on);
        assert_eq!(lines(&mut out), 0);
        let text = String::from_utf8(out).unwrap();
        assert_eq!(text.lines().count(), 1, "{text}");
        assert!(
            Link::from_arg(text.trim_end()).is_some(),
            "as `run` takes it"
        );
        assert!(text.contains("br-lan.20"), "{text}");
        // procd's pipe closed: not a plan to start the reflector on
        assert_eq!(lines(&mut [0_u8; 3].as_mut_slice()), 1);
    }

    #[tokio::test]
    async fn runs_only_for_pairs() {
        let at_once = || std::future::ready(());
        for bad in [vec![], vec!["run"], vec!["plan"], vec!["run", "not a pair"]] {
            let args: Vec<OsString> = bad.iter().map(OsString::from).collect();
            assert_eq!(run(&args, at_once()).await, 2, "{bad:?}");
        }
        // two networks this machine hasn't: nothing to join, until it's stopped
        let args = ["run", "mf-none0,mf-none1,all"].map(OsString::from);
        assert_eq!(run(&args, at_once()).await, 0);
    }

    #[test]
    fn no_settings_no_reflector() {
        // this machine has none of the router's
        assert_eq!(plan_main(), 1);
    }
}
