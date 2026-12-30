//! The limits' model (config, routes, devices, the tc lines) and a run on a
//! fixture router with a scripted tc and ip.

use std::collections::{BTreeMap, BTreeSet};

use milkflint_sys::uci::Package;
use milkflint_sys::{Cmd, FakeClock, FakeRunner, Output, Root};

use super::model::{self, Lan, Mac, Net4, Net6, NetDev, Settings};
use super::service::{self, State};
use super::*;

const MAC_A: &str = "aa:bb:cc:00:00:01";
const MAC_B: &str = "aa:bb:cc:00:00:02";

fn pkg(name: &str, text: &str) -> Package {
    Package::parse(name, text).unwrap()
}

fn names(list: &[&str]) -> BTreeSet<String> {
    list.iter().map(|s| (*s).to_owned()).collect()
}

#[test]
fn macs() {
    let m = Mac::parse("AA:bb:CC:00:00:01").unwrap();
    assert_eq!(m.to_string(), MAC_A);
    assert_eq!(m.hex(), "aabbcc000001");
    assert_eq!(Mac::parse("aa-bb-cc-00-00-01"), Some(m));
    assert_eq!(Mac::parse(" aa:bb:cc:00:00:01 "), Some(m));
    for bad in [
        "",
        "aa:bb:cc:00:00",
        "aa:bb:cc:00:00:01:02",
        "aa:bb:cc:00:00:1",
        "aa:bb:cc:00:00:0g",
        // a group address, and none at all
        "01:00:5e:00:00:01",
        "00:00:00:00:00:00",
    ] {
        assert_eq!(Mac::parse(bad), None, "{bad}");
    }
}

#[test]
fn ifb_names_fit_a_device_name() {
    let m = Mac::parse(MAC_A).unwrap();
    let (d, u) = (model::ifb_name(m, false), model::ifb_name(m, true));
    assert_eq!(d, "sldaabbcc000001");
    assert_eq!(u, "sluaabbcc000001");
    assert_eq!(d.len(), 15);
    assert!(model::is_ours(&d) && model::is_ours(&u));
    for not in [
        "ifb4eth1",
        "sld",
        "slxaabbcc000001",
        "sldaabbcc00000g",
        "sldaabbcc0000011",
    ] {
        assert!(!model::is_ours(not), "{not}");
    }
}

#[test]
fn settings_from_the_configs() {
    let milkflint = pkg(
        "milkflint",
        &format!(
            "config speed_limit 'sl_b'\n\toption mac '{MAC_B}'\n\toption download '20000'\n\
             config speed_limit 'sl_a'\n\toption mac '{}'\n\toption upload '5000'\n\
             config speed_limit 'sl_a2'\n\toption mac '{MAC_A}'\n\toption download '1000'\n\
             config speed_limit 'none'\n\toption mac 'aa:bb:cc:00:00:03'\n\toption download '0'\n\
             config speed_limit 'bad'\n\toption mac 'nope'\n\toption download '1000'\n\
             config speed_limit 'big'\n\toption mac 'aa:bb:cc:00:00:04'\n\toption download '10000001'\n\toption upload '2.5'\n\
             config mode 'mode'\n\toption mode 'router'\n\
             config wifi 'wifi'\n\toption wed '0'\n",
            MAC_A.to_uppercase()
        ),
    );
    let firewall = pkg(
        "firewall",
        "config defaults\n\toption flow_offloading '1'\n",
    );
    let s = model::settings(Some(&milkflint), Some(&firewall));
    let a = Mac::parse(MAC_A).unwrap();
    let b = Mac::parse(MAC_B).unwrap();
    // sorted by MAC; the first section for a device counts; nothing out of range
    assert_eq!(
        s.limits,
        vec![
            model::Limit {
                mac: a,
                down: None,
                up: Some(5000)
            },
            model::Limit {
                mac: b,
                down: Some(20000),
                up: None
            },
        ]
    );
    assert!(!s.ap && !s.wed && !s.hw_offload);

    let milkflint = pkg(
        "milkflint",
        "config mode 'mode'\n\toption mode 'ap'\nconfig wifi 'wifi'\n\toption wed '1'\n",
    );
    let firewall = pkg(
        "firewall",
        "config defaults\n\toption flow_offloading_hw '1'\n",
    );
    let s = model::settings(Some(&milkflint), Some(&firewall));
    assert!(s.ap && s.wed && s.hw_offload && s.limits.is_empty());
    assert_eq!(model::settings(None, None), Settings::default());
}

#[test]
fn only_active_masquerading_zones_supply_wan_devices() {
    let network = pkg(
        "network",
        "config interface a\n option device eth1\nconfig interface b\n option device eth2\nconfig interface old\n option device old0\n",
    );
    let fw = pkg(
        "firewall",
        "config zone\n option name wan\n option masq yes\n option network a\n\
        config zone\n option name wan6\n option masq6 on\n option network b\n\
        config zone\n option name old\n option masq 1\n option enabled no\n option network old\n",
    );
    assert_eq!(
        model::wan_devices(Some(&network), Some(&fw)),
        names(&["eth1", "eth2"])
    );
}

#[test]
fn the_internet_side_from_the_configs() {
    let network = pkg(
        "network",
        "config interface 'lan'\n\toption device 'br-lan'\n\
         config interface 'wan'\n\toption device 'eth1'\n\toption proto 'pppoe'\n\
         config interface 'wan6'\n\toption device '@wan'\n\
         config interface 'mfwan_lan4'\n option device 'lan4.40'\n option proto 'pppoe'\n option pppname 'pppoe-mf_lan4'\n\
         config interface 'modem'\n\toption ifname 'usb0'\n",
    );
    let firewall = pkg(
        "firewall",
        "config zone\n\toption name 'lan'\n\tlist network 'lan'\n\
         config zone\n\toption name 'wan'\n\toption masq '1'\n\tlist network 'wan'\n\tlist network 'wan6'\n\tlist network 'modem'\n\tlist network 'mfwan_lan4'\n\tlist network 'gone'\n",
    );
    assert_eq!(
        model::wan_devices(Some(&network), Some(&firewall)),
        names(&["eth1", "pppoe-wan", "usb0", "lan4.40", "pppoe-mf_lan4"])
    );
}

const ROUTE: &str = "Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\t\tMTU\tWindow\tIRTT\n\
eth1\t00000000\t0202000A\t0003\t0\t0\t0\t00000000\t0\t0\t0\n\
eth1\t0002000A\t00000000\t0001\t0\t0\t0\t00FFFFFF\t0\t0\t0\n\
br-lan\t0001A8C0\t00000000\t0001\t0\t0\t0\t00FFFFFF\t0\t0\t0\n\
br-lan.3\t0003A8C0\t00000000\t0001\t0\t0\t0\t00FFFFFF\t0\t0\t0\n\
br-guest\t0004A8C0\t00000000\t0001\t0\t0\t0\t00FFFFFF\t0\t0\t0\n\
lan5\t0005A8C0\t00000000\t0001\t0\t0\t0\t00FFFFFF\t0\t0\t0\n\
wg_in\t000A0A0A\t00000000\t0001\t0\t0\t0\t00FFFFFF\t0\t0\t0\n\
br-lan\t0000000A\t0101A8C0\t0003\t0\t0\t0\t000000FF\t0\t0\t0\n";

const ROUTE6: &str = "\
fd001234567800000000000000000000 40 00000000000000000000000000000000 00 00000000000000000000000000000000 00000100 00000001 00000000 00000001 br-lan\n\
2a020000000000010000000000000000 40 00000000000000000000000000000000 00 00000000000000000000000000000000 00000100 00000001 00000000 00000001 br-lan\n\
fe800000000000000000000000000000 40 00000000000000000000000000000000 00 00000000000000000000000000000000 00000100 00000001 00000000 00000001 br-lan\n\
ff000000000000000000000000000000 08 00000000000000000000000000000000 00 00000000000000000000000000000000 00000100 00000004 00000000 00000001 br-lan\n\
fe800000000000000000000000000000 40 00000000000000000000000000000000 00 00000000000000000000000000000000 00000100 00000001 00000000 00000001 br-guest\n\
fe800000000000000000000000000000 40 00000000000000000000000000000000 00 00000000000000000000000000000000 00000100 00000001 00000000 00000001 phy0-ap0\n\
2a020000000000ff0000000000000000 40 00000000000000000000000000000000 00 00000000000000000000000000000000 00000100 00000001 00000000 00000001 eth1\n\
00000000000000000000000000000000 00 00000000000000000000000000000000 00 fe800000000000000000000000000001 00000400 00000001 00000000 00000003 eth1\n\
00000000000000000000000000000000 00 00000000000000000000000000000000 00 00000000000000000000000000000000 ffffffff 00000001 00000000 00200200 lo\n";

fn net4(a: [u8; 4], len: u8) -> Net4 {
    Net4 {
        addr: a.into(),
        len,
    }
}

fn net6(text: &str, len: u8) -> Net6 {
    Net6 {
        addr: text.parse().unwrap(),
        len,
    }
}

#[test]
fn routes_on_the_link_and_the_default() {
    let r = model::routes(ROUTE, ROUTE6);
    assert_eq!(r.defaults, names(&["eth1"]));
    assert_eq!(r.v4["br-lan"], BTreeSet::from([net4([192, 168, 1, 0], 24)]));
    assert_eq!(r.v4["eth1"], BTreeSet::from([net4([10, 0, 2, 0], 24)]));
    assert_eq!(r.v4["wg_in"], BTreeSet::from([net4([10, 10, 10, 0], 24)]));
    // via a gateway: not on the link
    assert!(!r.v4["br-lan"].contains(&net4([10, 0, 0, 0], 8)));
    assert_eq!(
        r.v6["br-lan"],
        [
            net6("fd00:1234:5678::", 64),
            net6("2a02:0:0:1::", 64),
            net6("fe80::", 64),
            net6("ff00::", 8)
        ]
        .into_iter()
        .collect()
    );
    assert!(!r.v6.contains_key("lo"));
    // nonsense is skipped
    let r = model::routes("header\nbr-lan zz\n", "short line\n");
    assert_eq!(r, model::Routes::default());
    let r = model::routes(
        "header\nbr-lan 0001A8Cx 00000000 0001 0 0 0 00FFFFFF\n",
        "fd00000000000000000000000000000x 40 0 00 0 0 0 0 00000001 br-lan\n",
    );
    assert_eq!(r, model::Routes::default());
    // through another router: not on the link
    let r = model::routes(
        "header\n",
        "fd000000000000000000000000000000 40 0 00 fe800000000000000000000000000001 0 0 0 00000003 br-lan\n",
    );
    assert_eq!(r, model::Routes::default());
    // a route that refuses what it matches is on no link, and one longer
    // than an address is nonsense
    let r = model::routes(
        "header\nbr-lan 0001A8C0 00000000 0201 0 0 0 00FFFFFF\n",
        "fd000000000000000000000000000000 40 0 00 0 0 0 0 00000201 br-lan\n\
         fd000000000000000000000000000000 ff 0 00 0 0 0 0 00000001 br-lan\n",
    );
    assert_eq!(r, model::Routes::default());
}

#[test]
fn a_default_route_of_either_kind_makes_the_internet_side() {
    assert_eq!(model::routes(ROUTE, "").defaults, names(&["eth1"]));
    assert_eq!(model::routes("", ROUTE6).defaults, names(&["eth1"]));
    // half the internet each, as a VPN client adds them, is no default; an
    // IPv4 network through an IPv6 router is on no link; one address is
    let r = model::routes(
        "header\ntun0 00000000 00000000 0001 0 0 0 00000080\n\
         br-lan 0000000A 00000000 0003 0 0 0 000000FF\n",
        "80000000000000000000000000000000 01 0 00 0 0 0 0 00000001 tun0\n\
         fd000000000000000000000000000001 80 0 00 0 0 0 0 00000001 br-lan\n",
    );
    assert_eq!(r.defaults, names(&[]));
    let v4 = BTreeMap::from([("tun0".to_owned(), [net4([0; 4], 1)].into())]);
    assert_eq!(r.v4, v4);
    assert_eq!(r.v6["tun0"], [net6("8000::", 1)].into());
    assert_eq!(r.v6["br-lan"], [net6("fd00::1", 128)].into());
}

fn dev(ether: bool) -> NetDev {
    NetDev {
        ether,
        ..NetDev::default()
    }
}

fn bridge(ports: &[&str]) -> NetDev {
    NetDev {
        ether: true,
        ports: Some(ports.iter().map(|p| (*p).to_owned()).collect()),
        ..NetDev::default()
    }
}

fn port() -> NetDev {
    NetDev {
        ether: true,
        brport: true,
        ..NetDev::default()
    }
}

fn devices() -> BTreeMap<String, NetDev> {
    let mut d = BTreeMap::new();
    for (name, dv) in [
        ("br-lan", bridge(&["lan1", "lan2", "phy0-ap0", "phy1-ap0"])),
        ("br-guest", bridge(&["phy1-ap1"])),
        (
            "br-lan.3",
            NetDev {
                ether: true,
                lowers: vec!["br-lan".to_owned()],
                vlan: true,
                ..NetDev::default()
            },
        ),
        ("lan1", port()),
        ("lan2", port()),
        ("phy0-ap0", port()),
        ("phy1-ap0", port()),
        ("phy1-ap1", port()),
        ("lan5", dev(true)),
        ("eth1", dev(true)),
        ("wg_in", dev(false)),
        ("ifb4eth1", dev(true)),
    ] {
        let _ = d.insert(name.to_owned(), dv);
    }
    d
}

#[test]
fn the_local_side() {
    let lan = model::lan(&model::routes(ROUTE, ROUTE6), &devices(), &BTreeSet::new());
    // the bridges' ports (br-lan.3 is on br-lan), and lan5 on its own; not the
    // internet port, the WireGuard server or a bridge port's own link-local
    assert_eq!(
        lan.ports,
        names(&["lan1", "lan2", "lan5", "phy0-ap0", "phy1-ap0", "phy1-ap1"])
    );
    assert_eq!(
        lan.v4,
        [
            net4([192, 168, 1, 0], 24),
            net4([192, 168, 3, 0], 24),
            net4([192, 168, 4, 0], 24),
            net4([192, 168, 5, 0], 24),
        ]
        .into_iter()
        .collect()
    );
    assert_eq!(
        lan.v6,
        BTreeSet::from([net6("fd00:1234:5678::", 64), net6("2a02:0:0:1::", 64)])
    );

    // the configs put lan5 on the internet side
    let lan = model::lan(&model::routes(ROUTE, ROUTE6), &devices(), &names(&["lan5"]));
    assert!(!lan.ports.contains("lan5"));
    assert!(!lan.v4.contains(&net4([192, 168, 5, 0], 24)));
}

#[test]
fn devices_that_go_away_or_go_round_in_circles() {
    let route = "header\n\
br-lan 0001A8C0 00000000 0001 0 0 0 00FFFFFF\n\
br-gone 0002A8C0 00000000 0001 0 0 0 00FFFFFF\n";
    // br-gone went after the routes were read, and lan1 after br-lan's ports
    let mut devs = BTreeMap::from([("br-lan".to_owned(), bridge(&["lan1", "lan2"]))]);
    let _ = devs.insert("lan2".to_owned(), port());
    let lan = model::lan(&model::routes(route, ""), &devs, &BTreeSet::new());
    assert_eq!(lan.ports, names(&["lan2"]));
    assert_eq!(lan.v4, BTreeSet::from([net4([192, 168, 1, 0], 24)]));

    // read halfway through a change, a bridge can seem to hold itself
    let _ = devs.insert("br-lan".to_owned(), bridge(&["br-lan", "lan2"]));
    let lan = model::lan(&model::routes(route, ""), &devs, &BTreeSet::new());
    assert_eq!(lan.ports, names(&["lan2"]));
}

#[test]
fn what_is_never_limited_on() {
    // the queues' own devices, whatever address they're given
    let mut devs = devices();
    let _ = devs.insert("sldaabbcc000001".to_owned(), dev(true));
    let _ = devs.insert("lo".to_owned(), dev(true));
    let route = "header\n\
ifb4eth1 0001A8C0 00000000 0001 0 0 0 00FFFFFF\n\
sldaabbcc000001 0002A8C0 00000000 0001 0 0 0 00FFFFFF\n\
lo 0000007F 00000000 0001 0 0 0 000000FF\n";
    let lan = model::lan(&model::routes(route, ""), &devs, &BTreeSet::new());
    assert_eq!(lan, Lan::default());
    // the internet port, when it's in the home's bridge
    let lan = model::lan(&model::routes(ROUTE, ""), &devs, &names(&["lan2"]));
    assert_eq!(
        lan.ports,
        names(&["lan1", "lan5", "phy0-ap0", "phy1-ap0", "phy1-ap1"])
    );
}

#[test]
fn a_link_local_address_alone_is_no_network() {
    let route6 = "fe800000000000000000000000000000 40 0 00 0 0 0 0 00000001 lan5\n";
    let lan = model::lan(&model::routes("", route6), &devices(), &BTreeSet::new());
    assert_eq!(lan, Lan::default());
}

/// Subnets & VLANs' layout: the LAN on VLAN 1 of the switch bridge
/// (br-lan.1), a guest network whose bridge takes the switch bridge's VLAN 9
/// device (br-lan.9) and its own Wi-Fi, and a LuCI-made network on a VLAN of
/// one port (lan5.10) that's no bridge's port itself. DSA ports sit on their
/// conduit (`lower_eth0`).
#[test]
fn vlan_subnets_hook_the_ports_under_them_once() {
    let route = "Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\t\tMTU\tWindow\tIRTT\n\
br-lan.1\t0001A8C0\t00000000\t0001\t0\t0\t0\t00FFFFFF\t0\t0\t0\n\
br-guest\t0009A8C0\t00000000\t0001\t0\t0\t0\t00FFFFFF\t0\t0\t0\n\
br-net2\t000AA8C0\t00000000\t0001\t0\t0\t0\t00FFFFFF\t0\t0\t0\n";
    let dsa = |brport: bool| NetDev {
        ether: true,
        brport,
        lowers: vec!["eth0".to_owned()],
        ..NetDev::default()
    };
    let vlan_of = |lower: &str, brport: bool| NetDev {
        ether: true,
        brport,
        lowers: vec![lower.to_owned()],
        vlan: true,
        ..NetDev::default()
    };
    let mut devs = BTreeMap::new();
    for (name, dv) in [
        ("eth0", dev(true)),
        ("br-lan", bridge(&["lan1", "lan2", "lan3.7", "phy0-ap0"])),
        ("br-lan.1", vlan_of("br-lan", false)),
        ("br-lan.9", vlan_of("br-lan", true)),
        ("br-guest", bridge(&["br-lan.9", "phy1-ap1"])),
        ("br-net2", bridge(&["lan5.10"])),
        ("lan5.10", vlan_of("lan5", true)),
        ("lan1", dsa(true)),
        ("lan2", dsa(true)),
        // one VLAN of a port in the switch bridge: as deep as it goes
        ("lan3.7", vlan_of("lan3", true)),
        ("lan3", dsa(false)),
        ("lan5", dsa(false)),
        ("phy0-ap0", port()),
        ("phy1-ap1", port()),
    ] {
        let _ = devs.insert(name.to_owned(), dv);
    }
    let lan = model::lan(&model::routes(route, ""), &devs, &BTreeSet::new());
    let ports = names(&["lan1", "lan2", "lan3", "lan5", "phy0-ap0", "phy1-ap1"]);
    assert_eq!(lan.ports, ports);
    // the guest network's alone, through all of them
    let route = "header\nbr-guest 0009A8C0 00000000 0001 0 0 0 00FFFFFF\n";
    let lan = model::lan(&model::routes(route, ""), &devs, &BTreeSet::new());
    let ports = names(&["lan1", "lan2", "lan3", "phy0-ap0", "phy1-ap1"]);
    assert_eq!(lan.ports, ports);
}

fn settings(limits: &[(&str, Option<u32>, Option<u32>)]) -> Settings {
    Settings {
        limits: limits
            .iter()
            .map(|(m, down, up)| model::Limit {
                mac: Mac::parse(m).unwrap(),
                down: *down,
                up: *up,
            })
            .collect(),
        ..Settings::default()
    }
}

fn small_lan() -> Lan {
    Lan {
        ports: names(&["lan1", "phy1-ap0"]),
        v4: BTreeSet::from([net4([192, 168, 1, 0], 24)]),
        v6: BTreeSet::from([net6("fd00::", 64)]),
    }
}

#[test]
fn the_plan_for_two_devices() {
    let s = settings(&[(MAC_A, Some(20000), Some(5000)), (MAC_B, Some(1000), None)]);
    let p = model::plan(&s, &small_lan(), &names(&["phy1-ap0"]));
    assert_eq!(p.ports, vec!["lan1".to_owned()]);
    assert_eq!(p.taken, vec!["phy1-ap0".to_owned()]);
    assert_eq!(
        p.ifbs
            .iter()
            .map(|i| (i.name.as_str(), i.kbit, i.upload))
            .collect::<Vec<_>>(),
        vec![
            ("sldaabbcc000001", 20000, false),
            ("sluaabbcc000001", 5000, true),
            ("sldaabbcc000002", 1000, false),
        ]
    );
    let expected = "\
qdisc replace dev sldaabbcc000001 root cake bandwidth 20000kbit besteffort
qdisc replace dev sluaabbcc000001 root cake bandwidth 5000kbit besteffort ingress
qdisc replace dev sldaabbcc000002 root cake bandwidth 1000kbit besteffort
qdisc add dev lan1 clsact
filter add dev lan1 egress pref 10 protocol all u32 match ether dst aa:bb:cc:00:00:01 action goto chain 1
filter add dev lan1 egress chain 1 pref 1 protocol all u32 match u8 0x40 0xf0 at 0 match ip src 192.168.1.0/24 action ok
filter add dev lan1 egress chain 1 pref 2 protocol all u32 match u8 0x60 0xf0 at 0 match ip6 src fd00::/64 action ok
filter add dev lan1 egress chain 1 pref 2 protocol all u32 match u8 0x60 0xf0 at 0 match ip6 src fe80::/10 action ok
filter add dev lan1 egress chain 1 pref 3 protocol all u32 match u8 0x40 0xf0 at 0 action mirred egress redirect dev sldaabbcc000001
filter add dev lan1 egress chain 1 pref 4 protocol all u32 match u8 0x60 0xf0 at 0 action mirred egress redirect dev sldaabbcc000001
filter add dev lan1 egress pref 10 protocol all u32 match ether dst aa:bb:cc:00:00:02 action goto chain 2
filter add dev lan1 egress chain 2 pref 1 protocol all u32 match u8 0x40 0xf0 at 0 match ip src 192.168.1.0/24 action ok
filter add dev lan1 egress chain 2 pref 2 protocol all u32 match u8 0x60 0xf0 at 0 match ip6 src fd00::/64 action ok
filter add dev lan1 egress chain 2 pref 2 protocol all u32 match u8 0x60 0xf0 at 0 match ip6 src fe80::/10 action ok
filter add dev lan1 egress chain 2 pref 3 protocol all u32 match u8 0x40 0xf0 at 0 action mirred egress redirect dev sldaabbcc000002
filter add dev lan1 egress chain 2 pref 4 protocol all u32 match u8 0x60 0xf0 at 0 action mirred egress redirect dev sldaabbcc000002
filter add dev lan1 ingress pref 10 protocol all u32 match ether src aa:bb:cc:00:00:01 action goto chain 1
filter add dev lan1 ingress chain 1 pref 1 protocol all u32 match u8 0x40 0xf0 at 0 match ip dst 192.168.1.0/24 action ok
filter add dev lan1 ingress chain 1 pref 1 protocol all u32 match u8 0x40 0xf0 at 0 match ip dst 224.0.0.0/4 action ok
filter add dev lan1 ingress chain 1 pref 1 protocol all u32 match u8 0x40 0xf0 at 0 match ip dst 255.255.255.255/32 action ok
filter add dev lan1 ingress chain 1 pref 2 protocol all u32 match u8 0x60 0xf0 at 0 match ip6 dst fd00::/64 action ok
filter add dev lan1 ingress chain 1 pref 2 protocol all u32 match u8 0x60 0xf0 at 0 match ip6 dst fe80::/10 action ok
filter add dev lan1 ingress chain 1 pref 2 protocol all u32 match u8 0x60 0xf0 at 0 match ip6 dst ff00::/8 action ok
filter add dev lan1 ingress chain 1 pref 3 protocol all u32 match u8 0x40 0xf0 at 0 action mirred egress redirect dev sluaabbcc000001
filter add dev lan1 ingress chain 1 pref 4 protocol all u32 match u8 0x60 0xf0 at 0 action mirred egress redirect dev sluaabbcc000001
";
    assert_eq!(p.setup, expected);
    assert_eq!(
        p.summary,
        "2 devices limited, on 1 port (lan1); left alone, as another ingress queue is there: phy1-ap0"
    );
    let p = model::plan(&s, &small_lan(), &small_lan().ports);
    assert_eq!(
        p.summary,
        "2 devices limited, on 0 ports; left alone, as another ingress queue is there: lan1, phy1-ap0"
    );
}

#[test]
fn no_plan_when_off() {
    let mut s = settings(&[(MAC_A, Some(20000), None)]);
    s.hw_offload = true;
    let p = model::plan(&s, &small_lan(), &BTreeSet::new());
    assert!(p.summary.ends_with("hardware flow offloading is on, so wired devices' established connections pass the limits by"));
    s.wed = true;
    let p = model::plan(&s, &small_lan(), &BTreeSet::new());
    assert!(p.setup.is_empty() && p.ifbs.is_empty() && p.ports.is_empty());
    assert!(p.summary.starts_with("off: hardware offloading (WED)"));
    s.ap = true;
    assert!(
        model::plan(&s, &small_lan(), &BTreeSet::new())
            .summary
            .starts_with("off: access point mode")
    );
    assert_eq!(
        model::plan(&Settings::default(), &small_lan(), &BTreeSet::new()).summary,
        "none set"
    );
}

#[test]
fn qdiscs_from_tc() {
    let q = model::qdiscs(
        r#"[{"kind":"noqueue","handle":"0:","dev":"lo","root":true,"refcnt":2,"options":{}},
            {"kind":"clsact","handle":"ffff:","dev":"lan1","parent":"ffff:fff1","options":{}},
            {"kind":"ingress","handle":"ffff:","dev":"br-guest","parent":"ffff:fff1","options":{}},
            {"kind":"cake","handle":"8001:","dev":"sldaabbcc000001","root":true,"options":{}},
            {"kind":"cake","handle":"8002:","dev":"lan2","parent":"1:1"},
            {"dev":"broken"}]"#,
    )
    .unwrap();
    assert_eq!(q.len(), 5);
    assert!(model::has_clsact(&q, "lan1") && !model::has_clsact(&q, "br-guest"));
    assert!(model::has_cake(&q, "sldaabbcc000001"));
    assert!(!model::has_cake(&q, "lan2"));
    assert_eq!(model::qdiscs("[]"), Some(Vec::new()));
    assert_eq!(model::qdiscs("not json"), None);
}

fn qd(dev: &str, kind: &str, root: bool) -> model::Qdisc {
    model::Qdisc {
        dev: dev.to_owned(),
        kind: kind.to_owned(),
        root,
    }
}

#[test]
fn steps_from_one_plan_to_the_next() {
    let s = settings(&[(MAC_A, Some(20000), None)]);
    let lan = small_lan();
    let p = model::plan(&s, &lan, &BTreeSet::new());
    let mut devs = devices();

    // the first run: the ifb made, every port set up
    let first = service::steps(&p, &State::default(), &devs, &[]).unwrap();
    assert_eq!(
        first.links,
        "link add name sldaabbcc000001 type ifb\nlink set dev sldaabbcc000001 up\n"
    );
    assert_eq!(first.tc, p.setup);
    assert_eq!(first.unlinks, "");
    assert_eq!(first.during.ports, names(&["lan1", "phy1-ap0"]));
    assert_eq!(first.during.setup, "");
    assert_eq!(first.after.setup, p.setup);

    // in place: nothing to do
    let _ = devs.insert("sldaabbcc000001".to_owned(), dev(true));
    let there = [
        qd("lan1", "clsact", false),
        qd("phy1-ap0", "clsact", false),
        qd("sldaabbcc000001", "cake", true),
    ];
    assert_eq!(service::steps(&p, &first.after, &devs, &there), None);
    // a port lost its filters (Wi-Fi came back): all again, the old clsacts first
    let again = service::steps(&p, &first.after, &devs, &there[..1]).unwrap();
    assert!(
        again
            .tc
            .starts_with("qdisc del dev lan1 clsact\nqdisc replace dev sldaabbcc000001 root cake")
    );
    assert!(again.tc.contains("\nqdisc add dev lan1 clsact\n"));
    assert!(!again.tc.contains("qdisc del dev phy1-ap0"));
    assert_eq!(again.links, "link set dev sldaabbcc000001 up\n");

    // a device's queue isn't CAKE, or its ifb went
    let other = [
        there[0].clone(),
        there[1].clone(),
        qd("sldaabbcc000001", "fq", true),
    ];
    assert!(service::steps(&p, &first.after, &devs, &other).is_some());
    assert!(service::steps(&p, &first.after, &devices(), &there).is_some());

    // the limit taken away: the clsacts and the ifb go
    let none = model::plan(&Settings::default(), &lan, &BTreeSet::new());
    let gone = service::steps(&none, &first.after, &devs, &there).unwrap();
    assert_eq!(
        gone.tc,
        "qdisc del dev lan1 clsact\nqdisc del dev phy1-ap0 clsact\n"
    );
    assert_eq!(gone.unlinks, "link del dev sldaabbcc000001\n");
    assert_eq!(gone.links, "");
    // one that went by itself needs nothing
    let _ = devs.remove("sldaabbcc000001");
    let gone = service::steps(&none, &first.after, &devs, &[]).unwrap();
    assert_eq!((gone.tc.as_str(), gone.unlinks.as_str()), ("", ""));
    assert_eq!(
        gone.after,
        State {
            summary: "none set".to_owned(),
            ..State::default()
        }
    );
}

#[test]
fn another_ingress_queue_is_left_alone() {
    let lan = small_lan();
    let was = State {
        ports: names(&["lan1"]),
        ..State::default()
    };
    // lan1's clsact is this feature's; phy1-ap0's ingress is another's
    let q = [
        qd("lan1", "clsact", false),
        qd("phy1-ap0", "ingress", false),
    ];
    assert_eq!(service::taken(&lan, &was, &q), names(&["phy1-ap0"]));
    // sqm put an ingress where this feature's clsact was: taken, whatever the state says
    let q2 = [qd("lan1", "ingress", false)];
    assert_eq!(service::taken(&lan, &was, &q2), names(&["lan1"]));
    // a clsact the state doesn't list is another's
    let q3 = [qd("phy1-ap0", "clsact", false)];
    assert_eq!(service::taken(&lan, &was, &q3), names(&["phy1-ap0"]));
    // and a clsact the state doesn't list isn't deleted
    let p = model::plan(
        &settings(&[(MAC_A, Some(1000), None)]),
        &lan,
        &names(&["phy1-ap0"]),
    );
    let s = service::steps(&p, &State::default(), &devices(), &q).unwrap();
    assert!(!s.tc.contains("qdisc del"));
}

#[test]
fn state_round_trip() {
    let s = State {
        ports: names(&["lan1"]),
        ifbs: names(&["sldaabbcc000001"]),
        setup: "x\n".to_owned(),
        summary: "y".to_owned(),
    };
    assert_eq!(State::from_json(Some(&s.to_json())), s);
    assert_eq!(State::from_json(None), State::default());
}

/// A router in a folder: configs, routes and devices.
fn fixture(milkflint: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let w = |path: &str, text: &str| {
        let p = dir.path().join(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    };
    w("etc/config/milkflint", milkflint);
    w(
        "etc/config/firewall",
        "config zone\n\toption name 'wan'\n\toption masq '1'\n\tlist network 'wan'\n",
    );
    w(
        "etc/config/network",
        "config interface 'wan'\n\toption device 'eth1'\n",
    );
    w("proc/net/route", ROUTE);
    w("proc/net/ipv6_route", ROUTE6);
    for (name, kind, extra) in [
        (
            "br-lan",
            "1",
            vec!["bridge/x", "brif/lan1", "brif/phy0-ap0"],
        ),
        ("lan1", "1", vec!["brport/x"]),
        ("phy0-ap0", "1", vec!["brport/x"]),
        ("eth1", "1", vec![]),
        ("wg_in", "65534", vec![]),
    ] {
        w(&format!("sys/class/net/{name}/type"), &format!("{kind}\n"));
        for e in extra {
            w(&format!("sys/class/net/{name}/{e}"), "");
        }
    }
    dir
}

fn host(dir: &tempfile::TempDir, runner: FakeRunner) -> Host<FakeRunner> {
    Host::new(Root::at(dir.path()), runner, FakeClock::new(0))
}

#[tokio::test]
async fn a_run_on_a_router() {
    let dir = fixture(&format!(
        "config speed_limit 'sl_a'\n\toption mac '{MAC_A}'\n\toption download '20000'\n"
    ));
    let runner = FakeRunner::new()
        .answer("/sbin/tc -j qdisc show", Output::ok("[]"))
        .answer("/sbin/ip -force -batch -", Output::ok(""))
        .answer("/sbin/tc -force -batch -", Output::ok(""))
        .answer("/usr/bin/logger", Output::ok(""));
    let e = host(&dir, runner.clone());
    let o = service::locked_run(&e, false, false).await;
    assert_eq!(o.errors, Vec::<String>::new());
    assert_eq!(o.plan.ports, vec!["lan1".to_owned(), "phy0-ap0".to_owned()]);
    let ran: Vec<String> = runner.seen().iter().map(Cmd::display).collect();
    assert_eq!(
        ran,
        vec![
            "/sbin/tc -j qdisc show",
            "/sbin/ip -force -batch -",
            "/sbin/tc -force -batch -",
            "/usr/bin/logger -t milkflint-speed-limits speed limits: 1 device limited, on 2 ports (lan1, phy0-ap0)",
        ]
    );
    let state = State::from_json(e.root.read_json(service::STATE).as_ref());
    assert_eq!(state.ports, names(&["lan1", "phy0-ap0"]));
    assert_eq!(state.ifbs, names(&["sldaabbcc000001"]));
    assert_eq!(state.setup, o.plan.setup);

    // what `plan` prints, with the state as it is now and nothing there
    let runner = FakeRunner::new().answer("/sbin/tc -j qdisc show", Output::ok("[]"));
    let o = service::locked_run(&host(&dir, runner), false, true).await;
    let text = plan_text(&o);
    assert!(text.starts_with("summary: 1 device limited, on 2 ports (lan1, phy0-ap0)\n--- ip\nlink add name sldaabbcc000001 type ifb\n"));
    assert!(text.contains(
        "--- tc\nqdisc replace dev sldaabbcc000001 root cake bandwidth 20000kbit besteffort\n"
    ));
}

#[tokio::test]
async fn a_run_with_everything_in_place_only_looks() {
    let dir = fixture(&format!(
        "config speed_limit 'sl_a'\n\toption mac '{MAC_A}'\n\toption download '20000'\n"
    ));
    let runner = FakeRunner::new()
        .answer("/sbin/tc -j qdisc show", Output::ok("[]"))
        .answer("/sbin/ip -force -batch -", Output::ok(""))
        .answer("/sbin/tc -force -batch -", Output::ok(""));
    let _: Outcome = service::locked_run(&host(&dir, runner), false, false).await;
    let root = Root::at(dir.path());
    crate::tests::write(&root, "/sys/class/net/sldaabbcc000001/type", "1\n");
    let there = r#"[{"kind":"clsact","dev":"lan1"},{"kind":"clsact","dev":"phy0-ap0"},
        {"kind":"cake","dev":"sldaabbcc000001","root":true}]"#;
    let runner = FakeRunner::new().answer("/sbin/tc -j qdisc show", Output::ok(there));
    let e = host(&dir, runner.clone());
    let before = state(&e);
    let o = service::locked_run(&e, false, false).await;
    assert_eq!((o.steps, o.errors), (None, Vec::new()));
    assert_eq!(ran(&runner), ["/sbin/tc -j qdisc show"]);
    assert_eq!(state(&e), before);
}

#[test]
fn a_vlan_device_is_told_from_a_port() {
    let dir = tempfile::tempdir().unwrap();
    let root = Root::at(dir.path());
    for (name, kind) in [("lan1", "dsa"), ("br-lan.20", "vlan")] {
        let base = format!("/sys/class/net/{name}");
        crate::tests::write(&root, &format!("{base}/type"), "1\n");
        let text = format!("DEVTYPE={kind}\nINTERFACE={name}\n");
        crate::tests::write(&root, &format!("{base}/uevent"), text);
    }
    let devs = service::netdevs(&root);
    assert_eq!((devs["lan1"].vlan, devs["br-lan.20"].vlan), (false, true));
}

#[tokio::test]
async fn a_failed_batch_is_done_again() {
    let dir = fixture(&format!(
        "config speed_limit 'sl_a'\n\toption mac '{MAC_A}'\n\toption upload '5000'\n"
    ));
    let runner = FakeRunner::new()
        .answer("/sbin/tc -j qdisc show", Output::ok("[]"))
        .answer("/sbin/ip -force -batch -", Output::ok(""))
        .answer(
            "/sbin/tc -force -batch -",
            Output::failed(
                1,
                "Error: Exclusivity flag on, cannot modify.\nCommand failed -:2\n",
            ),
        )
        .answer("/usr/bin/logger", Output::ok(""))
        .answer("/usr/bin/logger", Output::ok(""));
    let e = host(&dir, runner.clone());
    let o = service::locked_run(&e, false, false).await;
    assert_eq!(
        o.errors,
        vec![
            "/sbin/tc: Error: Exclusivity flag on, cannot modify. / Command failed -:2".to_owned()
        ]
    );
    let state = State::from_json(e.root.read_json(service::STATE).as_ref());
    assert_eq!(state.setup, "");
    assert_eq!(state.ports, names(&["lan1", "phy0-ap0"]));
    let logged = runner
        .seen()
        .iter()
        .map(Cmd::display)
        .filter(|c| c.starts_with("/usr/bin/logger"))
        .count();
    assert_eq!(logged, 2);
}

#[tokio::test]
async fn nothing_set_asks_nothing() {
    let dir = fixture("config mode 'mode'\n\toption mode 'router'\n");
    // no tc, no ip: a run with nothing set and nothing left from before
    let runner = FakeRunner::new();
    let o = service::locked_run(&host(&dir, runner.clone()), false, false).await;
    assert_eq!(o.plan.summary, "none set");
    assert_eq!(runner.seen(), Vec::new());
}

#[tokio::test]
async fn clear_takes_it_all_away() {
    let dir = fixture(&format!(
        "config speed_limit 'sl_a'\n\toption mac '{MAC_A}'\n\toption download '20000'\n"
    ));
    let was = State {
        ports: names(&["lan1"]),
        ifbs: names(&["sldaabbcc000001"]),
        setup: "old".to_owned(),
        summary: "1 device limited, on 1 port (lan1)".to_owned(),
    };
    std::fs::create_dir_all(dir.path().join("var/run/milkflint")).unwrap();
    std::fs::write(
        dir.path().join("var/run/milkflint/speed-limits.json"),
        was.to_json().to_string(),
    )
    .unwrap();
    std::fs::create_dir_all(dir.path().join("sys/class/net/sldaabbcc000001")).unwrap();
    std::fs::write(dir.path().join("sys/class/net/sldaabbcc000001/type"), "1\n").unwrap();
    let runner = FakeRunner::new()
        .answer(
            "/sbin/tc -j qdisc show",
            Output::ok(r#"[{"kind":"clsact","dev":"lan1"},{"kind":"cake","dev":"sldaabbcc000001","root":true}]"#),
        )
        .answer("/sbin/tc -force -batch -", Output::ok(""))
        .answer("/sbin/ip -force -batch -", Output::ok(""))
        .answer("/usr/bin/logger", Output::ok(""));
    let e = host(&dir, runner.clone());
    let o = service::locked_run(&e, true, false).await;
    assert_eq!(o.errors, Vec::<String>::new());
    let s = o.steps.unwrap();
    assert_eq!(s.tc, "qdisc del dev lan1 clsact\n");
    assert_eq!(s.unlinks, "link del dev sldaabbcc000001\n");
    let state = State::from_json(e.root.read_json(service::STATE).as_ref());
    assert_eq!(
        state,
        State {
            summary: "none set".to_owned(),
            ..State::default()
        }
    );
}

#[test]
fn a_wrong_argument() {
    let (mut out, mut err) = (Vec::new(), Vec::new());
    assert_eq!(main(&["nope".into()], &mut out, &mut err), 2);
    assert_eq!(
        String::from_utf8(err).unwrap(),
        "usage: speed-limits [apply] | clear | plan\n"
    );
}

#[test]
fn net6_within() {
    assert!(net6("fe80::1", 128).within(&model::LINK_LOCAL6));
    assert!(net6("ff02::", 16).within(&model::MULTICAST6));
    assert!(!net6("fd00::", 64).within(&model::LINK_LOCAL6));
    assert!(!net6("fe80::", 9).within(&model::LINK_LOCAL6));
}

/// A device's download limited, in place on lan1 since the last run.
fn in_place(limits: &str) -> tempfile::TempDir {
    let dir = fixture(limits);
    let was = State {
        ports: names(&["lan1"]),
        ifbs: names(&["sldaabbcc000001"]),
        setup: "old".to_owned(),
        summary: "1 device limited, on 1 port (lan1)".to_owned(),
    };
    let root = Root::at(dir.path());
    root.mkdir_all("/var/run/milkflint");
    root.write_json(service::STATE, &was.to_json(), 0o644)
        .unwrap();
    root.mkdir_all("/sys/class/net/sldaabbcc000001");
    root.write_atomic("/sys/class/net/sldaabbcc000001/type", b"1\n", 0o644)
        .unwrap();
    dir
}

const THERE: &str =
    r#"[{"kind":"clsact","dev":"lan1"},{"kind":"cake","dev":"sldaabbcc000001","root":true}]"#;

fn state(h: &Host<FakeRunner>) -> State {
    State::from_json(h.root.read_json(service::STATE).as_ref())
}

#[tokio::test]
async fn a_failed_clear_forgets_nothing_and_leaves_the_queues_the_filters_point_at() {
    let dir = in_place("");
    let runner = FakeRunner::new()
        .answer("/sbin/tc -j qdisc show", Output::ok(THERE))
        .answer(
            "/sbin/tc -force -batch -",
            Output::failed(1, "RTNETLINK answers: Device or resource busy\n"),
        )
        .answer("/usr/bin/logger", Output::ok(""))
        .answer("/usr/bin/logger", Output::ok(""));
    let h = host(&dir, runner.clone());
    let o = service::locked_run(&h, true, false).await;
    assert_eq!(o.errors.len(), 1);
    // lan1's filters may still redirect to the queue: without it, the
    // device's packets would all be dropped
    assert!(
        !runner
            .seen()
            .iter()
            .any(|c| c.display().starts_with("/sbin/ip"))
    );
    // and the next run still knows both are its own
    assert_eq!(state(&h).ports, names(&["lan1"]));
    assert_eq!(state(&h).ifbs, names(&["sldaabbcc000001"]));
    assert_eq!(state(&h).setup, "");

    let runner = FakeRunner::new()
        .answer("/sbin/tc -j qdisc show", Output::ok(THERE))
        .answer("/sbin/tc -force -batch -", Output::ok(""))
        .answer("/sbin/ip -force -batch -", Output::ok(""));
    let h = host(&dir, runner);
    let o = service::locked_run(&h, true, false).await;
    let s = o.steps.unwrap();
    assert_eq!(s.tc, "qdisc del dev lan1 clsact\n");
    assert_eq!(s.unlinks, "link del dev sldaabbcc000001\n");
    assert_eq!(state(&h).ports, BTreeSet::new());
}

#[tokio::test]
async fn settings_that_cannot_be_read_take_no_limit_away() {
    let limit = format!("config speed_limit 'a'\n\toption mac '{MAC_A}'\n\toption upload '9'\n");
    for config in ["milkflint", "firewall", "network"] {
        let dir = in_place(&limit);
        let runner = FakeRunner::new();
        let h = host(&dir, runner.clone());
        let was = state(&h);
        let path = format!("/etc/config/{config}");
        let text = h.root.read(&path).unwrap().unwrap();
        crate::tests::write(&h.root, &path, format!("{text}config 'half\n"));
        let o = service::locked_run(&h, false, false).await;
        assert_eq!((o.steps, o.errors.len()), (None, 1), "{config}");
        assert_eq!(state(&h), was, "{config}");
        // said, and nothing else done
        let said = ran(&runner);
        assert_eq!(said.len(), 1, "{said:?}");
        assert!(said[0].starts_with(
            "/usr/bin/logger -t milkflint-speed-limits speed limits: couldn't read the settings, so the limits in place stay: "
        ));
    }
    // one that's gone means none is set
    let dir = in_place(&limit);
    let runner = FakeRunner::new()
        .answer("/sbin/tc -j qdisc show", Output::ok(THERE))
        .answer("/sbin/tc -force -batch -", Output::ok(""))
        .answer("/sbin/ip -force -batch -", Output::ok(""));
    let h = host(&dir, runner);
    h.root.remove("/etc/config/milkflint");
    let o = service::locked_run(&h, false, false).await;
    assert_eq!(o.errors, Vec::<String>::new());
    assert_eq!(state(&h).ports, BTreeSet::new());
}

#[tokio::test]
async fn nothing_changes_when_tc_cannot_say_what_is_there() {
    for answer in [
        None,
        Some(Output::failed(1, "Cannot open netlink socket\n")),
        Some(Output {
            timed_out: true,
            code: None,
            ..Output::ok("")
        }),
        Some(Output::ok("[{\"kind\":\"clsact\",")),
    ] {
        // the limit was taken away: its filters and queue have to go
        let dir = in_place("");
        let mut runner = FakeRunner::new().answer("/usr/bin/logger", Output::ok(""));
        if let Some(a) = answer {
            runner = runner.answer("/sbin/tc -j qdisc show", a);
        }
        let h = host(&dir, runner.clone());
        let before = state(&h);
        let o = service::locked_run(&h, false, false).await;
        assert_eq!(o.steps, None);
        assert_eq!(o.errors.len(), 1, "{:?}", o.errors);
        assert_eq!(state(&h), before);
        let ran: Vec<String> = runner.seen().iter().map(Cmd::display).collect();
        assert_eq!(ran.len(), 2, "{ran:?}");
        assert!(ran[1].starts_with(
            "/usr/bin/logger -t milkflint-speed-limits speed limits: /sbin/tc: couldn't list the queues"
        ));
    }
}

#[tokio::test]
async fn nothing_new_goes_in_that_cannot_be_written_down() {
    let limit =
        format!("config speed_limit 'sl_a'\n\toption mac '{MAC_A}'\n\toption download '20000'\n");
    let dir = fixture(&limit);
    // where the state goes can't be written
    std::fs::write(dir.path().join("var"), "").unwrap();
    let runner = FakeRunner::new()
        .answer("/sbin/tc -j qdisc show", Output::ok("[]"))
        .answer("/usr/bin/logger", Output::ok(""));
    let h = host(&dir, runner.clone());
    let o = service::locked_run(&h, false, false).await;
    assert_eq!(o.errors.len(), 1, "{:?}", o.errors);
    let ran: Vec<String> = runner.seen().iter().map(Cmd::display).collect();
    assert_eq!(ran.len(), 2, "{ran:?}");
    assert!(ran[1].contains("couldn't write /var/run/milkflint/speed-limits.json"));
}

/// What a run logged and the batches it sent, in order.
fn ran(runner: &FakeRunner) -> Vec<String> {
    runner.seen().iter().map(Cmd::display).collect()
}

fn text(run: impl FnOnce(&mut Vec<u8>, &mut Vec<u8>) -> u8) -> (u8, String, String) {
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = run(&mut out, &mut err);
    (
        code,
        String::from_utf8(out).unwrap(),
        String::from_utf8(err).unwrap(),
    )
}

#[test]
fn the_tool_plans_puts_in_place_and_clears() {
    let limit =
        format!("config speed_limit 'sl_a'\n\toption mac '{MAC_A}'\n\toption upload '900'\n");
    let dir = fixture(&limit);
    let listed =
        |there: &str| FakeRunner::new().answer("/sbin/tc -j qdisc show", Output::ok(there));

    // `plan` says what it would do and does none of it
    let runner = listed("[]");
    let (code, out, _) = text(|o, e| tool(&host(&dir, runner.clone()), &["plan".into()], o, e));
    assert_eq!(code, 0);
    assert!(out.starts_with("summary: 1 device limited, on 2 ports"));
    assert!(
        out.contains("bandwidth 900kbit besteffort ingress\n"),
        "{out}"
    );
    assert_eq!(ran(&runner), ["/sbin/tc -j qdisc show"]);
    assert!(
        !dir.path()
            .join("var/run/milkflint/speed-limits.json")
            .exists()
    );

    // a batch that can't even start is a failure, told by the exit code
    let runner = listed("[]");
    let (code, out, _) = text(|o, e| tool(&host(&dir, runner.clone()), &[], o, e));
    assert_eq!((code, out.as_str()), (1, ""));
    assert!(
        ran(&runner)
            .iter()
            .any(|c| c.ends_with("speed limits: /sbin/ip: /sbin/ip couldn't run"))
    );

    // it goes in, is in place, and is taken off
    let runner = listed("[]")
        .answer("/sbin/ip", Output::ok(""))
        .answer("/sbin/tc", Output::ok(""));
    let (code, ..) = text(|o, e| tool(&host(&dir, runner), &["apply".into()], o, e));
    assert_eq!(code, 0);
    let root = Root::at(dir.path());
    root.mkdir_all("/sys/class/net/sluaabbcc000001");
    let there = r#"[{"kind":"clsact","dev":"lan1"},{"kind":"clsact","dev":"phy0-ap0"},
                    {"kind":"cake","dev":"sluaabbcc000001","root":true}]"#;
    let (code, out, _) = text(|o, e| tool(&host(&dir, listed(there)), &["plan".into()], o, e));
    assert_eq!((code, out.ends_with("in place already\n")), (0, true));
    let runner = listed(there)
        .answer("/sbin/tc", Output::ok(""))
        .answer("/sbin/ip", Output::ok(""));
    let (code, ..) = text(|o, e| tool(&host(&dir, runner.clone()), &["clear".into()], o, e));
    assert_eq!(code, 0);
    let last = runner.seen().last().map(Cmd::display);
    assert_eq!(
        last.as_deref(),
        Some("/usr/bin/logger -t milkflint-speed-limits speed limits: none set")
    );
}

#[tokio::test]
async fn why_there_are_none_now_is_logged_once() {
    let limit =
        format!("config speed_limit 'sl_a'\n\toption mac '{MAC_A}'\n\toption upload '900'\n");
    let dir = fixture(&limit);
    let was = State {
        summary: "none set".to_owned(),
        ..State::default()
    };
    let root = Root::at(dir.path());
    root.mkdir_all("/var/run/milkflint");
    root.write_json(service::STATE, &was.to_json(), 0o644)
        .unwrap();
    root.write_atomic(
        "/etc/config/milkflint",
        format!("{limit}config mode 'mode'\n\toption mode 'ap'\n").as_bytes(),
        0o644,
    )
    .unwrap();
    for logged in [1, 0] {
        let runner = FakeRunner::new();
        let h = host(&dir, runner.clone());
        let o = service::locked_run(&h, false, false).await;
        assert_eq!(
            o.plan.summary,
            "off: access point mode, where the main router routes"
        );
        assert_eq!(state(&h).summary, o.plan.summary);
        assert_eq!(ran(&runner).len(), logged);
    }
}

#[tokio::test]
async fn a_queue_that_will_not_go_is_tried_again() {
    let dir = in_place("");
    let runner = FakeRunner::new()
        .answer("/sbin/tc -j qdisc show", Output::ok(THERE))
        .answer("/sbin/tc -force -batch -", Output::ok(""))
        .answer(
            "/sbin/ip -force -batch -",
            Output::failed(1, "\n  RTNETLINK answers: Operation not permitted\n\n"),
        );
    let h = host(&dir, runner);
    let o = service::locked_run(&h, true, false).await;
    assert_eq!(
        o.errors,
        ["/sbin/ip: RTNETLINK answers: Operation not permitted"]
    );
    assert_eq!(state(&h).ifbs, names(&["sldaabbcc000001"]));
}
