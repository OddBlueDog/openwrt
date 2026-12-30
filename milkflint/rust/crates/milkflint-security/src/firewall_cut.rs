//! Cutting established and flow-offloaded connections when firewall or VLAN
//! policies tighten.
//!
//! `fw4` reloads replace the nftables ruleset, but packets on already
//! established (and especially software-offloaded `[OFFLOAD]`) flows bypass
//! the `forward` hook through `ct state established,related accept` or the
//! nftables flowtable. Writing an endpoint IP to `/proc/net/nf_conntrack` on
//! OpenWrt evicts both the conntrack entry and its flowtable entry so the very
//! next packet is evaluated against the new rules.
//!
//! Invoked by `/etc/init.d/milkflint-firewall` on boot (`init`, snapshots only)
//! and on `firewall` config reloads (diffs against the previous snapshot and
//! cuts only forwarded flows newly disallowed by restrictive changes).
//! Router-local sessions (SSH, web UI, DNS, tunnel outer sockets) are never
//! treated as forwarded flows and router IPs are never written to conntrack.

mod flows;
mod policy;

use std::ffi::OsString;
use std::fs;
use std::path::Path;
use std::time::{Duration, Instant, UNIX_EPOCH};

use milkflint_core::fs::FileLock;
use milkflint_sys::Root;
use milkflint_sys::conntrack::{Live, cut};
use milkflint_sys::netlink;
use milkflint_sys::uci::Uci;

use flows::{ZoneMap, targets_to_cut};
pub(crate) use policy::Family;
use policy::{PolicySnapshot, diff_restrictions, snapshot_from_firewall, zones_then_and_now};

const RUN_DIR: &str = "/var/run/milkflint";
const STATE_FILE: &str = "/var/run/milkflint/firewall-policy.json";
const LOCK_FILE: &str = "/var/run/milkflint/firewall-cut.lock";
const FW4_STATE: &str = "/var/run/fw4.state";
const FW4_BIN: &str = "/sbin/fw4";
const FW4_CFG: &str = "/etc/config/firewall";
const FW4_LOCKS: &[&str] = &[
    "/var/run/fw4.lock",
    "/var/lock/fw4.lock",
    "/var/lock/procd_firewall.lock",
];
/// How long fw4 may take to load a config that was just saved: its reload
/// waits in procd's queue behind the network's.
pub(crate) const FW4_WAIT_MAX: Duration = Duration::from_secs(15);
const FW4_SETTLE_ALREADY_DONE: Duration = Duration::from_millis(600);
const FW4_SETTLE_SAME_SECOND: Duration = Duration::from_millis(1500);
const FW4_WAIT_STEP: Duration = Duration::from_millis(50);
const ONE_SECOND_NS: u128 = 1_000_000_000;

fn mtime_ns(path: &Path) -> Option<u128> {
    let modified = fs::metadata(path).and_then(|m| m.modified()).ok()?;
    let since = modified.duration_since(UNIX_EPOCH).ok()?;
    Some(since.as_nanos())
}

/// Whether `state_ns` is unambiguously after `cfg_ns`, accounting for
/// 1-second-granularity filesystems (such as 128-byte-inode ext4 or JFFS2)
/// where `cfg_ns` has `nsec == 0` and may be truncated down by up to 1 s.
fn state_strictly_after_cfg(state_ns: u128, cfg_ns: Option<u128>) -> bool {
    cfg_ns.is_none_or(|c| {
        let coarse_cfg = c.is_multiple_of(ONE_SECOND_NS);
        let spare = if coarse_cfg { ONE_SECOND_NS } else { 0 };
        state_ns >= c.saturating_add(spare)
    })
}

/// fw4 watched until it has loaded the config as it is now.
struct Fw4Load<'a> {
    root: &'a Root,
    prev_mtime_ns: Option<u128>,
    cfg_mtime: Option<u128>,
    initial_state: Option<u128>,
    start: Instant,
    max: Duration,
}

impl<'a> Fw4Load<'a> {
    fn new(root: &'a Root, prev_mtime_ns: Option<u128>, max: Duration) -> Self {
        Self {
            root,
            prev_mtime_ns,
            cfg_mtime: mtime_ns(&root.path(FW4_CFG)),
            initial_state: mtime_ns(&root.path(FW4_STATE)),
            // A clock correction while installing a schedule mustn't extend the wait.
            start: Instant::now(),
            max,
        }
    }

    /// Whether it has: `None` while that isn't known and there is time left.
    fn look(&self) -> Option<bool> {
        let root = self.root;
        let has_fw4 = self.initial_state.is_some()
            || root.path(FW4_BIN).exists()
            || FW4_LOCKS.iter().any(|lock| root.path(lock).exists());
        if !has_fw4 {
            return Some(true);
        }
        let locked = FW4_LOCKS
            .iter()
            .any(|lock| FileLock::held(&root.path(lock)));
        // fw4 deletes /var/run/fw4.state at the start of `fw4 reload` and
        // recreates it before releasing /var/run/fw4.lock; treat a missing
        // state file as reload-in-progress rather than done.
        let state_mtime = mtime_ns(&root.path(FW4_STATE));
        let elapsed = self.start.elapsed();
        if !locked && let Some(s) = state_mtime {
            // Fast path: we observed fw4 rewrite /var/run/fw4.state while watching.
            if state_mtime != self.initial_state {
                return Some(true);
            }
            // Already-finished path: fw4 finished before firewall-cut started.
            let changed_since_prev =
                self.prev_mtime_ns.is_none() || state_mtime != self.prev_mtime_ns;
            if changed_since_prev
                && state_strictly_after_cfg(s, self.cfg_mtime)
                && elapsed >= FW4_SETTLE_ALREADY_DONE
            {
                return Some(true);
            }
            // Written in the same second, which came first isn't known. A state
            // from before the config, or the last reload's own, has the old
            // rules: the reload is to come.
            if changed_since_prev
                && elapsed >= FW4_SETTLE_SAME_SECOND
                && self.cfg_mtime.is_none_or(|c| s >= c)
            {
                return Some(true);
            }
        }
        (elapsed >= self.max).then_some(false)
    }
}

/// Waits, `max` at most, until fw4 has loaded the config as it is now;
/// whether it has.
fn wait_for_fw4(root: &Root, prev_fw4_mtime_ns: Option<u128>, max: Duration) -> bool {
    let load = Fw4Load::new(root, prev_fw4_mtime_ns, max);
    loop {
        if let Some(loaded) = load.look() {
            return loaded;
        }
        std::thread::sleep(FW4_WAIT_STEP);
    }
}

/// [`wait_for_fw4`] for a service, which can be stopped meanwhile.
pub(crate) async fn fw4_loaded(root: &Root, max: Duration) -> bool {
    let load = Fw4Load::new(root, None, max);
    loop {
        if let Some(loaded) = load.look() {
            return loaded;
        }
        tokio::time::sleep(FW4_WAIT_STEP).await;
    }
}

fn save_snapshot(root: &Root, snap: &PolicySnapshot) {
    let text = serde_json::to_vec(snap);
    drop(text.map(|text| root.write_atomic(STATE_FILE, &text, 0o600)));
}

fn load_snapshot(root: &Root) -> Option<PolicySnapshot> {
    serde_json::from_str(&root.read(STATE_FILE).ok()??).ok()
}

/// Core runner parameterized on [`Root`], how long to wait for fw4 and the
/// live network, which is read after the wait: a tunnel turned on by the same
/// save has its address by then.
pub fn run_with(
    root: &Root,
    init_only: bool,
    max_wait: Duration,
    live: impl FnOnce() -> Live,
) -> usize {
    root.mkdir_all(RUN_DIR);
    let _guard = FileLock::acquire(&root.path(LOCK_FILE)).ok();

    let uci = Uci::new(root.clone());
    // fw4 takes one that can't be read for an empty one: it lets nothing new
    // through. What changed is seen once it can be, against the same snapshot
    let Ok(fw) = uci.load("firewall") else {
        return 0;
    };
    let curr_mtime = mtime_ns(&root.path(FW4_STATE));
    let mut curr = snapshot_from_firewall(fw.as_ref(), curr_mtime);

    // with nothing to compare, nothing is blocked anew
    let prev = load_snapshot(root).filter(|_| !init_only);
    let prev = prev.unwrap_or_else(|| curr.clone());
    let restrictions = diff_restrictions(&prev, &curr);
    if restrictions.is_empty() {
        save_snapshot(root, &curr);
        return 0;
    }

    // A connection cut under the old rules starts again under them. The
    // snapshot stays as it was, so the next reload cuts it.
    if !wait_for_fw4(root, prev.fw4_state_mtime_ns, max_wait) {
        return 0;
    }
    curr.fw4_state_mtime_ns = mtime_ns(&root.path(FW4_STATE));

    let live = live();
    let net = uci.load("network").ok().flatten();
    let zones = ZoneMap::build(
        &zones_then_and_now(&prev, &curr),
        net.as_ref(),
        &live.addresses,
        &netlink::ifnames(root),
    );
    let conntrack_text = root.read_or_empty("/proc/net/nf_conntrack");
    let targets = targets_to_cut(&restrictions, &conntrack_text, &zones, root, &live);
    let cut_count = cut(root, &targets);
    save_snapshot(root, &curr);
    cut_count
}

/// CLI entrypoint for `/usr/libexec/milkflint/firewall-cut [init]`.
pub fn main(args: &[OsString]) -> u8 {
    let init_only = args.first().is_some_and(|a| a == "init");
    let root = Root::system();
    let _cut = run_with(&root, init_only, FW4_WAIT_MAX, || Live::read(&root));
    0
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::let_underscore_must_use,
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    reason = "tests"
)]
mod tests {
    use std::collections::{BTreeSet, HashMap};
    use std::net::Ipv6Addr;
    use std::time::SystemTime;

    use milkflint_sys::netlink::{AF_INET, AF_INET6, Address, Neighbor};
    use milkflint_sys::uci::Package;
    use tempfile::tempdir;

    use super::flows::parse_conntrack_line;
    use super::policy::{ForwardRule, Policy};
    use super::*;

    const BASE_NET: &str = "\
config interface 'lan'
\toption device 'br-lan.1'
\toption proto 'static'
\toption ipaddr '192.168.1.1/24'
config interface 'net3'
\toption device 'br-net3'
\toption proto 'static'
\toption ipaddr '192.168.40.1/24'
config interface 'wan'
\toption device 'eth1'
\toption proto 'static'
\toption ipaddr '10.64.1.2/24'
";

    const BASE_FW: &str = "\
config defaults
\toption input 'REJECT'
\toption output 'ACCEPT'
\toption forward 'DROP'
config zone
\toption name 'lan'
\tlist network 'lan'
\toption forward 'ACCEPT'
config zone
\toption name 'wan'
\tlist network 'wan'
\toption masq '1'
\toption forward 'DROP'
config zone
\toption name 'net3'
\tlist network 'net3'
\toption forward 'REJECT'
config forwarding
\toption src 'lan'
\toption dest 'wan'
config forwarding 'net3_wan'
\toption src 'net3'
\toption dest 'wan'
";

    const SAMPLE_CT: &str = "\
ipv4     2 tcp      6 src=192.168.40.246 dst=198.18.0.2 sport=45000 dport=8000 packets=40 bytes=4000 src=198.18.0.2 dst=10.64.1.2 sport=8000 dport=45000 packets=40 bytes=4000 [OFFLOAD] mark=0 zone=0 use=3
ipv4     2 tcp      6 src=192.168.1.50 dst=198.18.0.2 sport=46000 dport=8000 packets=40 bytes=4000 src=198.18.0.2 dst=10.64.1.2 sport=8000 dport=46000 packets=40 bytes=4000 [OFFLOAD] mark=0 zone=0 use=3
ipv4     2 tcp      6 7200 ESTABLISHED src=192.168.1.50 dst=192.168.1.1 sport=51000 dport=443 packets=20 bytes=2000 src=192.168.1.1 dst=192.168.1.50 sport=443 dport=51000 packets=20 bytes=2000 [ASSURED] mark=0 zone=0 use=2
ipv4     2 tcp      6 7200 ESTABLISHED src=10.0.2.2 dst=10.0.2.15 sport=55555 dport=22 packets=20 bytes=2000 src=10.0.2.15 dst=10.0.2.2 sport=22 dport=55555 packets=20 bytes=2000 [ASSURED] mark=0 zone=0 use=2
";

    fn test_addrs() -> (Vec<Address>, HashMap<i32, String>) {
        let addrs = vec![
            Address {
                family: AF_INET,
                prefixlen: 24,
                ifindex: 10,
                address: Some(vec![192, 168, 1, 1]),
                local: Some(vec![192, 168, 1, 1]),
            },
            Address {
                family: AF_INET,
                prefixlen: 24,
                ifindex: 11,
                address: Some(vec![192, 168, 40, 1]),
                local: Some(vec![192, 168, 40, 1]),
            },
            Address {
                family: AF_INET,
                prefixlen: 24,
                ifindex: 12,
                address: Some(vec![10, 64, 1, 2]),
                local: Some(vec![10, 64, 1, 2]),
            },
            Address {
                family: AF_INET,
                prefixlen: 24,
                ifindex: 13,
                address: Some(vec![10, 0, 2, 15]),
                local: Some(vec![10, 0, 2, 15]),
            },
        ];
        let ifnames = HashMap::from([
            (10, "br-lan.1".to_owned()),
            (11, "br-net3".to_owned()),
            (12, "eth1".to_owned()),
            (13, "eth0".to_owned()),
        ]);
        (addrs, ifnames)
    }

    /// The router's devices, as the kernel lists them; their addresses.
    fn devices(root: &Root) -> Vec<Address> {
        let (addrs, ifnames) = test_addrs();
        for (index, name) in ifnames {
            let dir = root.path(format!("/sys/class/net/{name}"));
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("ifindex"), format!("{index}\n")).unwrap();
            fs::write(dir.join("type"), "1\n").unwrap();
        }
        addrs
    }

    #[test]
    fn if_fw4_skips_a_rule_it_cannot_cut_a_live_connection() {
        let snapshot = |text: &str| {
            snapshot_from_firewall(Some(&Package::parse("firewall", text).unwrap()), None)
        };
        let before = snapshot(BASE_FW);
        let drop = format!(
            "{BASE_FW}config rule\n option src lan\n option dest wan\n option proto tcp\n option target DROP\n"
        );
        assert!(!diff_restrictions(&before, &snapshot(&drop)).is_empty());
        for off in [
            "option enabled off",
            "option enabled enabled",
            "list enabled 1",
        ] {
            assert!(
                diff_restrictions(&before, &snapshot(&format!("{drop} {off}\n"))).is_empty(),
                "{off}"
            );
        }
        // A bad masquerading option disables the WAN zone in fw4.
        let bad = snapshot(&BASE_FW.replace("masq '1'", "masq 'bad'"));
        assert!(!bad.zones.iter().any(|z| z.name == "wan" && z.enabled));
    }

    /// What the router's fw4 makes of each family: `fw4 print` with a rule,
    /// a forwarding and a port forward that name it.
    #[test]
    fn a_family_is_the_one_fw4_reads() {
        let (four, six) = (Some(Family::Ipv4), Some(Family::Ipv6));
        for (option, family) in [
            ("", Some(Family::Any)),
            ("option family any", Some(Family::Any)),
            ("option family all", Some(Family::Any)),
            ("option family '*'", Some(Family::Any)),
            ("option family ipv4", four),
            ("option family IPv4", four),
            ("option family inet", four),
            ("option family inet4", four),
            ("option family 4", four),
            ("option family 46", four),
            ("option family ipv6", six),
            ("option family IPV6", six),
            ("option family inet6", six),
            ("option family 6", six),
            ("option family ANY", None),
            ("option family INET", None),
            ("option family both", None),
            ("list family ipv4", None),
        ] {
            let text = format!(
                "config rule\n option src lan\n option dest wan\n option target DROP\n {option}\n\
                 config rule\n option src lan\n option dest wan\n option target ACCEPT\n {option}\n\
                 config forwarding\n option src lan\n option dest wan\n {option}\n\
                 config redirect\n option src wan\n option src_dport 80\n option dest_ip 192.168.1.2\n {option}\n"
            );
            let found =
                snapshot_from_firewall(Some(&Package::parse("firewall", &text).unwrap()), None);
            let of = |rules: &BTreeSet<ForwardRule>| rules.iter().map(|r| r.family).next();
            assert_eq!(of(&found.drop_rules), family, "{option}");
            assert_eq!(of(&found.allow_rules), family, "{option}");
            let pair = found.forwardings.iter().map(|f| f.family).next();
            assert_eq!(pair, family, "{option}");
            // to an IPv4 address: not for IPv6 connections
            let forwarded = matches!(family, Some(Family::Any | Family::Ipv4));
            assert_eq!(!found.port_forwards.is_empty(), forwarded, "{option}");
        }
    }

    /// fw4 gives one without a target nothing to do but count, and leaves
    /// out one whose target is a list.
    #[test]
    fn a_rule_that_stops_nothing_cuts_nothing() {
        let ct = "ipv4 2 tcp 6 src=192.168.1.60 dst=198.18.0.2 sport=40000 dport=443 src=198.18.0.2 dst=10.64.1.2 sport=443 dport=40000 [OFFLOAD]\n";
        let rule = |target: &str| {
            format!(
                "{BASE_FW}config rule\n option src lan\n option dest wan\n option proto all\n {target}\n"
            )
        };
        assert_eq!(
            cut_by(BASE_FW, &rule("option target DROP"), ct),
            ["198.18.0.2"]
        );
        assert_eq!(cut_by(BASE_FW, &rule(""), ct), NONE);
        assert_eq!(cut_by(BASE_FW, &rule("list target DROP"), ct), NONE);
    }

    #[test]
    fn splitting_a_forward_by_family_does_not_interrupt_either_family() {
        let snapshot = |text: &str| {
            snapshot_from_firewall(Some(&Package::parse("firewall", text).unwrap()), None)
        };
        let split = format!(
            "{BASE_FW} option family ipv6\nconfig forwarding\n option src net3\n option dest wan\n option family ipv4\n"
        );
        let both = snapshot(&split);
        let any = snapshot(BASE_FW);
        assert!(diff_restrictions(&any, &both).is_empty());
        assert!(diff_restrictions(&both, &any).is_empty());
        let v6 = snapshot(&format!("{BASE_FW} option family ipv6\n"));
        let permissive = snapshot(&BASE_FW.replacen("forward 'DROP'", "forward 'ACCEPT'", 1));
        for old in [any, both, permissive] {
            let changes = diff_restrictions(&old, &v6);
            let families: Vec<_> = changes
                .blocked_pairs
                .iter()
                .filter(|f| f.src == "net3" && f.dest == "wan")
                .map(|f| f.family)
                .collect();
            assert_eq!(families, [Family::Ipv4]);
        }
    }

    #[test]
    fn narrowing_forwarding_to_ipv4_only_cuts_the_vlans_forwarded_ipv6_flows() {
        let dir = tempdir().unwrap();
        let root = Root::at(dir.path());
        let (mut addrs, ifnames) = test_addrs();
        addrs.push(Address {
            family: AF_INET6,
            prefixlen: 64,
            ifindex: 11,
            local: None,
            address: Some(
                "2001:db8:40::1"
                    .parse::<Ipv6Addr>()
                    .unwrap()
                    .octets()
                    .to_vec(),
            ),
        });
        let net = Package::parse("network", BASE_NET).unwrap();
        let snapshot = |text: &str| {
            snapshot_from_firewall(Some(&Package::parse("firewall", text).unwrap()), None)
        };
        let curr = snapshot(&format!("{BASE_FW}\toption family 'ipv4'\n"));
        let diff = diff_restrictions(&snapshot(BASE_FW), &curr);
        let zones = ZoneMap::build(&curr.zones, Some(&net), &addrs, &ifnames);
        let flow = |src: &str, dst: &str| {
            format!(
                "ipv6 10 udp 17 60 src={src} dst={dst} sport=45000 dport=443 src={dst} dst={src} sport=443 dport=45000 [OFFLOAD] mark=256 use=2\n"
            )
        };
        let client = "2001:db8:40::50";
        let remote = "2001:db8:ffff::9";
        let traffic = format!(
            "{SAMPLE_CT}{}{}{}{}{}",
            flow(client, remote),
            flow(client, remote),
            flow("2001:db8:41::50", remote),
            flow("2001:db8:40::51", "2001:db8:40::1"),
            flow("2001:db8:40::1", remote)
        );
        assert_eq!(
            targets_to_cut(&diff, &traffic, &zones, &root, &Live::default()),
            vec![client]
        );
    }

    #[test]
    fn vlan_internet_none_cuts_only_vlan_client_leaving_lan_and_ssh_alone() {
        let dir = tempdir().unwrap();
        let root = Root::at(dir.path());
        let (addrs, ifnames) = test_addrs();
        let net = Package::parse("network", BASE_NET).unwrap();
        let prev =
            snapshot_from_firewall(Some(&Package::parse("firewall", BASE_FW).unwrap()), None);
        // Remove net3 -> wan forwarding (internet='none')
        let fw_tight = BASE_FW.replace(
            "config forwarding 'net3_wan'\n\toption src 'net3'\n\toption dest 'wan'\n",
            "",
        );
        let curr =
            snapshot_from_firewall(Some(&Package::parse("firewall", &fw_tight).unwrap()), None);
        let diff = diff_restrictions(&prev, &curr);
        assert_eq!(diff.blocked_pairs.len(), 1);
        let zones = ZoneMap::build(&curr.zones, Some(&net), &addrs, &ifnames);
        let targets = targets_to_cut(&diff, SAMPLE_CT, &zones, &root, &Live::default());
        // Cuts only the Work VLAN host; leaves LAN host to 198.18.0.2 and router SSH/UI untouched!
        assert_eq!(targets, vec!["192.168.40.246"]);
    }

    #[test]
    fn drop_rule_cuts_remote_peer_preserving_lan_admins_webui_session() {
        let dir = tempdir().unwrap();
        let root = Root::at(dir.path());
        let (addrs, ifnames) = test_addrs();
        let net = Package::parse("network", BASE_NET).unwrap();
        let prev =
            snapshot_from_firewall(Some(&Package::parse("firewall", BASE_FW).unwrap()), None);
        let fw_drop = format!(
            "{BASE_FW}config rule\n\toption name 'Cut-Offload'\n\toption src 'lan'\n\toption dest 'wan'\n\tlist proto 'tcp'\n\toption dest_port '8000'\n\toption target 'DROP'\n"
        );
        let curr =
            snapshot_from_firewall(Some(&Package::parse("firewall", &fw_drop).unwrap()), None);
        let diff = diff_restrictions(&prev, &curr);
        assert_eq!(diff.drop_rules.len(), 1);
        let zones = ZoneMap::build(&curr.zones, Some(&net), &addrs, &ifnames);
        let targets = targets_to_cut(&diff, SAMPLE_CT, &zones, &root, &Live::default());
        // 192.168.1.50 has an active TCP session to router 192.168.1.1:443, so cut remote 198.18.0.2 instead!
        assert_eq!(targets, vec!["198.18.0.2"]);
    }

    #[test]
    fn no_upstream_rule_cuts_private_upstream_but_keeps_public_internet() {
        let dir = tempdir().unwrap();
        let root = Root::at(dir.path());
        let (addrs, ifnames) = test_addrs();
        let net = Package::parse("network", BASE_NET).unwrap();
        let prev =
            snapshot_from_firewall(Some(&Package::parse("firewall", BASE_FW).unwrap()), None);
        let fw_no_up = format!(
            "{BASE_FW}config rule 'net3_no_upstream'\n\toption src 'net3'\n\toption dest 'wan'\n\tlist dest_ip '10.0.0.0/8'\n\toption proto 'all'\n\toption target 'REJECT'\n"
        );
        let curr =
            snapshot_from_firewall(Some(&Package::parse("firewall", &fw_no_up).unwrap()), None);
        let diff = diff_restrictions(&prev, &curr);
        let zones = ZoneMap::build(&curr.zones, Some(&net), &addrs, &ifnames);
        let ct = "\
ipv4 2 tcp 6 src=192.168.40.246 dst=10.64.1.1 sport=40000 dport=80 src=10.64.1.1 dst=10.64.1.2 sport=80 dport=40000 [OFFLOAD]
ipv4 2 tcp 6 src=192.168.40.246 dst=198.18.0.2 sport=40001 dport=443 src=198.18.0.2 dst=10.64.1.2 sport=443 dport=40001 [OFFLOAD]
";
        let targets = targets_to_cut(&diff, ct, &zones, &root, &Live::default());
        assert_eq!(targets, vec!["10.64.1.1"]);
    }

    #[test]
    fn non_restrictive_changes_and_input_rules_produce_zero_cuts() {
        let prev =
            snapshot_from_firewall(Some(&Package::parse("firewall", BASE_FW).unwrap()), None);
        let fw_extra = format!(
            "{BASE_FW}\
config rule\n\toption name 'Allow-Web'\n\toption src 'lan'\n\toption dest 'wan'\n\toption dest_port '443'\n\toption target 'ACCEPT'\n\
config rule\n\toption name 'Drop-Router-Input'\n\toption src 'lan'\n\toption dest_port '8080'\n\toption target 'DROP'\n"
        );
        let curr =
            snapshot_from_firewall(Some(&Package::parse("firewall", &fw_extra).unwrap()), None);
        assert!(diff_restrictions(&prev, &curr).is_empty());
    }

    #[test]
    fn mac_drop_rule_resolves_mac_and_cuts_device() {
        let dir = tempdir().unwrap();
        let root = Root::at(dir.path());
        fs::create_dir_all(root.path("/tmp")).unwrap();
        fs::write(
            root.path("/tmp/dhcp.leases"),
            "1700000000 aa:bb:cc:dd:ee:01 192.168.40.246 workhost *\n",
        )
        .unwrap();
        let (addrs, ifnames) = test_addrs();
        let net = Package::parse("network", BASE_NET).unwrap();
        let prev =
            snapshot_from_firewall(Some(&Package::parse("firewall", BASE_FW).unwrap()), None);
        let fw_mac = format!(
            "{BASE_FW}config rule\n\toption src 'net3'\n\toption dest 'wan'\n\tlist src_mac 'AA:BB:CC:DD:EE:01'\n\toption proto 'all'\n\toption target 'DROP'\n"
        );
        let curr =
            snapshot_from_firewall(Some(&Package::parse("firewall", &fw_mac).unwrap()), None);
        let diff = diff_restrictions(&prev, &curr);
        let zones = ZoneMap::build(&curr.zones, Some(&net), &addrs, &ifnames);
        let targets = targets_to_cut(&diff, SAMPLE_CT, &zones, &root, &Live::default());
        assert_eq!(targets, vec!["192.168.40.246"]);
    }

    #[test]
    fn end_to_end_run_with_persists_state_and_writes_conntrack_cut() {
        let dir = tempdir().unwrap();
        let root = Root::at(dir.path());
        fs::create_dir_all(root.path("/etc/config")).unwrap();
        fs::create_dir_all(root.path("/proc/net")).unwrap();
        fs::write(root.path("/etc/config/network"), BASE_NET).unwrap();
        fs::write(root.path("/etc/config/firewall"), BASE_FW).unwrap();
        fs::write(root.path("/proc/net/nf_conntrack"), SAMPLE_CT).unwrap();
        let live = || Live::with(&root, devices(&root), Vec::new());

        // Boot init: snapshots only, cuts nothing.
        assert_eq!(run_with(&root, true, FW4_WAIT_MAX, live), 0);
        assert!(root.path(STATE_FILE).exists());

        // Reload with no change: cuts nothing.
        assert_eq!(run_with(&root, false, FW4_WAIT_MAX, live), 0);

        // One that can't be read says nothing: cuts nothing, and the next
        // reload is compared with what was before it.
        let half = format!("{BASE_FW}config 'half\n");
        fs::write(root.path("/etc/config/firewall"), half).unwrap();
        assert_eq!(run_with(&root, false, FW4_WAIT_MAX, live), 0);

        // Tighten Work VLAN -> internet=none, reload -> cuts 1 IP.
        let fw_tight = BASE_FW.replace(
            "config forwarding 'net3_wan'\n\toption src 'net3'\n\toption dest 'wan'\n",
            "",
        );
        fs::write(root.path("/etc/config/firewall"), fw_tight).unwrap();
        // OpenOptions::write opens an existing file without truncating; verify cut returns 1.
        assert_eq!(run_with(&root, false, FW4_WAIT_MAX, live), 1);

        // Subsequent identical reload cuts nothing.
        assert_eq!(run_with(&root, false, FW4_WAIT_MAX, live), 0);
    }

    #[test]
    fn local_dns_redirect_is_treated_as_local_while_dnat_forward_is_forwarded() {
        let (addrs, ifnames) = test_addrs();
        let net = Package::parse("network", BASE_NET).unwrap();
        let snap =
            snapshot_from_firewall(Some(&Package::parse("firewall", BASE_FW).unwrap()), None);
        let zones = ZoneMap::build(&snap.zones, Some(&net), &addrs, &ifnames);

        // Local DNS intercept (REDIRECT to router 192.168.1.1:53): reply_src is router IP -> local.
        let dns_redir = parse_conntrack_line(
            "ipv4 2 udp 17 25 src=192.168.1.50 dst=8.8.8.8 sport=50505 dport=53 packets=1 bytes=70 src=192.168.1.1 dst=192.168.1.50 sport=53 dport=50505 packets=1 bytes=120",
        )
        .unwrap();
        assert!(zones.is_local_flow(&dns_redir));

        // Inbound DNAT port forward to VLAN device 192.168.40.246: reply_src is device IP -> forwarded.
        let dnat_fwd = parse_conntrack_line(
            "ipv4 2 tcp 6 7100 ESTABLISHED src=203.0.113.9 dst=10.64.1.2 sport=40000 dport=8443 packets=8 bytes=700 src=192.168.40.246 dst=203.0.113.9 sport=443 dport=40000 packets=9 bytes=8100 [ASSURED]",
        )
        .unwrap();
        assert!(!zones.is_local_flow(&dnat_fwd));
    }

    /// The VPN page's sections for a tunnel, `macs` as its MARK rule's
    /// `src_mac` (none: every device in lan).
    fn vpn_fw(on: bool, macs: &[&str]) -> String {
        let e = if on { '1' } else { '0' };
        let macs = macs.iter().fold(String::new(), |all, m| {
            format!("{all}\tlist src_mac '{m}'\n")
        });
        format!(
            "{BASE_FW}\
config zone 'wg_out'
\toption name 'wg_out'
\tlist network 'wg_out'
\toption input 'REJECT'
\toption output 'ACCEPT'
\toption forward 'REJECT'
\toption masq '1'
\toption enabled '{e}'
config forwarding 'wg_out_fwd_lan'
\toption src 'lan'
\toption dest 'wg_out'
\toption enabled '{e}'
config rule 'wg_out_mark_lan'
\toption src 'lan'
\toption dest '*'
\toption proto 'all'
\toption family 'any'
{macs}\toption target 'MARK'
\toption set_xmark '0x10000000/0xf0000000'
\toption enabled '{e}'
config rule 'wg_out_leak_lan'
\toption src 'lan'
\toption dest 'wan'
\toption proto 'all'
\toption family 'any'
\toption mark '0x10000000/0xf0000000'
\toption target 'DROP'
\toption enabled '{e}'
"
        )
    }

    const VPN_NET: &str = "\
config interface 'wg_out'
\toption proto 'wireguard'
\tlist addresses '10.66.0.2/32'
config interface 'six'
\toption proto 'wireguard'
\tlist addresses '10.67.0.2/24'
\tlist addresses '2001:db8:67::2/64'
";

    // .60 is the VPN's device: a connection on the line and one in the tunnel.
    // .61 isn't: one on the line, a port forward to it, and its IPv6.
    const VPN_CT: &str = "\
ipv4 2 tcp 6 src=192.168.1.60 dst=198.18.0.2 sport=40000 dport=443 src=198.18.0.2 dst=10.64.1.2 sport=443 dport=40000 [OFFLOAD]
ipv4 2 tcp 6 src=192.168.1.60 dst=198.18.0.3 sport=40001 dport=443 src=198.18.0.3 dst=10.66.0.2 sport=443 dport=40001 [OFFLOAD]
ipv4 2 tcp 6 src=192.168.1.61 dst=198.18.0.4 sport=40002 dport=443 src=198.18.0.4 dst=10.64.1.2 sport=443 dport=40002 [OFFLOAD]
ipv4 2 tcp 6 src=203.0.113.9 dst=10.64.1.2 sport=40003 dport=8443 src=192.168.1.61 dst=203.0.113.9 sport=443 dport=40003 [OFFLOAD]
ipv6 10 tcp 6 src=2001:db8:1::61 dst=2001:db8:ffff::5 sport=40004 dport=443 src=2001:db8:ffff::5 dst=2001:db8:1::61 sport=443 dport=40004 [OFFLOAD]
";

    const NONE: [&str; 0] = [];

    /// What a change of the firewall's config cuts, on `ct`.
    fn cut_by(before: &str, after: &str, ct: &str) -> Vec<String> {
        let dir = tempdir().unwrap();
        let root = Root::at(dir.path());
        for path in ["/etc/config", "/proc/net", "/tmp"] {
            fs::create_dir_all(root.path(path)).unwrap();
        }
        let net = format!("{BASE_NET}{VPN_NET}");
        for (path, text) in [
            ("/etc/config/network", net.as_str()),
            ("/etc/config/firewall", after),
            ("/proc/net/nf_conntrack", ct),
            (
                "/tmp/dhcp.leases",
                "1700000000 aa:bb:cc:dd:ee:60 192.168.1.60 tv *\n\
                 1700000000 aa:bb:cc:dd:ee:61 192.168.1.61 pc *\n",
            ),
        ] {
            fs::write(root.path(path), text).unwrap();
        }
        let mut addrs = devices(&root);
        addrs.push(Address {
            family: AF_INET6,
            prefixlen: 64,
            ifindex: 10,
            local: None,
            address: Some(
                "2001:db8:1::1"
                    .parse::<Ipv6Addr>()
                    .unwrap()
                    .octets()
                    .to_vec(),
            ),
        });
        let net = Package::parse("network", &net).unwrap();
        let snap = |text: &str| {
            snapshot_from_firewall(Some(&Package::parse("firewall", text).unwrap()), None)
        };
        let curr = snap(after);
        let prev = snap(before);
        let diff = diff_restrictions(&prev, &curr);
        let zones = ZoneMap::build(
            &zones_then_and_now(&prev, &curr),
            Some(&net),
            &addrs,
            &netlink::ifnames(&root),
        );
        let pc6 = Neighbor {
            family: AF_INET6,
            ifindex: 10,
            state: 2,
            dst: Some("2001:db8:1::61".parse().unwrap()),
            lladdr: Some(vec![0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0x61]),
            confirmed: Some(100),
        };
        let live = Live::with(&root, addrs, vec![pc6]);
        targets_to_cut(&diff, ct, &zones, &root, &live)
    }

    #[test]
    fn turning_a_vpn_on_cuts_only_its_own_devices_connections_outside_it() {
        // "only these": the device's one on the line, by its address
        let only = vpn_fw(true, &["AA:BB:CC:DD:EE:60"]);
        assert_eq!(cut_by(BASE_FW, &only, VPN_CT), ["192.168.1.60"]);
        // "all except": the other one's stay, its IPv6 too
        let except = vpn_fw(true, &["!AA:BB:CC:DD:EE:61"]);
        assert_eq!(cut_by(BASE_FW, &except, VPN_CT), ["192.168.1.60"]);
        // Everyone on this network. Both families are covered by the
        // devices' own addresses, leaving other networks alone.
        let everyone = ["192.168.1.60", "192.168.1.61", "2001:db8:1::61"];
        assert_eq!(cut_by(BASE_FW, &vpn_fw(true, &[]), VPN_CT), everyone);
    }

    /// A tunnel or a line that masquerades IPv6 only reaches as far as one
    /// that does IPv4.
    #[test]
    fn a_zone_that_masquerades_only_ipv6_leads_outside() {
        let ct = "\
ipv6 10 tcp 6 src=2001:db8:1::61 dst=2001:db8:ffff::5 sport=40000 dport=443 src=2001:db8:ffff::5 dst=2001:db8:67::2 sport=443 dport=40000 [OFFLOAD]
ipv4 2 tcp 6 src=192.168.1.61 dst=198.18.0.5 sport=40001 dport=443 src=198.18.0.5 dst=192.168.1.61 sport=443 dport=40001 [OFFLOAD]
ipv4 2 tcp 6 src=192.168.1.61 dst=198.18.0.4 sport=40002 dport=443 src=198.18.0.4 dst=10.64.1.2 sport=443 dport=40002 [OFFLOAD]
";
        let six = |masq: &str, forwarding: &str| {
            format!(
                "{BASE_FW}config zone\n option name six\n list network six\n {masq}\n{forwarding}"
            )
        };
        let to_six = "config forwarding\n option src lan\n option dest six\n";
        let closed = |masq: &str| cut_by(&six(masq, to_six), &six(masq, ""), ct);
        // its IPv4 goes by the devices' own addresses; the line's stays
        assert_eq!(closed("option masq6 1"), ["198.18.0.5", "2001:db8:ffff::5"]);
        // both masqueraded: that IPv4 is another way's
        assert_eq!(
            closed("option masq6 1\n option masq 1"),
            ["2001:db8:ffff::5"]
        );
    }

    #[test]
    fn a_device_added_to_a_vpn_is_cut_and_a_mark_nothing_sets_is_left_alone() {
        let one = vpn_fw(true, &["aa:bb:cc:dd:ee:60"]);
        let two = vpn_fw(true, &["aa:bb:cc:dd:ee:60", "aa:bb:cc:dd:ee:61"]);
        assert_eq!(
            cut_by(&one, &two, VPN_CT),
            ["192.168.1.60", "192.168.1.61", "2001:db8:1::61"]
        );
        // conntrack doesn't show a packet's mark, so whose it is isn't known
        let own = format!(
            "{BASE_FW}config rule\n\toption src 'lan'\n\toption dest 'wan'\n\toption proto 'all'\n\toption mark '0x5'\n\toption target 'DROP'\n"
        );
        assert_eq!(cut_by(BASE_FW, &own, VPN_CT), NONE);
    }

    /// The VPN page's rules for these tunnels (slot, devices), without a
    /// kill switch.
    fn tunnels(of: &[(u8, &[&str])]) -> String {
        let rule = |(slot, macs): &(u8, &[&str])| {
            let macs = macs.iter().fold(String::new(), |all, m| {
                format!("{all}\tlist src_mac '{m}'\n")
            });
            format!(
                "config rule\n\toption src 'lan'\n\toption dest '*'\n\toption proto 'all'\n{macs}\toption target 'MARK'\n\toption set_xmark '0x{slot}0000000/0xf0000000'\n"
            )
        };
        BASE_FW.to_owned() + &of.iter().map(rule).collect::<String>()
    }

    #[test]
    fn a_device_put_into_a_tunnel_or_taken_out_starts_its_connections_again() {
        const TV: &str = "aa:bb:cc:dd:ee:60";
        const PC: &str = "aa:bb:cc:dd:ee:61";
        // (one nothing gives to a device may be any one's)
        let ct = format!(
            "{VPN_CT}ipv4 2 tcp 6 src=192.168.1.99 dst=198.18.0.5 sport=1 dport=443 src=198.18.0.5 dst=10.64.1.2 sport=443 dport=1\n"
        );
        let tv = ["192.168.1.60", "192.168.1.99"];
        let pc = ["192.168.1.61", "192.168.1.99", "2001:db8:1::61"];
        let cut = |before: &str, after: &str| cut_by(before, after, &ct);
        let both = tunnels(&[(1, &[TV, PC])]);
        let only_tv = tunnels(&[(1, &[TV])]);
        // put in and taken out: the only one, and with others there
        assert_eq!(cut(BASE_FW, &only_tv), tv);
        assert_eq!(cut(&only_tv, BASE_FW), tv);
        assert_eq!(cut(&only_tv, &both), pc);
        assert_eq!(cut(&both, &only_tv), pc);
        let not_pc = ["!aa:bb:cc:dd:ee:61"];
        let nor_tv = ["!aa:bb:cc:dd:ee:61", "!aa:bb:cc:dd:ee:60"];
        assert_eq!(
            cut(&tunnels(&[(1, &not_pc)]), &tunnels(&[(1, &nor_tv)])),
            tv
        );
        // from one to another, which has others already
        let apart = tunnels(&[(1, &[TV]), (2, &[PC])]);
        assert_eq!(cut(&apart, &tunnels(&[(2, &[PC, TV])])), tv);
        // everyone's, all of them
        let all = [&tv[..1], &pc[..]].concat();
        assert_eq!(cut(BASE_FW, &tunnels(&[(1, &[])])), all);
        // the last rule that takes a device sets its way
        assert_eq!(cut(&both, &tunnels(&[(1, &[TV, PC]), (2, &[TV])])), tv);
        assert_eq!(cut(&both, &tunnels(&[(2, &[TV]), (1, &[TV, PC])])), NONE);
        // nobody goes another way
        let direct = both.replace(
            "\toption target 'MARK'",
            "\toption ipset '!direct'\n\toption target 'MARK'",
        );
        assert_eq!(cut(&both, &direct), NONE);
        assert_eq!(cut(&both, &tunnels(&[(1, &[TV]), (1, &[PC])])), NONE);
        // another network's rule, and one for IPv6 alone
        let guests = only_tv.replace(
            "option src 'lan'\n\toption dest '*'",
            "option src 'net3'\n\toption dest '*'",
        );
        assert_eq!(cut(BASE_FW, &guests), NONE);
        let six = both.replace("option dest '*'", "option dest '*'\n\toption family 'ipv6'");
        assert_eq!(cut(BASE_FW, &six), ["2001:db8:1::61"]);
    }

    #[test]
    fn a_boot_ends_no_connection_of_a_device_in_a_tunnel() {
        let dir = tempdir().unwrap();
        let root = Root::at(dir.path());
        for d in ["/etc/config", "/proc/net"] {
            fs::create_dir_all(root.path(d)).unwrap();
        }
        fs::write(root.path("/etc/config/network"), BASE_NET).unwrap();
        fs::write(root.path("/proc/net/nf_conntrack"), SAMPLE_CT).unwrap();
        let live = || Live::with(&root, devices(&root), Vec::new());
        let cut = |init: bool, fw: &str| {
            fs::write(root.path("/etc/config/firewall"), fw).unwrap();
            run_with(&root, init, FW4_WAIT_MAX, live)
        };
        let on = tunnels(&[(1, &[])]);
        assert_eq!(cut(false, &on), 0, "no look before");
        assert_eq!(cut(true, BASE_FW), 0);
        assert_eq!(cut(false, BASE_FW), 0);
        assert_eq!(cut(false, &on), 1);
        assert_eq!(cut(false, &on), 0);
    }

    /// An address only the connections have may be any device's: it's cut
    /// with a device that's blocked, and with all but one that are.
    #[test]
    fn an_address_nothing_gives_to_a_device_is_cut_with_any() {
        let dir = tempdir().unwrap();
        let root = Root::at(dir.path());
        for path in ["/etc/config", "/proc/net", "/tmp"] {
            fs::create_dir_all(root.path(path)).unwrap();
        }
        fs::write(root.path("/etc/config/network"), BASE_NET).unwrap();
        fs::write(root.path("/etc/config/firewall"), BASE_FW).unwrap();
        fs::write(
            root.path("/tmp/dhcp.leases"),
            "1700000000 aa:bb:cc:dd:ee:60 192.168.1.60 tv *\n\
             1700000000 aa:bb:cc:dd:ee:61 192.168.1.61 pc *\n",
        )
        .unwrap();
        let to_wan = |from: &str, port: u16| {
            format!(
                "ipv4 2 tcp 6 src={from} dst=198.18.0.2 sport={port} dport=443 src=198.18.0.2 dst=10.64.1.2 sport=443 dport={port}\n"
            )
        };
        let ct =
            to_wan("192.168.1.60", 1) + &to_wan("192.168.1.61", 2) + &to_wan("192.168.1.99", 3);
        fs::write(root.path("/proc/net/nf_conntrack"), &ct).unwrap();
        let live = Live::with(&root, devices(&root), Vec::new());
        let net = Package::parse("network", BASE_NET).unwrap();
        // the config's rules for the way out by the line, before and after
        let cut_by = |before: &[(&str, &str)], after: &[(&str, &str)]| {
            let snap = |rules: &[(&str, &str)]| {
                let base = BASE_FW.replace("\toption src 'lan'\n\toption dest 'wan'\n", "");
                let rule = |(mac, target): &(&str, &str)| {
                    format!(
                        "config rule\n\toption src 'lan'\n\toption dest 'wan'\n\toption proto 'all'\n\tlist src_mac '{mac}'\n\toption target '{target}'\n"
                    )
                };
                let text = base + &rules.iter().map(rule).collect::<String>();
                snapshot_from_firewall(Some(&Package::parse("firewall", &text).unwrap()), None)
            };
            let (prev, curr) = (snap(before), snap(after));
            let zones = ZoneMap::build(
                &curr.zones,
                Some(&net),
                &live.addresses,
                &netlink::ifnames(&root),
            );
            targets_to_cut(&diff_restrictions(&prev, &curr), &ct, &zones, &root, &live)
        };
        let (tv, pc) = ("aa:bb:cc:dd:ee:60", "aa:bb:cc:dd:ee:61");
        let not_tv = "!aa:bb:cc:dd:ee:60";
        assert_eq!(
            cut_by(&[], &[(tv, "DROP")]),
            ["192.168.1.60", "192.168.1.99"]
        );
        assert_eq!(
            cut_by(&[], &[(not_tv, "DROP")]),
            ["192.168.1.61", "192.168.1.99"]
        );
        // allowed by a rule that's gone, and maybe by one that's there still
        let both = [(tv, "ACCEPT"), (pc, "ACCEPT")];
        assert_eq!(cut_by(&both, &both[..1]), ["192.168.1.61", "192.168.1.99"]);
        let most = [(not_tv, "ACCEPT"), (tv, "ACCEPT")];
        assert_eq!(cut_by(&most, &most[..1]), ["192.168.1.60", "192.168.1.99"]);
    }

    #[test]
    fn a_tunnel_change_leaves_another_devices_connection_to_the_same_server() {
        // The TV (.60) has a connection to the same site as the PC (.61).
        // Turning the tunnel off removes both its mark and the forwarding
        // into it. Writing the server's address would also disconnect the PC.
        let on = vpn_fw(true, &["aa:bb:cc:dd:ee:60"]);
        let off = vpn_fw(false, &["aa:bb:cc:dd:ee:60"]);
        let shared = VPN_CT.replace("198.18.0.4", "198.18.0.3");
        for after in [&off[..], BASE_FW] {
            assert_eq!(cut_by(&on, after, &shared), ["192.168.1.60"]);
        }
    }

    #[test]
    fn turning_a_vpn_off_cuts_what_is_in_the_tunnel_and_its_devices() {
        let on = vpn_fw(true, &["aa:bb:cc:dd:ee:60"]);
        let off = vpn_fw(false, &["aa:bb:cc:dd:ee:60"]);
        assert_eq!(cut_by(&on, &off, VPN_CT), ["192.168.1.60"]);
        // A connection routed through that tunnel by hand has no change
        // of mark. The lost forwarding must still end it.
        let extra = VPN_CT.replace("198.18.0.4 dst=10.64.1.2", "198.18.0.4 dst=10.66.0.2");
        assert_eq!(cut_by(&on, &off, &extra), ["192.168.1.60", "198.18.0.4"]);
    }

    #[test]
    fn conditions_conntrack_cannot_show_cut_nothing() {
        for cond in [
            "limit '10/minute'",
            "helper 'ftp'",
            "dscp 'EF'",
            "device 'eth1'",
            "icmp_type 'echo-request'",
            "start_date '2026-12-28'",
            "stop_date '2026-12-29'",
        ] {
            let fw = format!(
                "{BASE_FW}config rule\n\toption src 'lan'\n\toption dest 'wan'\n\toption proto 'all'\n\toption {cond}\n\toption target 'DROP'\n"
            );
            assert_eq!(cut_by(BASE_FW, &fw, VPN_CT), NONE, "{cond}");
        }
    }

    #[test]
    fn a_rules_addresses_and_ports_are_read_as_fw4_reads_them() {
        let rule = |options: &str| {
            format!(
                "{BASE_FW}config rule\n\toption src 'lan'\n\toption dest 'wan'\n{options}\toption target 'DROP'\n"
            )
        };
        let cut = |options: &str| cut_by(BASE_FW, &rule(options), VPN_CT);
        // a range, and the host part of an IPv6 address
        assert_eq!(
            cut("\toption proto 'all'\n\toption dest_ip '198.18.0.3-198.18.0.9'\n"),
            ["198.18.0.3", "198.18.0.4"]
        );
        assert_eq!(
            cut("\toption proto 'all'\n\toption dest_ip '::5/-64'\n"),
            ["2001:db8:ffff::5"]
        );
        assert_eq!(
            cut("\toption proto 'all'\n\toption dest_ip '::5/::ffff:ffff:ffff:ffff'\n"),
            ["2001:db8:ffff::5"]
        );
        // tcp and udp under their one name
        assert_eq!(
            cut("\toption proto 'tcpudp'\n\toption dest_ip '198.18.0.2'\n"),
            ["198.18.0.2"]
        );
        // fw4 leaves out a rule it can't read
        for options in [
            "\toption dest_ip 'nonsense'\n",
            "\tlist dest_ip '198.18.0.2'\n\tlist dest_ip 'nonsense'\n",
            "\toption dest_ip '!nonsense'\n",
            "\toption dest_port 'https'\n",
            "\toption src_mac 'nonsense'\n",
        ] {
            assert_eq!(cut(options), NONE, "{options}");
        }
    }

    #[test]
    fn a_removed_port_forward_or_allow_rule_ends_the_connections_it_let_in() {
        let forward = |name: &str, ip: &str| {
            format!(
                "config redirect\n\toption name '{name}'\n\toption src 'wan'\n\toption dest 'lan'\n\toption proto 'tcp udp'\n\toption src_dport '8443'\n\toption dest_ip '{ip}'\n\toption dest_port '443'\n\toption target 'DNAT'\n"
            )
        };
        let with = format!("{BASE_FW}{}", forward("web", "192.168.1.61"));
        assert_eq!(cut_by(&with, BASE_FW, VPN_CT), ["203.0.113.9"]);
        let off = with.replace(
            "option name 'web'",
            "option name 'web'\n\toption enabled '0'",
        );
        assert_eq!(cut_by(&with, &off, VPN_CT), ["203.0.113.9"]);
        // to another device; a new name changes nothing, nor does adding one
        let moved = format!("{BASE_FW}{}", forward("web", "192.168.1.60"));
        assert_eq!(cut_by(&with, &moved, VPN_CT), ["203.0.113.9"]);
        let renamed = format!("{BASE_FW}{}", forward("site", "192.168.1.61"));
        assert_eq!(cut_by(&with, &renamed, VPN_CT), NONE);
        assert_eq!(cut_by(BASE_FW, &with, VPN_CT), NONE);

        let ct = "ipv6 10 tcp 6 src=2001:db8:ffff::7 dst=2001:db8:1::61 sport=40004 dport=443 src=2001:db8:1::61 dst=2001:db8:ffff::7 sport=443 dport=40004 [OFFLOAD]\n";
        let allow = |port: &str| {
            format!(
                "{BASE_FW}config rule\n\toption src 'wan'\n\toption dest 'lan'\n\toption family 'ipv6'\n\toption proto 'tcp'\n\toption dest_ip '2001:db8:1::61'\n\toption dest_port '{port}'\n\toption target 'ACCEPT'\n"
            )
        };
        assert_eq!(cut_by(&allow("443"), BASE_FW, ct), ["2001:db8:ffff::7"]);
        assert_eq!(
            cut_by(&allow("443"), &allow("80"), ct),
            ["2001:db8:ffff::7"]
        );
        // still let in by another rule, or by a forwarding
        assert_eq!(cut_by(&allow("443"), &allow("400-500"), ct), NONE);
        let open = format!("{BASE_FW}config forwarding\n\toption src 'wan'\n\toption dest 'lan'\n");
        assert_eq!(cut_by(&allow("443"), &open, ct), NONE);
    }

    #[test]
    fn a_late_fw4_reload_is_waited_for_and_one_that_never_comes_is_tried_again() {
        let dir = tempdir().unwrap();
        let root = Root::at(dir.path());
        for d in ["/etc/config", "/proc/net", "/var/run"] {
            fs::create_dir_all(root.path(d)).unwrap();
        }
        fs::write(root.path("/etc/config/network"), BASE_NET).unwrap();
        fs::write(root.path("/etc/config/firewall"), BASE_FW).unwrap();
        fs::write(root.path("/proc/net/nf_conntrack"), SAMPLE_CT).unwrap();
        fs::write(root.path(FW4_STATE), "{}").unwrap();
        let live = || Live::with(&root, devices(&root), Vec::new());
        assert_eq!(run_with(&root, true, FW4_WAIT_MAX, live), 0);

        std::thread::sleep(Duration::from_millis(20));
        let tight = BASE_FW.replace("config forwarding 'net3_wan'", "config unused");
        fs::write(root.path("/etc/config/firewall"), tight).unwrap();
        // fw4 still has the old rules, and doesn't load the new ones in time
        assert_eq!(run_with(&root, false, Duration::from_millis(1700), live), 0);

        let state = root.path(FW4_STATE);
        let late = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(2500));
            fs::write(state, "{\"new\":1}").unwrap();
        });
        let started = Instant::now();
        assert_eq!(run_with(&root, false, FW4_WAIT_MAX, live), 1);
        assert!(started.elapsed() >= Duration::from_millis(2500));
        late.join().unwrap();
        assert_eq!(run_with(&root, false, FW4_WAIT_MAX, live), 0);
    }

    /// The router's overlay keeps whole seconds, so fw4's state can look
    /// newer than a config written after it in the same one.
    #[test]
    fn a_state_the_last_look_already_had_is_never_the_new_reload() {
        let dir = tempdir().unwrap();
        let root = Root::at(dir.path());
        for d in ["/etc/config", "/var/run"] {
            fs::create_dir_all(root.path(d)).unwrap();
        }
        let write = |path: &str, at: SystemTime| {
            let file = fs::File::create(root.path(path)).unwrap();
            file.set_modified(at).unwrap();
        };
        let second = SystemTime::UNIX_EPOCH + Duration::from_secs(1_798_331_900);
        let max = FW4_SETTLE_SAME_SECOND + Duration::from_millis(300);
        write(FW4_CFG, second);
        write(FW4_STATE, second + Duration::from_millis(400));
        let state = mtime_ns(&root.path(FW4_STATE));

        // the last look cut by this very state: the config is newer, however it looks
        assert!(!wait_for_fw4(&root, state, max));
        // a state it hadn't seen, settled: fw4 was done before the look
        let older = state.map(|s| s - ONE_SECOND_NS);
        let started = Instant::now();
        assert!(wait_for_fw4(&root, older, max));
        assert!(started.elapsed() >= FW4_SETTLE_SAME_SECOND);
        // one from the second before has the old rules, seen or not
        write(FW4_STATE, second - Duration::from_millis(100));
        assert!(!wait_for_fw4(&root, state, max));
        // and one from the second after has the new ones
        write(FW4_STATE, second + Duration::from_secs(1));
        assert!(wait_for_fw4(&root, state, FW4_SETTLE_ALREADY_DONE * 2));
        // not while fw4 is still at it: it holds its lock, or its state is gone
        let lock = FileLock::acquire(&root.path(FW4_LOCKS[0])).unwrap();
        assert!(!wait_for_fw4(&root, state, FW4_SETTLE_ALREADY_DONE * 2));
        drop(lock);
        fs::remove_file(root.path(FW4_STATE)).unwrap();
        assert!(!wait_for_fw4(&root, state, FW4_WAIT_STEP));
        // no fw4 there: nothing to wait for
        fs::remove_file(root.path(FW4_LOCKS[0])).unwrap();
        assert!(wait_for_fw4(&root, state, FW4_WAIT_STEP));
    }

    #[test]
    fn coarse_ext4_cfg_mtime_requires_next_second_before_skipping_wait() {
        let sec = 1_798_331_900_u128 * ONE_SECOND_NS;
        // Same wall-clock second with truncated cfg mtime (nsec == 0): NOT unambiguously after cfg.
        assert!(!state_strictly_after_cfg(sec + 250_000_000, Some(sec)));
        // Next wall-clock second: unambiguously after cfg.
        assert!(state_strictly_after_cfg(sec + ONE_SECOND_NS, Some(sec)));
        // Nanosecond-precision cfg mtime: direct comparison applies.
        assert!(state_strictly_after_cfg(
            sec + 300_000_000,
            Some(sec + 200_000_000)
        ));
        assert!(!state_strictly_after_cfg(
            sec + 100_000_000,
            Some(sec + 200_000_000)
        ));
    }

    const NET3_ZONE: &str =
        "config zone\n\toption name 'net3'\n\tlist network 'net3'\n\toption forward 'REJECT'\n";

    #[test]
    fn a_zone_turned_off_or_gone_lets_nothing_go_on_either_way() {
        // out to the internet, in from the home network, within it, and the
        // home network's own
        let ct = "\
ipv4 2 tcp 6 src=192.168.40.10 dst=198.18.0.2 sport=40000 dport=443 src=198.18.0.2 dst=10.64.1.2 sport=443 dport=40000 [OFFLOAD]
ipv4 2 tcp 6 src=192.168.1.60 dst=192.168.40.20 sport=40001 dport=8080 src=192.168.40.20 dst=192.168.1.60 sport=8080 dport=40001 [OFFLOAD]
ipv4 2 tcp 6 src=192.168.1.61 dst=198.18.0.2 sport=40002 dport=443 src=198.18.0.2 dst=10.64.1.2 sport=443 dport=40002 [OFFLOAD]
";
        let to_net3 = "config forwarding\n\toption src 'lan'\n\toption dest 'net3'\n";
        let before = format!("{BASE_FW}{to_net3}");
        assert!(before.contains(NET3_ZONE));
        let off = before.replace(NET3_ZONE, &format!("{NET3_ZONE}\toption enabled '0'\n"));
        let gone = before.replace(NET3_ZONE, "");
        // its device is what is cut, not the computer that reached it
        for after in [&off, &gone] {
            assert_eq!(
                cut_by(&before, after, ct),
                ["192.168.40.10", "192.168.40.20"],
                "{after}"
            );
        }
        // it was off already
        assert_eq!(cut_by(&off, &gone, ct), NONE);
    }

    #[test]
    fn a_removed_rule_cuts_only_what_nothing_else_allows() {
        let ct = "\
ipv4 2 tcp 6 src=192.168.1.60 dst=192.168.40.20 sport=40001 dport=8080 src=192.168.40.20 dst=192.168.1.60 sport=8080 dport=40001 [OFFLOAD]
ipv4 2 tcp 6 src=192.168.1.61 dst=192.168.1.62 sport=40003 dport=8080 src=192.168.1.62 dst=192.168.1.61 sport=8080 dport=40003 [OFFLOAD]
ipv6 10 tcp 6 src=2001:db8:1::61 dst=2001:db8:3::20 sport=40004 dport=8080 src=2001:db8:3::20 dst=2001:db8:1::61 sport=8080 dport=40004 [OFFLOAD]
";
        let rule = |dest: &str| {
            format!(
                "config rule\n\toption src 'lan'\n\toption dest '{dest}'\n\toption proto 'tcp'\n\toption target 'ACCEPT'\n"
            )
        };
        let forwarding = |family: &str| {
            format!(
                "config forwarding\n\toption src 'lan'\n\toption dest 'net3'\n\toption family '{family}'\n"
            )
        };
        let zoned = BASE_FW.replace(
            NET3_ZONE,
            &format!("{NET3_ZONE}\tlist subnet '2001:db8:3::/64'\n"),
        );
        let (v4, v6) = (forwarding("ipv4"), forwarding("ipv6"));
        for (allowed, dest, cut) in [
            (
                String::new(),
                "net3",
                vec!["192.168.1.60", "2001:db8:1::61"],
            ),
            (v4.clone(), "net3", vec!["2001:db8:1::61"]),
            (v6.clone(), "net3", vec!["192.168.1.60"]),
            (format!("{v4}{v6}"), "net3", vec![]),
            // the home network's devices reach each other anyway
            (String::new(), "lan", vec![]),
        ] {
            let after = format!("{zoned}{allowed}");
            let before = format!("{after}{}", rule(dest));
            assert_eq!(cut_by(&before, &after, ct), cut, "{allowed}{dest}");
        }
    }

    /// A network taken out of its zone, into another or none, counts as a
    /// change of rules; one that joins and another order don't.
    #[test]
    fn a_network_that_leaves_its_zone_starts_again_under_the_new_rules() {
        let ct = "\
ipv4 2 tcp 6 src=192.168.40.10 dst=192.168.1.60 sport=40000 dport=445 src=192.168.1.60 dst=192.168.40.10 sport=445 dport=40000 [OFFLOAD]
ipv4 2 tcp 6 src=192.168.1.60 dst=192.168.40.20 sport=40001 dport=8080 src=192.168.40.20 dst=192.168.1.60 sport=8080 dport=40001 [OFFLOAD]
ipv4 2 tcp 6 src=192.168.1.61 dst=198.18.0.2 sport=40002 dport=443 src=198.18.0.2 dst=10.64.1.2 sport=443 dport=40002 [OFFLOAD]
";
        let in_none = BASE_FW.replace(NET3_ZONE, "");
        let in_lan = in_none.replace(
            "list network 'lan'",
            "list network 'lan'\n\tlist network 'net3'",
        );
        for after in [BASE_FW, &in_none] {
            assert_eq!(
                cut_by(&in_lan, after, ct),
                ["192.168.40.10", "192.168.40.20"],
                "{after}"
            );
        }
        // one that joins is let do more, and an order is no change
        assert_eq!(cut_by(&in_none, &in_lan, ct), NONE);
        let other_way = in_none.replace(
            "list network 'lan'",
            "list network 'net3'\n\tlist network 'lan'",
        );
        assert_eq!(cut_by(&in_lan, &other_way, ct), NONE);
    }

    /// Nothing changed cuts nothing, with two zones of one name as well.
    #[test]
    fn zones_of_one_name_count_together() {
        let twice = format!(
            "{BASE_FW}\nconfig zone\n\toption name 'lan'\n\toption enabled '0'\n\nconfig zone\n\toption name 'lan'\n\tlist network 'net4'\n\tlist device 'eth9'\n\tlist subnet '10.9.0.0/24'\n\toption forward 'REJECT'\n"
        );
        for text in [BASE_FW, &twice] {
            let fw = Package::parse("firewall", text).unwrap();
            let snap = snapshot_from_firewall(Some(&fw), None);
            assert!(diff_restrictions(&snap, &snap).is_empty(), "{text}");
        }
        // A later section must not hide the earlier one's networks.
        // Nor may a disabled one supply a different network of its own.
        for other in ["option enabled off\n list network lan", "list network net4"] {
            let before = format!("{BASE_FW}config zone\n option name net3\n {other}\n");
            let after = before.replace("config forwarding 'net3_wan'", "config unused");
            assert_eq!(
                cut_by(&before, &after, SAMPLE_CT),
                ["192.168.40.246"],
                "{other}"
            );
        }
        // Only the other part of the zone is still enabled. Traffic
        // from the network which left needs the new policy immediately.
        let before = format!("{BASE_FW}config zone\n option name net3\n list network net4\n");
        let after = before.replace(NET3_ZONE, &format!("{NET3_ZONE}\toption enabled off\n"));
        assert_eq!(cut_by(&before, &after, SAMPLE_CT), ["192.168.40.246"]);
    }

    /// Each protocol by its name or number, as conntrack gives them.
    #[test]
    fn a_rule_for_a_protocol_cuts_only_that_one() {
        let protos = [
            ("icmp", 1),
            ("igmp", 2),
            ("tcp", 6),
            ("UDP", 17),
            ("gre", 47),
            ("esp", 50),
            ("ah", 51),
            ("ipv6-icmp", 58),
            ("sctp", 132),
            ("89", 89),
        ];
        let line = |n: u8| {
            format!(
                "ipv4 2 any {n} 30 src=192.168.40.246 dst=198.18.0.{n} src=198.18.0.{n} dst=10.64.1.2 mark=0\n"
            )
        };
        let ct = protos.map(|(_, n)| line(n)).concat();
        let cut = |options: &str| {
            let rule = format!(
                "{BASE_FW}config rule\n\toption src 'net3'\n\toption dest 'wan'\n\toption target 'REJECT'\n{options}"
            );
            cut_by(BASE_FW, &rule, &ct)
        };
        for (name, n) in protos {
            let options = format!("\toption proto '{name}'\n");
            assert_eq!(cut(&options), [format!("198.18.0.{n}")], "{name}");
        }
        assert_eq!(cut("\toption proto 'nonsense'\n"), NONE);
        assert_eq!(cut("\toption proto 'all'\n").len(), protos.len());
        // these have no ports for a rule on one to match
        assert_eq!(
            cut("\toption proto 'all'\n\toption dest_port '1-65535'\n"),
            NONE
        );
    }

    /// A zone's own policy, the default for one without, and no config.
    #[test]
    fn the_zones_policies_and_the_default_are_compared() {
        let ct = "\
ipv4 2 tcp 6 src=192.168.40.10 dst=192.168.41.10 sport=40000 dport=445 src=192.168.41.10 dst=192.168.40.10 sport=445 dport=40000 [OFFLOAD]
ipv4 2 tcp 6 src=192.168.40.11 dst=192.168.1.60 sport=40001 dport=445 src=192.168.1.60 dst=192.168.40.11 sport=445 dport=40001 [OFFLOAD]
ipv4 2 tcp 6 src=192.168.40.12 dst=198.18.0.2 sport=40002 dport=443 src=198.18.0.2 dst=10.64.1.2 sport=443 dport=40002 [OFFLOAD]
";
        let net3 = |forward: &str| {
            let zone = "\tlist network 'net3'\n\tlist subnet '192.168.41.0/24'\n";
            let zone = format!("config zone\n\toption name 'net3'\n{zone}{forward}");
            BASE_FW.replace(NET3_ZONE, &zone)
        };
        let (open, closed) = (net3("\toption forward 'ACCEPT'\n"), net3(""));
        assert_eq!(cut_by(&open, &closed, ct), ["192.168.40.10"]);
        assert_eq!(cut_by(&closed, &open, ct), NONE);
        // the default lets everything through: only then is nothing cut
        let all =
            net3("\toption forward 'REJECT'\n").replacen("forward 'DROP'", "forward 'ACCEPT'", 1);
        let none = net3("\toption forward 'REJECT'\n");
        assert_eq!(cut_by(&all, &none, ct), ["192.168.40.11"]);
        assert_eq!(cut_by(&none, &all, ct), NONE);
        // no config at all lets nothing through, and has nothing to compare
        let nothing = snapshot_from_firewall(None, None);
        assert_eq!(nothing.default_forward, Policy::Drop);
        assert!(diff_restrictions(&nothing, &nothing).is_empty());
    }

    /// A port forward that names no port inside keeps the one outside.
    #[test]
    fn a_port_forward_to_the_same_port() {
        let forward = |more: &str| {
            format!(
                "{BASE_FW}config redirect\n\toption src 'wan'\n\toption proto 'tcp'\n\toption src_dport '8443'\n\toption dest_ip '192.168.1.61'\n{more}"
            )
        };
        let ct = |inside: u16| {
            format!(
                "ipv4 2 tcp 6 src=203.0.113.9 dst=10.64.1.2 sport=40000 dport=8443 src=192.168.1.61 dst=203.0.113.9 sport={inside} dport=40000 [OFFLOAD]\n"
            )
        };
        assert_eq!(cut_by(&forward(""), BASE_FW, &ct(8443)), ["203.0.113.9"]);
        assert_eq!(cut_by(&forward(""), BASE_FW, &ct(443)), NONE);
        // the same one, written out
        let same = forward("\toption dest_port '8443'\n");
        assert_eq!(cut_by(&forward(""), &same, &ct(8443)), NONE);
    }

    #[test]
    fn two_rules_on_one_device_and_one_for_a_zone_there_is_not() {
        let rule = |dest: &str, port: u16| {
            format!(
                "config rule\n\toption src 'lan'\n\toption dest '{dest}'\n\tlist src_mac 'AA:BB:CC:DD:EE:60'\n\toption proto 'tcp'\n\toption dest_port '{port}'\n\toption target 'DROP'\n"
            )
        };
        let ct = "ipv4 2 tcp 6 src=192.168.1.60 dst=198.18.0.2 sport=40000 dport=443 src=198.18.0.2 dst=10.64.1.2 sport=443 dport=40000 [OFFLOAD]\n";
        let with = |rules: &[String]| format!("{BASE_FW}{}", rules.concat());
        assert_eq!(
            cut_by(BASE_FW, &with(&[rule("wan", 80), rule("wan", 443)]), ct),
            ["192.168.1.60"]
        );
        assert_eq!(cut_by(BASE_FW, &with(&[rule("nowhere", 443)]), ct), NONE);
    }
}
