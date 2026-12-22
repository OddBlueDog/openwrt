//! The page's settings: `milkflint.tailscale`, with what the network config
//! adds to them.
//!
//! The page writes one option or two per block (`share`, `offer_exit`,
//! `accept_routes` …). What a block needs from OpenWrt (zone, forwardings,
//! routing rules) the page writes itself, as plain firewall and network
//! config; this reads the rest, what Tailscale has to be told.
//!
//! The networks to share are kept by name, not by address, so a home network
//! moved to another address is advertised where it is now.

use std::net::IpAddr;

use milkflint_sys::uci::{Package, UciValue, as_list, values};

/// The section of `/etc/config/milkflint`.
pub const SECTION: &str = "tailscale";

/// Which exit node the router uses.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum ExitNode {
    /// None: the internet as always.
    #[default]
    None,
    /// Tailscale's pick (`auto:any`).
    Auto,
    /// The one at this tailnet address.
    At(IpAddr),
}

impl ExitNode {
    /// From `option exit_node`: `auto`, or a tailnet address.
    fn parse(v: Option<&str>) -> Self {
        match v.map(str::trim) {
            Some("auto") => Self::Auto,
            Some(a) => a.parse().map_or(Self::None, Self::At),
            None => Self::None,
        }
    }

    /// As `--exit-node` takes it (empty: none).
    pub fn arg(&self) -> String {
        match self {
            Self::None => String::new(),
            Self::Auto => "auto:any".to_owned(),
            Self::At(a) => a.to_string(),
        }
    }
}

/// Whose control server the router signs in to.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum ControlServer {
    /// Tailscale's.
    #[default]
    Tailscales,
    /// One of the user's, at this address.
    Own(String),
    /// One is set, and it's no address Tailscale takes. Kept apart from
    /// none: signing in to Tailscale's instead isn't what was asked for.
    Unusable,
}

impl ControlServer {
    /// From `option login_server`.
    fn parse(v: Option<&str>) -> Self {
        let Some(v) = v.map(str::trim).filter(|v| !v.is_empty()) else {
            return Self::Tailscales;
        };
        server_address(v).map_or(Self::Unusable, Self::Own)
    }
}

/// What Tailscale is to be told.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "a switch each, as the page has them"
)]
pub struct Settings {
    /// It's turned on, and the router isn't an access point.
    pub wanted: bool,
    /// The page has never been used: Tailscale, if it runs, was set up by
    /// hand, and is left alone.
    pub untouched: bool,
    /// The router's name in the tailnet (empty: its own host name).
    pub hostname: String,
    /// Where it signs in.
    pub login_server: ControlServer,
    /// The ranges devices in the tailnet reach through this router, each
    /// once, in order.
    pub routes: Vec<String>,
    /// Devices in the tailnet may use this router as an exit node.
    pub offer_exit: bool,
    /// Tailscale answers SSH at the router's tailnet address.
    pub ssh: bool,
    /// Other routers' networks are reached through the tailnet.
    pub accept_routes: bool,
    /// The exit node in use.
    pub exit_node: ExitNode,
    /// Devices at home find the tailnet's by name.
    pub names: bool,
}

/// UCI's true.
fn on(v: Option<&str>) -> bool {
    matches!(v, Some("1" | "yes" | "on" | "true" | "enabled"))
}

/// A control server's address as `--login-server` takes it: `http://` or
/// `https://` with a host, nothing a program could read as more arguments.
fn server_address(v: &str) -> Option<String> {
    let url = v.trim_end_matches('/');
    let host = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))?;
    (!host.is_empty() && url.len() <= 255 && url.bytes().all(|b| b.is_ascii_graphic()))
        .then(|| url.to_owned())
}

/// A name the tailnet takes (`dnsname.ValidHostname`): labels of letters,
/// digits and inner hyphens. Anything else counts as none set.
fn hostname(v: &str) -> String {
    let name = v.trim();
    let label = |l: &str| {
        !l.is_empty()
            && l.len() <= 63
            && !l.starts_with('-')
            && !l.ends_with('-')
            && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    };
    if name.len() <= 253 && name.split('.').all(label) {
        name.to_owned()
    } else {
        String::new()
    }
}

/// `address` with its host bits cleared: `192.168.1.1`, 24 →
/// `192.168.1.0/24`. `None` for a prefix longer than the address.
pub fn network(address: IpAddr, prefix: u32) -> Option<String> {
    match address {
        IpAddr::V4(a) => {
            let host = 32_u32.checked_sub(prefix)?;
            let mask = u32::MAX.checked_shl(host).unwrap_or(0);
            let net = std::net::Ipv4Addr::from_bits(a.to_bits() & mask);
            Some(format!("{net}/{prefix}"))
        }
        IpAddr::V6(a) => {
            let host = 128_u32.checked_sub(prefix)?;
            let mask = u128::MAX.checked_shl(host).unwrap_or(0);
            let net = std::net::Ipv6Addr::from_bits(a.to_bits() & mask);
            Some(format!("{net}/{prefix}"))
        }
    }
}

/// `192.168.8.0/24`, `192.168.8.20` or `fd00::/64` as a range Tailscale
/// takes (it refuses one with host bits set). Everything (`/0`) is the exit
/// node's to offer, so it isn't a range to share.
pub fn range(v: &str) -> Option<String> {
    let text = v.trim();
    let (addr, prefix) = if let Some((a, p)) = text.split_once('/') {
        (a.parse::<IpAddr>().ok()?, p.parse::<u32>().ok()?)
    } else {
        let a = text.parse::<IpAddr>().ok()?;
        (a, if a.is_ipv4() { 32 } else { 128 })
    };
    if prefix == 0 {
        return None;
    }
    network(addr, prefix)
}

/// A netmask's prefix length, written either way netifd takes it
/// (`255.255.255.0` or `24`); `None` for one with a hole in it.
fn mask_prefix(mask: &str) -> Option<u32> {
    let mask = mask.trim();
    if let Ok(prefix) = mask.parse::<u32>() {
        return (prefix <= 32).then_some(prefix);
    }
    let bits = mask.parse::<std::net::Ipv4Addr>().ok()?.to_bits();
    (bits.leading_ones() == bits.count_ones()).then(|| bits.count_ones())
}

/// The IPv4 range of `network.<name>`: its first address
/// (`192.168.1.1/24`, or with a netmask of its own).
fn interface_range(net: &Package, name: &str) -> Option<String> {
    let first = values(net.get(name, "ipaddr")).into_iter().next()?;
    if first.contains('/') {
        return range(&first);
    }
    let address = first.trim().parse::<IpAddr>().ok()?;
    let prefix = net
        .get_str(name, "netmask")
        .map_or(Some(24), mask_prefix)
        .filter(|p| *p > 0)?;
    network(address, prefix)
}

impl Settings {
    /// From `/etc/config/milkflint` and `/etc/config/network`.
    pub fn read(milkflint: Option<&Package>, net: Option<&Package>) -> Self {
        let text = |o: &str| milkflint.and_then(|m| m.get_str(SECTION, o));
        let list = |o: &str| as_list(milkflint.and_then(|m| m.get(SECTION, o)));
        let access_point = milkflint
            .and_then(|m| m.get("mode", "mode"))
            .and_then(UciValue::as_str)
            == Some("ap");

        let mut routes: Vec<String> = Vec::new();
        if on(text("share")) {
            let networks = list("share_net")
                .into_iter()
                .filter_map(|n| net.and_then(|p| interface_range(p, &n)));
            let ranges = list("share_range").into_iter().filter_map(|r| range(&r));
            for r in networks.chain(ranges) {
                if !routes.contains(&r) {
                    routes.push(r);
                }
            }
        }
        let exit_node = if on(text("use_exit")) {
            ExitNode::parse(text("exit_node"))
        } else {
            ExitNode::None
        };
        Self {
            wanted: on(text("enabled")) && !access_point,
            untouched: text("enabled").is_none(),
            hostname: text("hostname").map_or_else(String::new, hostname),
            login_server: ControlServer::parse(text("login_server")),
            routes,
            // Tailscale refuses both at once; the page does too
            offer_exit: on(text("offer_exit")) && exit_node == ExitNode::None,
            ssh: on(text("ssh")),
            accept_routes: on(text("accept_routes")),
            exit_node,
            names: on(text("names")),
        }
    }

    /// The settings as Tailscale's flags, for `tailscale set` and `tailscale
    /// up`: all of them each time, so a run puts every one in place.
    ///
    /// The last three are the router's own, never a setting:
    ///
    /// - the firewall is fw4's, from the page's own sections, so Tailscale
    ///   leaves it alone;
    /// - `/etc/resolv.conf` stays dnsmasq's: the tailnet's names reach it
    ///   through a forward of their own ([`super::names`]);
    /// - with an exit node in use, the home network still is reached
    ///   directly: without this, Tailscale would send it down the tunnel and
    ///   the router's own page would be gone. (`tailscale up` refuses it
    ///   without an exit node.)
    pub fn flags(&self) -> Vec<String> {
        let through_exit = self.exit_node != ExitNode::None;
        vec![
            format!("--hostname={}", self.hostname),
            format!("--advertise-routes={}", self.routes.join(",")),
            format!("--advertise-exit-node={}", self.offer_exit),
            format!("--accept-routes={}", self.accept_routes),
            format!("--exit-node={}", self.exit_node.arg()),
            format!("--ssh={}", self.ssh),
            "--netfilter-mode=off".to_owned(),
            "--accept-dns=false".to_owned(),
            format!("--exit-node-allow-lan-access={through_exit}"),
        ]
    }
}

#[cfg(test)]
#[allow(
    clippy::panic_in_result_fn,
    clippy::let_underscore_must_use,
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    clippy::unwrap_used,
    clippy::indexing_slicing,
    reason = "tests"
)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    const NETWORK: &str = "config interface 'lan'\n\toption ipaddr '192.168.1.1'\n\toption netmask '255.255.255.0'\n\
         config interface 'guest'\n\tlist ipaddr '192.168.9.1/26'\n\
         config interface 'net1'\n\toption ipaddr '10.4.0.1'\n\
         config interface 'net2'\n\toption ipaddr '10.6.0.1'\n\toption netmask '25'\n\
         config interface 'odd'\n\toption ipaddr '10.5.0.1'\n\toption netmask '255.0.255.0'\n\
         config interface 'wan'\n\toption proto 'dhcp'\n";

    fn read(options: &str) -> Settings {
        let m = Package::parse(
            "milkflint",
            &format!("config tailscale 'tailscale'\n{options}"),
        )
        .unwrap();
        let n = Package::parse("network", NETWORK).unwrap();
        Settings::read(Some(&m), Some(&n))
    }

    #[test]
    fn nothing_set_is_all_off() {
        let nothing = Settings {
            untouched: true,
            ..Settings::default()
        };
        assert_eq!(Settings::read(None, None), nothing);
        assert_eq!(read(""), nothing);
        assert_eq!(read("\toption enabled '0'\n"), Settings::default());
    }

    #[test]
    fn networks_are_shared_where_they_are_now() {
        let s = read(
            "\toption share '1'\n\tlist share_net 'lan'\n\tlist share_net 'guest'\n\tlist share_net 'net1'\n\
             \tlist share_net 'net2'\n\tlist share_net 'odd'\n\tlist share_net 'wan'\n\tlist share_net 'gone'\n\
             \tlist share_range '192.168.100.7/24'\n\tlist share_range '192.168.1.0/24'\n\
             \tlist share_range '10.9.9.9'\n\tlist share_range 'nonsense'\n",
        );
        assert_eq!(
            s.routes,
            [
                "192.168.1.0/24",
                "192.168.9.0/26",
                "10.4.0.0/24",
                "10.6.0.0/25",
                "192.168.100.0/24",
                "10.9.9.9/32"
            ]
        );
    }

    #[test]
    fn sharing_off_shares_nothing() {
        let s =
            read("\toption share '0'\n\tlist share_net 'lan'\n\tlist share_range '10.0.0.0/8'\n");
        assert_eq!(s.routes, Vec::<String>::new());
    }

    #[test]
    fn an_exit_node_in_use_isnt_offered_too() {
        let s = read(
            "\toption offer_exit '1'\n\toption use_exit '1'\n\toption exit_node '100.64.0.7'\n",
        );
        assert_eq!(s.exit_node, ExitNode::At("100.64.0.7".parse().unwrap()));
        assert!(!s.offer_exit);
        // its block off, the node picked is kept for later but not used
        let s = read(
            "\toption offer_exit '1'\n\toption use_exit '0'\n\toption exit_node '100.64.0.7'\n",
        );
        assert_eq!(s.exit_node, ExitNode::None);
        assert!(s.offer_exit);
        // on with nothing picked, or something that isn't an address
        for picked in ["", "\toption exit_node '--ssh'\n"] {
            let s = read(&format!("\toption use_exit '1'\n{picked}"));
            assert_eq!(s.exit_node, ExitNode::None);
        }
        assert_eq!(
            read("\toption use_exit '1'\n\toption exit_node 'auto'\n")
                .exit_node
                .arg(),
            "auto:any"
        );
    }

    #[test]
    fn an_access_point_runs_none_of_it() {
        let m = Package::parse(
            "milkflint",
            "config mode 'mode'\n\toption mode 'ap'\nconfig tailscale 'tailscale'\n\toption enabled '1'\n",
        )
        .unwrap();
        assert!(!Settings::read(Some(&m), None).wanted);
        assert!(read("\toption enabled '1'\n").wanted);
    }

    #[test]
    fn a_control_server_is_tailscales_an_address_or_unusable() {
        let server = |v: &str| read(&format!("\toption login_server '{v}'\n")).login_server;
        let own = |v: &str| ControlServer::Own(v.to_owned());
        assert_eq!(read("").login_server, ControlServer::Tailscales);
        assert_eq!(server(" "), ControlServer::Tailscales);
        assert_eq!(
            server(" https://hs.example.com:8443/ "),
            own("https://hs.example.com:8443")
        );
        assert_eq!(
            server("http://192.168.1.9:8080"),
            own("http://192.168.1.9:8080")
        );
        let long = format!("https://{}.example.com", "a".repeat(255));
        for bad in [
            "hs.example.com",
            "https://",
            "https:///",
            "https://a b",
            "file:///etc/passwd",
            &long,
        ] {
            assert_eq!(server(bad), ControlServer::Unusable, "{bad}");
        }
    }

    #[test]
    fn a_name_tailscale_would_refuse_is_no_name() {
        let named = |n: &str| read(&format!("\toption hostname '{n}'\n")).hostname;
        assert_eq!(named("home-router"), "home-router");
        assert_eq!(named("home.router"), "home.router");
        for bad in ["-home", "home-", "my home", "a..b", "caf\u{e9}"] {
            assert_eq!(named(bad), "", "{bad}");
        }
    }

    #[test]
    fn every_flag_every_time() {
        assert_eq!(
            read(
                "\toption enabled '1'\n\toption hostname 'home'\n\toption share '1'\n\tlist share_net 'lan'\n\
                 \tlist share_net 'guest'\n\toption offer_exit '1'\n\toption ssh '1'\n\toption accept_routes '1'\n"
            )
            .flags(),
            [
                "--hostname=home",
                "--advertise-routes=192.168.1.0/24,192.168.9.0/26",
                "--advertise-exit-node=true",
                "--accept-routes=true",
                "--exit-node=",
                "--ssh=true",
                "--netfilter-mode=off",
                "--accept-dns=false",
                "--exit-node-allow-lan-access=false",
            ]
        );
        let through = read("\toption use_exit '1'\n\toption exit_node 'auto'\n").flags();
        assert!(through.contains(&"--exit-node=auto:any".to_owned()));
        assert!(through.contains(&"--exit-node-allow-lan-access=true".to_owned()));
        // turned off is said too, so nothing of an earlier setting stays
        let off = Settings::default().flags();
        assert!(off.contains(&"--advertise-routes=".to_owned()));
        assert!(off.contains(&"--ssh=false".to_owned()));
        assert_eq!(off.len(), 9);
    }

    #[test]
    fn everything_isnt_a_range_to_share() {
        assert_eq!(range("0.0.0.0/0"), None);
        assert_eq!(range("::/0"), None);
        assert_eq!(range("10.0.0.0/33"), None);
        assert_eq!(range("fd00::1/64").as_deref(), Some("fd00::/64"));
        assert_eq!(range("fd00::1").as_deref(), Some("fd00::1/128"));
    }

    proptest! {
        /// Whatever is typed, a range that gets through has no host bits and
        /// reads back as itself (Tailscale refuses any other).
        #[test]
        fn a_range_is_its_own_network(a in any::<u32>(), p in 1_u32..=32) {
            let typed = format!("{}/{p}", std::net::Ipv4Addr::from_bits(a));
            let r = range(&typed).unwrap();
            let again = range(&r);
            prop_assert_eq!(again, Some(r));
        }

        #[test]
        fn no_text_breaks_the_readers(s in "\\PC{0,40}") {
            let _ = range(&s);
            let _ = ControlServer::parse(Some(&s));
            prop_assert!(!hostname(&s).contains(' '));
        }
    }
}
