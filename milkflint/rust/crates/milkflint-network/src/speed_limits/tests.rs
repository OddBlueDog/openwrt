//! The limits' model (config, routes, devices, the tc lines) and a run on a
//! fixture router with a scripted tc and ip.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use milkflint_sys::uci::Package;
use milkflint_sys::{FakeRunner, Output, Root};

use super::model::{self, Lan, Mac, Net4, Net6, NetDev, Settings};
use super::service::{self, Env, State};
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
fn the_internet_side_from_the_configs() {
    let network = pkg(
        "network",
        "config interface 'lan'\n\toption device 'br-lan'\n\
         config interface 'wan'\n\toption device 'eth1'\n\toption proto 'pppoe'\n\
         config interface 'wan6'\n\toption device '@wan'\n\
         config interface 'modem'\n\toption ifname 'usb0'\n",
    );
    let firewall = pkg(
        "firewall",
        "config zone\n\toption name 'lan'\n\tlist network 'lan'\n\
         config zone\n\toption name 'wan'\n\toption masq '1'\n\tlist network 'wan'\n\tlist network 'wan6'\n\tlist network 'modem'\n\tlist network 'gone'\n",
    );
    assert_eq!(
        model::wan_devices(Some(&network), Some(&firewall)),
        names(&["eth1", "pppoe-wan", "usb0"])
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
        ("br-lan", bridge(&["lan1", "lan2", "phy0-ap0"])),
        ("br-lan.1", vlan_of("br-lan", false)),
        ("br-lan.9", vlan_of("br-lan", true)),
        ("br-guest", bridge(&["br-lan.9", "phy1-ap1"])),
        ("br-net2", bridge(&["lan5.10"])),
        ("lan5.10", vlan_of("lan5", true)),
        ("lan1", dsa(true)),
        ("lan2", dsa(true)),
        ("lan5", dsa(false)),
        ("phy0-ap0", port()),
        ("phy1-ap1", port()),
    ] {
        let _ = devs.insert(name.to_owned(), dv);
    }
    let lan = model::lan(&model::routes(route, ""), &devs, &BTreeSet::new());
    assert_eq!(
        lan.ports,
        names(&["lan1", "lan2", "lan5", "phy0-ap0", "phy1-ap1"])
    );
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
    );
    assert_eq!(q.len(), 5);
    assert!(model::has_ingress(&q, "lan1") && model::has_ingress(&q, "br-guest"));
    assert!(!model::has_ingress(&q, "lo"));
    assert!(model::has_cake(&q, "sldaabbcc000001"));
    assert!(!model::has_cake(&q, "lan2"));
    assert_eq!(model::qdiscs("not json"), Vec::new());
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

    // the limit taken away: the clsacts and the ifb go
    let none = model::plan(&Settings::default(), &lan, &BTreeSet::new());
    let gone = service::steps(&none, &first.after, &devs, &there).unwrap();
    assert_eq!(
        gone.tc,
        "qdisc del dev lan1 clsact\nqdisc del dev phy1-ap0 clsact\n"
    );
    assert_eq!(gone.unlinks, "link del dev sldaabbcc000001\n");
    assert_eq!(gone.links, "");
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

fn env(dir: &tempfile::TempDir, runner: FakeRunner) -> Env<FakeRunner> {
    Env {
        root: Root::at(dir.path()),
        runner: Arc::new(runner),
    }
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
    let e = env(&dir, runner.clone());
    let o = service::locked_run(&e, false, false).await;
    assert_eq!(o.errors, Vec::<String>::new());
    assert_eq!(o.plan.ports, vec!["lan1".to_owned(), "phy0-ap0".to_owned()]);
    let ran: Vec<String> = runner
        .seen()
        .iter()
        .map(milkflint_sys::Cmd::display)
        .collect();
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
    let o = service::locked_run(&env(&dir, runner), false, true).await;
    let text = plan_text(&o);
    assert!(text.starts_with("summary: 1 device limited, on 2 ports (lan1, phy0-ap0)\n--- ip\nlink add name sldaabbcc000001 type ifb\n"));
    assert!(text.contains(
        "--- tc\nqdisc replace dev sldaabbcc000001 root cake bandwidth 20000kbit besteffort\n"
    ));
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
    let e = env(&dir, runner.clone());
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
        .map(milkflint_sys::Cmd::display)
        .filter(|c| c.starts_with("/usr/bin/logger"))
        .count();
    assert_eq!(logged, 2);
}

#[tokio::test]
async fn nothing_set_asks_nothing() {
    let dir = fixture("config mode 'mode'\n\toption mode 'router'\n");
    // no tc, no ip: a run with nothing set and nothing left from before
    let runner = FakeRunner::new();
    let o = service::locked_run(&env(&dir, runner.clone()), false, false).await;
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
    let e = env(&dir, runner.clone());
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
