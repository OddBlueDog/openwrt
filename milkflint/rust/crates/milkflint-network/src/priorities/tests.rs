#![allow(
    clippy::unwrap_used,
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    clippy::shadow_unrelated,
    reason = "test fixtures"
)]
use super::*;
use detect::{Flow, Hit, Sample};
use milkflint_sys::Root;
use serde_json::json;
use std::collections::{BTreeSet, HashMap};

fn policy(rules: &str) -> Policy {
    let config = Package::parse("milkflint", &format!("config priorities 'priorities'\n option rules '{rules}'\n option p2p 'background'\n option downloads 'background'\n")).unwrap();
    Policy::read(&config, 20_000).unwrap()
}

fn layout() -> Layout {
    let fw = Package::parse("firewall", "config zone\n option name lan\n list network lan\nconfig zone\n option name guest\n list network guest\nconfig rule 'wg_out_mark_lan'\n option target MARK\n option src lan\n option dest *\n list src_mac 02:00:00:00:00:88\n").unwrap();
    let net = Package::parse("network", "").unwrap();
    let dump = json!({"interface":[{"interface":"lan","up":true,"proto":"static","l3_device":"br-lan.21"},{"interface":"guest","up":true,"proto":"static","l3_device":"br-guest"}]});
    let ips = json!([{"ifname":"br-lan.21","addr_info":[{"local":"192.168.1.1","prefixlen":24},{"local":"2001:db8:1::1","prefixlen":64}]},{"ifname":"br-guest","addr_info":[{"local":"192.168.2.1","prefixlen":24}]},{"ifname":"wan","addr_info":[{"local":"10.64.1.2","prefixlen":24}]}]);
    Layout::read(&fw, &net, &dump, &ips, Ways::Queue).unwrap()
}

fn flow(i: u16) -> Flow {
    Flow {
        src: "192.168.1.50".parse().unwrap(),
        dst: format!("198.18.0.{i}").parse().unwrap(),
        sport: 30000,
        dport: 443,
        udp: false,
    }
}

fn point(t: u64, up: u64, down: u64) -> Sample {
    Sample {
        ms: t * 2000,
        up,
        down,
    }
}

fn replay(p: &Policy, flows: &[Flow], per_tick: u64) -> Vec<Hit> {
    let mut d = Detector::default();
    let mut found = Vec::new();
    for t in 0..=5 {
        found = d.update(
            p,
            flows
                .iter()
                .map(|f| (*f, point(t, 100 * t + 40, 200 + t * per_tick)))
                .collect(),
        );
    }
    found
}

#[test]
fn off_is_not_an_implicit_policy() {
    let empty = Package::parse("milkflint", "").unwrap();
    let p = Policy::read(&empty, 20000).unwrap();
    assert_eq!((p.p2p, p.downloads), (Mode::Background, Mode::Background));
    let choices = Package::parse(
        "milkflint",
        "config priorities 'priorities'\n option p2p 'off'\n option downloads 'observe'\n",
    )
    .unwrap();
    let p = Policy::read(&choices, 20000).unwrap();
    assert_eq!((p.p2p, p.downloads), (Mode::Off, Mode::Observe));
    assert_eq!(
        nft::CLEAR,
        "destroy table inet mf_priorities\ndestroy table netdev mf_priorities\n"
    );
}

#[test]
fn list_options_are_never_implicit_defaults_for_an_active_policy() {
    for key in [
        "automatic",
        "custom",
        "trust_devices",
        "trust_exceptions",
        "watch_priority",
        "rules",
        "p2p",
        "downloads",
        "p2p_min_peers",
        "p2p_min_kbit",
    ] {
        let config = Package::parse(
            "milkflint",
            &format!("config priorities 'priorities'\n option enabled '1'\n list {key} '0'\n"),
        )
        .unwrap();
        assert!(Policy::read(&config, 20_000).is_err(), "{key}");
    }
}

#[test]
fn paused_policy_fields_cannot_change_the_active_policy() {
    let manual = Package::parse(
        "milkflint",
        "config priorities 'priorities'\n option automatic '0'\n option custom '1'\n list p2p 'off'\n option p2p_min_peers 'invalid'\n",
    )
    .unwrap();
    let p = Policy::read(&manual, 20_000).unwrap();
    assert_eq!((p.p2p, p.downloads), (Mode::Off, Mode::Off));
    let auto = Package::parse(
        "milkflint",
        "config priorities 'priorities'\n option automatic '1'\n option custom '0'\n list rules 'invalid'\n",
    )
    .unwrap();
    assert!(Policy::read(&auto, 20_000).unwrap().rules.is_empty());
}

#[test]
fn reject_malformed_or_device_wide_promotions_before_replacing_anything() {
    for (device, proto, ports, priority, subnet) in [
        ("*", "udp", "80", "gaming", ""),
        ("192.168.1.4", "tcp", "80", "gaming", ""),
        ("192.168.1.4", "udp", "1-65535", "voice", ""),
        ("192.168.1.4", "any", "", "video", ""),
        ("192.168.1.4", "udp", "0", "gaming", ""),
        ("192.168.1.4", "udp", "999-9", "gaming", ""),
        ("192.168.1.4", "udp", "44; return", "video", ""),
        ("192.168.1.4", "udp", "44", "video", "::/0"),
        ("192.168.1.4", "udp", "44", "video", "198.18.0.1/44"),
        ("192.168.1.4", "any", "", "normal", "0/0"),
    ] {
        let rule = json!([{"enabled":true,"device":device,"protocol":proto,"ports":ports,"priority":priority,"subnet":subnet}]);
        let config = Package::parse(
            "milkflint",
            &format!("config priorities 'priorities'\n option rules '{rule}'\n"),
        )
        .unwrap();
        assert!(Policy::read(&config, 20000).is_err(), "{rule}");
    }
}

#[test]
fn source_prefixes_and_ports_must_match_together_in_both_families() {
    let p = policy(
        r#"[{"enabled":true,"device":"192.168.1.50/26","protocol":"udp","sourcePorts":"30000-30010","ports":"443","subnet":"198.18.0.0/24","priority":"video"},
            {"enabled":true,"device":"2001:db8:1::/64","protocol":"tcp","sourcePorts":"30000","ports":"","subnet":"","priority":"voice"}]"#,
    );
    let f = Flow {
        udp: true,
        ..flow(1)
    };
    for sport in [29999, 30000, 30010, 30011] {
        assert_eq!(
            p.protected(Flow { sport, ..f }, None),
            (30000..=30010).contains(&sport)
        );
    }
    for miss in [
        Flow {
            src: "192.168.1.64".parse().unwrap(),
            ..f
        },
        Flow {
            dst: "198.18.1.1".parse().unwrap(),
            ..f
        },
        Flow { dport: 444, ..f },
        Flow { udp: false, ..f },
    ] {
        assert!(!p.protected(miss, None));
    }
    let v6 = Flow {
        src: "2001:db8:1::abc".parse().unwrap(),
        dst: "2001:db8:2::1".parse().unwrap(),
        ..flow(1)
    };
    assert!(p.protected(v6, None));
    assert!(!p.protected(
        Flow {
            src: "2001:db8:10::1".parse().unwrap(),
            ..v6
        },
        None
    ));
    assert!(!p.protected(Flow { sport: 30001, ..v6 }, None));
    let batch = nft::render(&layout(), &p);
    assert!(batch.contains("ip saddr 192.168.1.0/26 ip daddr 198.18.0.0/24 meta l4proto udp th sport 30000-30010 th dport 443 counter name rule_0"));
    assert!(
        batch.contains(
            "ip6 saddr 2001:db8:1::/64 meta l4proto tcp th sport 30000 counter name rule_1"
        )
    );
    assert!(!batch.contains("rule_0 ip6 dscp") && !batch.contains("rule_1 ip dscp"));
}

#[test]
fn any_device_keeps_service_filters_and_preset_scope() {
    let p = policy(
        r#"[{"enabled":true,"device":"any","protocol":"any","sourcePorts":"30000","ports":"","subnet":"","priority":"background"},
            {"enabled":true,"device":"any","protocol":"udp","ports":"19132","ports6":"19133","subnet":"","priority":"gaming","preset":true}]"#,
    );
    let batch = nft::render(&layout(), &p);
    assert_eq!(
        batch
            .matches("meta l4proto { tcp, udp } th sport 30000 counter name rule_0")
            .count(),
        4
    );
    assert_eq!(batch.matches("counter name rule_1").count(), 2);
    assert!(!batch.contains("saddr any"));
    for (src, dst, port) in [
        ("192.168.1.27", "198.18.0.1", 19132),
        ("2001:db8:1::40", "2001:db8:2::1", 19133),
    ] {
        let f = Flow {
            src: src.parse().unwrap(),
            dst: dst.parse().unwrap(),
            ..flow(1)
        };
        assert!(p.protected(f, Some("02:00:00:00:00:42")));
        assert!(p.protected(Flow { udp: true, ..f }, None));
        let game = Flow {
            sport: 30001,
            udp: true,
            dport: port,
            ..f
        };
        assert!(p.protected(game, None));
        assert!(!p.protected(Flow { dport: 443, ..game }, None));
    }
}

#[test]
fn invalid_sources_and_unrestricted_promotions_are_rejected() {
    for (device, sport, subnet) in [
        ("", "80", ""),
        ("any", "", ""),
        ("any", "1-65535", ""),
        ("192.168.1.0/33", "80", ""),
        ("2001:db8::/129", "80", ""),
        ("2001:db8::/64", "80", "198.18.0.0/24"),
        ("192.168.1.0/24", "80", "2001:db8::/64"),
        ("any", "0", ""),
        ("any", "65536", ""),
        ("any", "50-40", ""),
        ("any", "80; return", ""),
        ("any", "80-90-100", ""),
        ("any", "+80", ""),
        // nearly a MAC address
        ("02:00", "80", ""),
        ("0g:00:00:00:00:01", "80", ""),
        ("020000:00:00:00:1", "80", ""),
    ] {
        let rules = json!([{"enabled":true,"device":device,"protocol":"udp","sourcePorts":sport,
            "ports":"","subnet":subnet,"priority":"gaming"}]);
        let config = Package::parse(
            "milkflint",
            &format!("config priorities 'priorities'\n option rules '{rules}'\n"),
        )
        .unwrap();
        assert!(Policy::read(&config, 20000).is_err(), "{rules}");
    }
}

#[test]
fn render_order_scoped_to_routed_lans_and_preserving_ecn_and_marks() {
    let layout = layout();
    let p = policy(
        r#"[{"enabled":true,"device":"192.168.1.50","protocol":"any","ports":"","subnet":"","priority":"normal"},
    {"enabled":true,"device":"02:00:00:00:00:50","protocol":"udp","ports":"19132","ports6":"19133","subnet":"","priority":"gaming","preset":true},
    {"enabled":false,"device":"192.168.1.50","protocol":"any","ports":"","subnet":"","priority":"background"}]"#,
    );
    let batch = nft::render(&layout, &p);
    let order = [
        "counter name rule_0",
        "reset_client ip dscp set 0",
        "ip dscp != 0",
        "th dport 19132",
        "udp dport 3478-3481",
        "counter name zoom_media",
        "@bulk4",
    ];
    let positions = order.map(|s| batch.find(s).unwrap());
    assert!(positions.is_sorted());
    // any protocol, not only the two with ports
    assert!(batch.contains("\nip saddr 192.168.1.50 counter name rule_0 ip dscp set 0 return\n"));
    let sets = batch.lines().filter(|l| l.contains("flags interval;"));
    for (set, name) in sets.zip(["teams4", "zoom4", "local4", "teams6", "zoom6", "local6"]) {
        assert!(set.starts_with(&format!("set {name} ")), "{set}");
        let (_, addresses) = set.split_once("elements = ").unwrap();
        let v6 = name.ends_with('6');
        assert!(addresses.split(',').all(|a| a.contains(':') == v6), "{set}");
    }
    for phrase in [
        "hook ingress device \"br-lan.21\" priority -10",
        "ip6 daddr @local6 return",
        "192.168.2.0/24",
        "10.64.1.2",
        "th dport 19133",
        "ip6 dscp set 32",
        "ip dscp set 46",
        "ip6 dscp set 34",
        "ip dscp set 1",
        "ether saddr { 02:00:00:00:00:88 } return",
        "ip dscp != { 0, 1, 8 }",
        "timeout 10s",
    ] {
        assert!(batch.contains(phrase), "{phrase}");
    }
    for forbidden in [
        "mark set",
        "ct mark",
        "ecn set",
        "rule_2",
        "hook forward",
        "hook postrouting",
        "flush ruleset",
    ] {
        assert!(!batch.contains(forbidden));
    }
    let guest = batch
        .split("chain guest4")
        .nth(1)
        .unwrap()
        .split("set teams6")
        .next()
        .unwrap();
    assert!(
        !guest.contains("name teams")
            && !guest.contains("name rule_1")
            && !guest.contains("name transfers")
    );
    assert!(layout.lans["br-lan.21"].skipped(Some("02:00:00:00:00:88")));
}

#[test]
fn what_is_held_at_background_has_a_rule_when_either_kind_is() {
    let mut p = policy("[]");
    let mut held = |p2p, downloads| {
        (p.p2p, p.downloads) = (p2p, downloads);
        nft::render(&layout(), &p).contains("@bulk4 counter name transfers")
    };
    assert!(held(Mode::Background, Mode::Off) && held(Mode::Observe, Mode::Background));
    assert!(!held(Mode::Observe, Mode::Off));
}

#[test]
fn a_connections_key_is_as_the_kernel_has_it() {
    // each field from a four-byte boundary, the ports the network's way round
    let key = nft::flow_key_v4(
        [192, 168, 1, 50].into(),
        [198, 51, 100, 7].into(),
        true,
        59652,
        443,
    );
    let ports = [0xe9, 4, 0, 0, 1, 0xbb, 0, 0];
    let ends = [192, 168, 1, 50, 198, 51, 100, 7];
    assert_eq!(key[..], [&ends[..], &[17, 0, 0, 0], &ports].concat());
    let (src, dst) = ([0x20; 16], [0xfd; 16]);
    let key = nft::flow_key_v6(src.into(), dst.into(), false, 59652, 443);
    assert_eq!(key[..], [&src[..], &dst, &[6, 0, 0, 0], &ports].concat());
}

#[test]
fn meeting_boundaries_exceptions_and_updates() {
    let mut f = Flow {
        udp: true,
        sport: 50000,
        dport: 3478,
        dst: "52.112.1.1".parse().unwrap(),
        ..flow(2)
    };
    let p = policy("[]");
    for (src, dst, expected) in [
        (49999, 3478, false),
        (50000, 3478, true),
        (50019, 3481, true),
        (50020, 3479, true),
        (50039, 3480, true),
        (50040, 3479, false),
        (50005, 443, false),
    ] {
        f.sport = src;
        f.dport = dst;
        assert_eq!(p.protected(f, None), expected);
    }
    f.dport = 8801;
    for dst in ["170.114.0.5", "2407:30c0::1", "2620:123:2000::5"] {
        f.dst = dst.parse().unwrap();
        assert!(p.protected(f, None));
        assert!(!p.protected(Flow { udp: false, ..f }, None));
    }
    assert!(!p.protected(
        Flow {
            dst: flow(7).dst,
            ..f
        },
        None
    ));
    let p = policy(
        r#"[{"enabled":true,"device":"192.168.1.50","priority":"normal","protocol":"tcp","ports":"443-444","subnet":"198.18.0.0/24"}]"#,
    );
    assert!(p.protected(flow(5), None));
    assert!(!p.protected(
        Flow {
            udp: true,
            ..flow(5)
        },
        None
    ));
}

#[test]
fn offloaded_tcp_without_state_and_missing_counters() {
    let layout = layout();
    let p = policy("[]");
    let line = "ipv4     2 tcp      6 src=192.168.1.50 dst=10.64.1.1 sport=59652 dport=5201 packets=2034 bytes=115904 src=10.64.1.1 dst=10.64.1.2 sport=5201 dport=59652 packets=3075 bytes=4612500 [OFFLOAD] mark=0 zone=0 use=3\n";
    let neighbors = HashMap::from([(flow(1).src, "02:00:00:00:00:50".to_owned())]);
    let parse = |s: &str| reader::parse(s.as_bytes(), &layout, &p, &neighbors, 0);
    let results = parse(line).unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(results.values().next().unwrap().down, 4_612_500);
    for bad in [
        line.replace("bytes=115904 ", ""),
        line.replace("bytes=4612500", "bytes=?"),
        line.trim_end().to_owned(),
    ] {
        assert!(parse(&bad).is_err());
    }
    for excluded in [
        line.replace("10.64.1.1", "192.168.2.88"),
        line.replace("10.64.1.1", "10.64.1.2"),
        line.replace("10.64.1.1", "224.0.0.1"),
        line.replace("6 src=", "6 100 TIME_WAIT src="),
        line.replace("bytes=115904", "bytes=0"),
    ] {
        assert!(parse(&excluded).unwrap().is_empty());
    }
    assert!(parse(&"\n".repeat(4)).unwrap().is_empty());
    assert!(parse(&"x\n".repeat(crate::connections::model::MAX_LINES + 1)).is_err());
}

#[test]
fn swarm_distinct_peers_same_port_only_with_replies_and_no_quic() {
    let p = policy("[]");
    let mut peers: Vec<_> = (1..=10)
        .map(|i| Flow {
            udp: true,
            dport: 40000,
            ..flow(i)
        })
        .collect();
    assert_eq!(replay(&p, &peers, 60_000).len(), 10);
    // ten peers on one port at a game lobby's pace, about 16 kbit/s each:
    // not a transfer, and nothing to gain from moving it
    assert!(replay(&p, &peers, 4000).is_empty());
    // just under and just over the floor: 2 Mbit/s between them, one way
    assert!(replay(&p, &peers, 49_000).is_empty());
    assert_eq!(replay(&p, &peers, 50_000).len(), 10);
    let original = peers[0];
    for other in [
        Flow {
            udp: false,
            ..original
        },
        Flow {
            dport: 443,
            ..original
        },
        Flow {
            sport: 9999,
            ..original
        },
        Flow {
            dst: peers[1].dst,
            dport: 41,
            ..original
        },
        Flow {
            src: "192.168.1.51".parse().unwrap(),
            ..original
        },
    ] {
        peers[0] = other;
        assert!(replay(&p, &peers, 60_000).is_empty());
    }
    assert_eq!(
        replay(&p, &(1..=10).map(flow).collect::<Vec<_>>(), 60_000).len(),
        10
    );
    // a seeding swarm: the floor is met by what goes up alone
    peers[0] = original;
    let mut d = Detector::default();
    let mut found = Vec::new();
    for t in 0..=5 {
        found = d.update(
            &p,
            peers
                .iter()
                .map(|f| (*f, point(t, 300 + t * 60_000, 200 + t * 2000)))
                .collect(),
        );
    }
    assert_eq!(found.len(), 10);
    assert!(found.iter().all(|h| h.p2p && h.background));
}

#[test]
fn a_download_that_turns_two_way_is_let_go_and_a_slow_one_is_kept() {
    let p = policy("[]");
    let mut d = Detector::default();
    let tick = |d: &mut Detector, t, u, b| d.update(&p, HashMap::from([(flow(1), point(t, u, b))]));
    // a large download through one connection: held at Background
    for t in 0..=5 {
        drop(tick(&mut d, t, 100_000 * t, 7_000_000 * t));
    }
    assert!(tick(&mut d, 6, 600_000, 42_000_000)[0].background);
    // it slows to a trickle, as Background makes it under load: still a download
    let (mut up, mut down) = (600_000, 42_000_000);
    for t in 7..=12 {
        up += 2000;
        down += 100_000;
        assert!(tick(&mut d, t, up, down)[0].background);
    }
    // the same connection now carries as much up as down (a call inside a
    // tunnel): once the last half minute says so, it's Normal again
    let mut held = Vec::new();
    for t in 13..=30 {
        up += 250_000;
        down += 250_000;
        held.push(!tick(&mut d, t, up, down).is_empty());
    }
    assert!(held[0], "not at the first two-way sample");
    assert!(!held[17], "let go within the half minute");
    let released = held.iter().position(|h| !h).unwrap();
    assert!(held[released..].iter().all(|h| !h), "and not taken back");
}

#[test]
fn a_connection_listed_twice_sits_the_sample_out_alone() {
    let layout = layout();
    let p = policy("[]");
    let line = |sport: u16, bytes: u64| {
        format!(
            "ipv4     2 tcp      6 src=192.168.1.50 dst=10.64.1.1 sport={sport} dport=5201 packets=2034 bytes=115904 src=10.64.1.1 dst=10.64.1.2 sport=5201 dport={sport} packets=3075 bytes={bytes} [OFFLOAD] mark=0 zone=0 use=3\n"
        )
    };
    let text = [
        line(40001, 4_612_500),
        line(40002, 900_000),
        line(40001, 4_700_000),
    ]
    .concat();
    let neighbors = HashMap::from([(flow(1).src, "02:00:00:00:00:50".to_owned())]);
    let samples = reader::parse(text.as_bytes(), &layout, &p, &neighbors, 0).unwrap();
    assert_eq!(samples.len(), 1);
    let (flow, sample) = samples.iter().next().unwrap();
    assert_eq!((flow.sport, sample.down), (40002, 900_000));
}

#[test]
fn grouped_download_rate_ratio_latch_close_and_reuse() {
    let p = policy("[]");
    let files: Vec<_> = (1..=3)
        .map(|i| Flow {
            sport: i,
            ..flow(1)
        })
        .collect();
    assert!(replay(&p, &files[..2], 600_000).is_empty());
    assert!(replay(&p, &files, 415_000).is_empty());
    assert_eq!(replay(&p, &files, 417_000).len(), 3);
    assert!(replay(&p, &[flow(1)], 6_000_000).is_empty());
    let quic = replay(
        &p,
        &[Flow {
            udp: true,
            ..flow(1)
        }],
        7_000_000,
    );
    assert_eq!(quic.len(), 1);
    assert!(!quic[0].background);
    let mut d = Detector::default();
    let tick = |d: &mut Detector, t, u, b| d.update(&p, HashMap::from([(flow(1), point(t, u, b))]));
    for t in 0..=5 {
        assert!(tick(&mut d, t, 2_000_000 * t, 7_000_000 * t).is_empty());
    }
    for t in 6..=12 {
        drop(tick(&mut d, t, 10_000_000 + t, 7_000_000 * t));
    }
    assert!(tick(&mut d, 13, 10_000_030, 84_000_010)[0].background);
    // Counters that start again from zero are an accounting drain: the same
    // connection, still a download.
    assert!(tick(&mut d, 14, 1, 10)[0].background);
    // A close takes it out of a sample. The tuple's next use starts clean.
    assert!(d.update(&p, HashMap::new()).is_empty());
    assert!(tick(&mut d, 15, 1, 99_000_000).is_empty());
}

#[test]
fn same_device_mixed_traffic_and_independent_modes() {
    let mut p = policy("[]");
    let mut flows: Vec<_> = (1..=10).map(flow).collect();
    flows.push(Flow {
        udp: true,
        dport: 19132,
        ..flow(11)
    });
    let background = replay(&p, &flows, 7_000_000);
    assert_eq!(background.len(), 11);
    assert_eq!(
        background
            .iter()
            .filter(|h| h.p2p && h.download && h.background)
            .count(),
        10
    );
    assert!(!background.iter().find(|h| h.flow.udp).unwrap().background);
    p.p2p = Mode::Observe;
    p.downloads = Mode::Observe;
    let observe = replay(&p, &flows, 7_000_000);
    assert_eq!(background.len(), observe.len());
    assert!(observe.iter().all(|h| !h.background));
    assert!(!nft::render(&layout(), &p).contains("@bulk4"));
    p.p2p = Mode::Off;
    p.downloads = Mode::Off;
    assert!(replay(&p, &flows, 7_000_000).is_empty());
    let (packets, bytes) =
        counters("table inet mf_priorities { counter rule_1 { packets 404 bytes 500 } }").unwrap();
    assert_eq!(packets["rule_1"], 404);
    assert_eq!(bytes["rule_1"], 500);
}

#[test]
fn idle_does_not_renew_a_bulk_lease_and_a_close_removes_it() {
    let p = policy("[]");
    let mut d = Detector::default();
    for t in 0..=5 {
        drop(d.update(
            &p,
            HashMap::from([(flow(1), point(t, t * 120, 7_000_000 * t))]),
        ));
    }
    for t in 6..10 {
        let hits = d.update(&p, HashMap::from([(flow(1), point(t, 600, 35_000_000))]));
        let expected = (10 - t) * 2000;
        assert_eq!(hits[0].remaining_ms, expected);
        let batch = nft::refresh_batch(&[(hits[0].flow, hits[0].remaining_ms)]).unwrap();
        assert_eq!((batch.v4, batch.v6), (1, 0));
        assert!(batch.bytes.windows(8).any(|w| w == expected.to_be_bytes()));
    }
    assert!(
        d.update(&p, HashMap::from([(flow(1), point(10, 600, 35_000_000))]))
            .is_empty()
    );
    assert!(d.update(&p, HashMap::new()).is_empty());
    assert!(
        d.update(&p, HashMap::from([(flow(1), point(11, 800, 65_000_000))]))
            .is_empty()
    );
}

#[test]
fn labelled_negatives_and_v6_parallel_download() {
    let p = policy("[]");
    let browsing: Vec<_> = (1..=15)
        .map(|i| Flow {
            sport: 4000 + i,
            ..flow(i)
        })
        .collect();
    assert!(replay(&p, &browsing, 8400).is_empty());
    let mut d = Detector::default();
    for t in 0..=100 {
        // A 2 Mbit/s film is over 32 MiB in total but below the line share.
        let stream = point(t, 50 + t * 1200, 800 + t * 500_000);
        let chat = point(t, 100 + t * 3200, 70 + t * 3600);
        let call = Flow {
            udp: true,
            dport: 3444,
            ..flow(2)
        };
        let game = Flow {
            udp: true,
            dport: 19132,
            ..flow(3)
        };
        assert!(
            d.update(
                &p,
                HashMap::from([(flow(1), stream), (call, chat), (game, chat)])
            )
            .is_empty()
        );
    }
    let parallel: Vec<_> = (1..=3)
        .map(|sport| Flow {
            src: "2001:db8:1::20".parse().unwrap(),
            dst: "2001:db8:2::5".parse().unwrap(),
            sport,
            ..flow(1)
        })
        .collect();
    let hits = replay(&p, &parallel, 620_000);
    assert_eq!(hits.len(), 3);
    let batch = nft::refresh_batch(
        &hits
            .iter()
            .map(|h| (h.flow, h.remaining_ms))
            .collect::<Vec<_>>(),
    )
    .unwrap();
    assert_eq!((batch.v4, batch.v6), (0, 3));
    let key = nft::flow_key_v6(
        "2001:db8:1::20".parse().unwrap(),
        "2001:db8:2::5".parse().unwrap(),
        false,
        1,
        443,
    );
    assert!(batch.bytes.windows(key.len()).any(|w| w == key));
}

pub(crate) const SQM: &str = "config queue 'eth1'\n option interface pppoe-wan\n option enabled 1\n option script layer_cake.qos\n option qdisc cake\n option download 20000\n option squash_ingress 0\n option iqdisc_opts 'nat diffserv4 wash'\n option eqdisc_opts 'dual-srchost diffserv4'\n";
pub(crate) const MILK: &str = "config priorities 'priorities'\n option queue eth1\n option interface eth1\nconfig cake 'cake'\n option dscp_restore 1\n";

fn queue(sqm: &str, milk: &str) -> Queue {
    let wans = BTreeSet::from(["pppoe-wan"]);
    let sqm = Package::parse("sqm", sqm).unwrap();
    Queue::read(
        Some(&sqm),
        &Package::parse("milkflint", milk).unwrap(),
        &wans,
        false,
    )
}

#[test]
fn only_a_queue_on_the_remaining_wan_can_restore_marks_after_failover() {
    let milk = Package::parse("milkflint", MILK).unwrap();
    let read = |sqm: &str, devices: &[&str]| {
        let sqm = Package::parse("sqm", sqm).unwrap();
        Queue::read(Some(&sqm), &milk, &devices.iter().copied().collect(), true)
    };
    assert_eq!(read(SQM, &["wwan0"]), Queue::Off);
    let backup = SQM
        .replace("eth1", "mobile")
        .replace("pppoe-wan", "wwan0")
        .replace("20000", "5000");
    let both = format!("{SQM}{backup}");
    assert_eq!(read(&both, &["wwan0"]), Queue::Sorted(5_000));
    assert_eq!(read(&both, &["pppoe-wan"]), Queue::Sorted(20_000));
    assert_eq!(read(&both, &["pppoe-wan", "wwan0"]).ways(), Ways::Queue);
    // with both up neither is the one that's left: the saved queue it is
    let mobile_first = ["a-mobile", "pppoe-wan"];
    let both_up = both.replace("wwan0", "a-mobile");
    assert_eq!(read(&both_up, &mobile_first), Queue::Sorted(20_000));
    assert_eq!(read(&both, &[]), Queue::Sorted(20_000));

    // A queue on the port has its VLANs' packets too, but not in a form it
    // can sort those of a PPPoE session on it.
    let port = SQM.replace("pppoe-wan", "eth1");
    assert_eq!(read(&port, &["eth1.35"]), Queue::Sorted(20_000));
    for other in ["pppoe-wan", "eth10", "eth10.35", "eth2.35"] {
        assert_eq!(read(&port, &[other]), Queue::Off, "{other}");
    }
    let vlan = backup.replace("wwan0", "eth1.35");
    assert_eq!(
        read(&format!("{port}{vlan}"), &["eth1.35"]),
        Queue::Sorted(5_000),
        "the VLAN's own comes first"
    );
}

#[test]
fn queue_follows_a_pppoe_move_and_notices_an_incompatible_edit() {
    assert_eq!(queue(SQM, MILK), Queue::Sorted(20_000));
    for (from, to) in [
        ("wash", "nowash"),
        ("diffserv4", "diffserv8"),
        ("diffserv4 wash", "diffserv4 besteffort wash"),
        ("layer_cake.qos", "piece_of_cake.qos"),
        ("qdisc cake", "qdisc fq_codel"),
        ("squash_ingress 0", "squash_ingress 1"),
        ("enabled 1", "enabled 1\n option squash_dscp 0"),
    ] {
        assert_eq!(
            queue(&SQM.replace(from, to), MILK),
            Queue::Unsorted(Some(20_000)),
            "{to}"
        );
    }
    assert_eq!(
        queue(SQM, &MILK.replace("dscp_restore 1", "dscp_restore 0")),
        Queue::Unsorted(Some(20_000))
    );
    // Without a download speed sqm shapes uploads alone, so nothing puts a
    // download's mark back in the queue.
    for speed in ["download 0", "download fast", "download 20000001"] {
        assert_eq!(
            queue(&SQM.replace("download 20000", speed), MILK),
            Queue::Unsorted(None),
            "{speed}"
        );
    }
    assert_eq!(
        queue(&SQM.replace("enabled 1", "enabled 0"), MILK),
        Queue::Off
    );
}

#[test]
fn hardware_offloading_and_an_access_point_rule_it_out_with_or_without_a_queue() {
    let reason = |milk: &str, fw: &str| {
        off_reason(
            &Package::parse("milkflint", milk).unwrap(),
            &Package::parse("firewall", fw).unwrap(),
        )
    };
    let on = "config priorities 'priorities'\n option enabled 1\n";
    assert_eq!(reason(on, ""), None);
    assert_eq!(reason("", ""), Some("Off"));
    // The software path still passes both of the tables' hooks.
    let soft = "config defaults\n option flow_offloading 1\n";
    assert_eq!(reason(on, soft), None);
    let hard = format!("{soft} option flow_offloading_hw 1\n");
    let wed = format!("{on}config wifi 'wifi'\n option wed 1\n");
    for text in [reason(on, &hard), reason(&wed, soft)] {
        let text = text.unwrap();
        assert!(text.starts_with("Hardware offloading") && !text.contains("Smart Queue"));
    }
    let ap = format!("{on}config mode 'mode'\n option mode ap\n");
    assert!(reason(&ap, soft).unwrap().contains("access point"));
}

#[test]
fn a_queue_is_found_by_name_then_device_then_the_internet_connection() {
    let other = "config queue 'other'\n option interface br-guest\n option enabled 1\n option download 5000\n";
    let none = MILK
        .replace(" option queue eth1\n", "")
        .replace(" option interface eth1\n", "");
    // Only a queue that sorts gives downloads their mark back.
    for (queue, ways) in [
        (Queue::Sorted(1), Ways::Queue),
        (Queue::Unsorted(Some(1)), Ways::Any),
        (Queue::Off, Ways::Any),
    ] {
        assert!(queue.ways() == ways, "{queue:?}");
    }
    // Set up after the priorities were: nothing names it.
    assert_eq!(
        queue(&format!("{other}{SQM}"), &none),
        Queue::Sorted(20_000)
    );
    assert_eq!(queue(other, &none), Queue::Off);
    let renamed = SQM.replace("queue 'eth1'", "queue 'wan'");
    assert_eq!(queue(&renamed, MILK), Queue::Sorted(20_000));
    let elsewhere = SQM.replace("pppoe-wan", "wwan0");
    assert_eq!(queue(&elsewhere, &none), Queue::Off);
    let saved = MILK.replace("option interface eth1", "option interface wwan0");
    assert_eq!(
        queue(&elsewhere.replace("queue 'eth1'", "queue 'lte'"), &saved),
        Queue::Sorted(20_000)
    );
    // One that's saved doesn't stand for any other.
    assert_eq!(
        queue(&format!("{other}{renamed}"), MILK),
        Queue::Sorted(20_000)
    );
    // A named queue that's off doesn't hide the one that's on.
    let both = format!(
        "{}{}",
        SQM.replace("enabled 1", "enabled 0"),
        SQM.replace("queue 'eth1'", "queue 'new'")
    );
    assert_eq!(queue(&both, MILK), Queue::Sorted(20_000));
    let milk = Package::parse("milkflint", MILK).unwrap();
    assert_eq!(
        Queue::read(None, &milk, &BTreeSet::from(["eth1"]), false),
        Queue::Off
    );
}

#[test]
fn large_downloads_need_a_speed_and_swarms_do_not() {
    let read = |options: &str, queue: Queue| {
        let milk = Package::parse(
            "milkflint",
            &format!("config priorities 'priorities'\n{options}"),
        )
        .unwrap();
        queue
            .line(&milk)
            .and_then(|kbit| Policy::read(&milk, kbit))
            .map(|p| (p.kbit, p.downloads, p.p2p))
    };
    let on = Mode::Background;
    assert_eq!(read("", Queue::Off), Ok((0, Mode::Off, on)));
    let set = " option line_down 250000\n";
    assert_eq!(read(set, Queue::Off), Ok((250_000, on, on)));
    assert_eq!(read(set, Queue::Unsorted(None)), Ok((250_000, on, on)));
    // Smart Queue's own speed is the line's while it runs.
    assert_eq!(read(set, Queue::Sorted(20_000)), Ok((20_000, on, on)));
    assert_eq!(
        read(set, Queue::Unsorted(Some(30_000))),
        Ok((30_000, on, on))
    );
    for bad in ["0", "-5", "90.5", "10000001", "fast"] {
        assert!(
            read(&format!(" option line_down {bad}\n"), Queue::Off).is_err(),
            "{bad}"
        );
    }
    assert!(read(" list line_down 250000\n", Queue::Off).is_err());
    // A download at any pace is none of the detector's business without one.
    let milk = Package::parse("milkflint", "config priorities 'priorities'\n").unwrap();
    let p = Policy::read(&milk, 0).unwrap();
    assert!(replay(&p, &[flow(1)], 9_000_000).is_empty());
}

#[test]
fn independent_background_modes_pick_only_the_requested_connections() {
    let mut p = policy("[]");
    let mut d = Detector::default();
    let file = Flow {
        sport: 32199,
        ..flow(11)
    };
    let history = |t| {
        let mut samples: HashMap<_, _> = (1..=10)
            .map(|i| (flow(i), point(t, 15 + t * 60_000, 22 + t * 4000)))
            .collect();
        let _old = samples.insert(file, point(t, 100 + t * 8000, 10 + t * 7_000_000));
        samples
    };
    for t in 0..5 {
        drop(d.update(&p, history(t)));
    }
    p.p2p = Mode::Observe;
    let downloads = d.update(&p, history(5));
    assert_eq!(downloads.len(), 11);
    assert!(downloads.iter().all(|h| h.background == (h.flow == file)));
    p.p2p = Mode::Background;
    p.downloads = Mode::Observe;
    let peers = d.update(&p, history(6));
    assert_eq!(peers.len(), 11);
    assert!(peers.iter().all(|h| h.background == (h.flow != file)));
    // A sample gap must force new evidence for both detectors.
    assert!(d.update(&p, history(10)).is_empty());
}

#[test]
fn protected_cloud_stream_leaves_other_services_eligible() {
    let p = policy(
        r#"[
      {"enabled":true,"device":"02:00:00:00:00:50","priority":"video","protocol":"udp","ports":"47998-48010","subnet":"198.18.0.0/24"},
      {"enabled":true,"device":"192.168.1.77","priority":"normal","protocol":"any","ports":"","subnet":""}
    ]"#,
    );
    let mac = Some("02:00:00:00:00:50");
    let cloud = Flow {
        udp: true,
        dport: 48000,
        ..flow(1)
    };
    assert!(p.protected(cloud, mac));
    assert!(!p.protected(cloud, Some("02:00:00:00:00:51")));
    assert!(!p.protected(
        Flow {
            dport: 48011,
            ..cloud
        },
        mac
    ));
    assert!(!p.protected(flow(1), mac));
    assert!(p.protected(
        Flow {
            src: "192.168.1.77".parse().unwrap(),
            ..flow(1)
        },
        None
    ));
    assert!(
        nft::render(&layout(), &p)
            .contains("th dport 47998-48010 counter name rule_0 ip dscp set 34 return")
    );
}

#[test]
fn only_active_mark_rules_on_an_active_zone_exclude_devices_from_the_queue() {
    let fw = Package::parse(
        "firewall",
        "config zone\n option name old\n option enabled off\n list network lan\n\
         config zone\n option name lan\n list network lan\n\
         config rule\n option src old\n option dest *\n option target MARK\n list src_mac 02:00:00:00:00:11\n\
         config rule\n option src lan\n option dest *\n option target mark\n list src_mac 02:00:00:00:00:22\n\
         config rule\n option src lan\n option dest *\n option target MARK\n option enabled false\n list src_mac 02:00:00:00:00:33\n",
    ).unwrap();
    let dump =
        json!({"interface":[{"interface":"lan","up":true,"proto":"static","l3_device":"br-lan"}]});
    let addresses =
        json!([{"ifname":"br-lan","addr_info":[{"local":"192.168.1.1","prefixlen":24}]}]);
    let net = Package::parse("network", "").unwrap();
    let layout = Layout::read(&fw, &net, &dump, &addresses, Ways::Queue).unwrap();
    let lan = &layout.lans["br-lan"];
    assert!(!lan.skipped(Some("02:00:00:00:00:11")));
    assert!(lan.skipped(Some("02:00:00:00:00:22")));
    assert!(!lan.skipped(Some("02:00:00:00:00:33")));
}

/// Where fw4 puts a MARK rule, from `fw4 print`: only in `mangle_prerouting`
/// does it come before the route is chosen.
#[test]
fn only_a_mark_from_a_networks_zone_to_anywhere_can_change_its_route() {
    let dump =
        json!({"interface":[{"interface":"lan","up":true,"proto":"static","l3_device":"br-lan"}]});
    let addresses =
        json!([{"ifname":"br-lan","addr_info":[{"local":"192.168.1.1","prefixlen":24}]}]);
    let net = Package::parse("network", "").unwrap();
    for (from_to, chain, steers) in [
        ("option src lan\n option dest *", "mangle_prerouting", true),
        ("option src lan", "mangle_input", false),
        ("option src lan\n option dest wan", "mangle_forward", false),
        ("option src *\n option dest *", "mangle_forward", false),
        ("option src *", "mangle_input", false),
        (
            "option src *\n option dest wan",
            "mangle_postrouting",
            false,
        ),
        ("", "mangle_output", false),
        ("option dest *", "mangle_output", false),
        ("option dest wan", "mangle_output", false),
        ("option src ''\n option dest *", "mangle_output", false),
        // another zone's
        ("option src wan\n option dest *", "mangle_prerouting", false),
        // fw4 leaves these out, and says so
        ("list src lan\n option dest *", "none", false),
        ("option src lan\n list dest *", "none", false),
        ("option src !lan\n option dest *", "none", false),
    ] {
        let fw = Package::parse(
            "firewall",
            &format!(
                "config zone\n option name lan\n list network lan\n\
                 config zone\n option name wan\n option masq 1\n list network wan\n\
                 config rule\n option target MARK\n option set_mark 1\n option dscp EF\n {from_to}\n"
            ),
        )
        .unwrap();
        let read = |ways| Layout::read(&fw, &net, &dump, &addresses, ways);
        let what = format!("{from_to:?} is in {chain}");
        let queue = read(Ways::Queue).unwrap();
        assert_eq!(queue.lans["br-lan"].skipped(None), steers, "{what}");
        assert_eq!(queue.warning.is_some(), steers, "{what}");
        assert_eq!(read(Ways::Any).is_err(), steers, "{what}");
    }
}

#[test]
fn skip_ambiguous_vpn_clients_and_reject_custom_routes_and_multiple_wans() {
    let fw = Package::parse(
        "firewall",
        "
        config zone
            option name lan
            list network lan
        config rule 'vpn'
            option target MARK
            option src lan
            option dest *
            list src_mac '!02:00:00:00:00:44'
    ",
    )
    .unwrap();
    let mut dump = json!({"interface":[
        {"interface":"lan","up":true,"proto":"static","l3_device":"br-lan"},
        {"interface":"wan","up":true,"l3_device":"wan0","route":[{"mask":0}]}
    ]});
    let addresses =
        json!([{"ifname":"br-lan","addr_info":[{"local":"192.168.1.1","prefixlen":24}]}]);
    let net = Package::parse("network", "").unwrap();
    let layout = Layout::read(&fw, &net, &dump, &addresses, Ways::Queue).unwrap();
    let lan = &layout.lans["br-lan"];
    assert!(layout.warning.is_some());
    assert!(lan.skipped(None));
    assert!(lan.skipped(Some("02:00:00:00:00:45")));
    assert!(!lan.skipped(Some("02:00:00:00:00:44")));
    let batch = nft::render(&layout, &policy("[]"));
    assert!(batch.contains("ether saddr != { 02:00:00:00:00:44 } return"));
    let custom = Package::parse("network", "config rule6 'route'\n option lookup 44\n").unwrap();
    assert!(Layout::read(&fw, &custom, &dump, &addresses, Ways::Queue).is_err());
    dump["interface"].as_array_mut().unwrap().push(json!({
        "interface":"wan2","up":true,"l3_device":"wan1","route":[{"mask":0}]
    }));
    assert!(Layout::read(&fw, &net, &dump, &addresses, Ways::Queue).is_err());
}

/// Two default routes, a VPN's rules and an exit node: `(firewall, network, dump, addresses)`.
fn many_ways() -> (Package, Package, Value, Value) {
    let fw = Package::parse("firewall", "config zone\n option name lan\n list network lan\nconfig zone\n option name guest\n list network guest\nconfig rule 'wg_out_mark_lan'\n option target MARK\n option src lan\n option dest *\n list src_mac 02:00:00:00:00:88\n").unwrap();
    let net = Package::parse("network", "config rule 'wg_out_via'\n option mark 0x10000000/0xf0000000\n option lookup 2100\nconfig rule 'office'\n option src 192.168.1.9\n option lookup 44\n").unwrap();
    let dump = json!({"interface":[
        {"interface":"lan","up":true,"proto":"static","l3_device":"br-lan"},
        {"interface":"guest","up":true,"proto":"static","l3_device":"br-guest"},
        {"interface":"wan","up":true,"proto":"static","l3_device":"eth1","route":[{"mask":0}]},
        {"interface":"wwan","up":true,"l3_device":"wwan0","route":[{"mask":0}]},
        {"interface":"down","up":false,"l3_device":"eth2","route":[{"mask":0}]},
        tunnel("wg_out", 2100)
    ]});
    let addresses = json!([
        {"ifname":"br-lan","addr_info":[{"local":"192.168.1.1","prefixlen":24}]},
        {"ifname":"br-guest","addr_info":[{"local":"192.168.2.1","prefixlen":24}]},
        {"ifname":"eth1","addr_info":[{"local":"198.51.100.2","prefixlen":24}]}
    ]);
    (fw, net, dump, addresses)
}

#[test]
fn a_home_with_no_vpn_has_no_device_left_out() {
    let zone = "config zone\n option name lan\n list network lan\n";
    let fw = Package::parse("firewall", zone).unwrap();
    let net = Package::parse("network", "").unwrap();
    let dump =
        json!({"interface":[{"interface":"lan","up":true,"proto":"static","l3_device":"br-lan"}]});
    let ips = json!([{"ifname":"br-lan","addr_info":[{"local":"192.168.1.1","prefixlen":24}]}]);
    let layout = Layout::read(&fw, &net, &dump, &ips, Ways::Queue).unwrap();
    assert_eq!(layout.warning, None);
}

#[test]
fn a_way_out_has_a_devices_name() {
    let way = |dev: &str| {
        let wan = json!({"interface":"wan","up":true,"l3_device":dev,"route":[{"mask":0}]});
        lan::wans(&json!({"interface":[wan]})).len()
    };
    for dev in ["eth1", "pppoe-wan_4.301"] {
        assert_eq!(way(dev), 1, "{dev}");
    }
    for dev in ["", "sixteen-letters1", "eth 1", "eth1\"", "größe"] {
        assert_eq!(way(dev), 0, "{dev}");
    }
}

/// A WireGuard tunnel of Send through a VPN, as netifd has it. The table its
/// routes are in is the interface's, and no route says it.
fn tunnel(name: &str, table: u32) -> Value {
    json!({
        "interface": name, "up": true, "l3_device": name, "proto": "wireguard",
        "ip4table": table, "ip6table": table, "metric": 0,
        "ipv4-address": [ { "address": "10.2.0.2", "mask": 32 } ],
        "route": [
            { "target": "::", "mask": 0, "nexthop": "::", "source": "::/0" },
            { "target": "0.0.0.0", "mask": 0, "nexthop": "0.0.0.0", "source": "0.0.0.0/0" },
        ],
    })
}

/// A line on a VLAN and two such tunnels, each for one TV: `(firewall,
/// network, dump)`, as that page saves them.
pub(crate) fn tvs_on_two_tunnels() -> (String, String, Value) {
    let mut fw = vec![
        "config zone\n option name lan\n list network lan\n\
                  config zone\n option name wan\n option masq 1\n list network wan\n"
            .to_owned(),
    ];
    let mut net = Vec::new();
    for (name, slot, tv) in [("wg_out", 1, 51), ("wg_out2", 2, 52)] {
        let mark = format!("option mark 0x{slot}0000000/0xf0000000");
        let table = 2099 + slot;
        fw.push(format!(
            "config zone '{name}'\n option name {name}\n list network {name}\n option masq 1\n\
             config rule '{name}_mark_lan'\n option src lan\n option dest *\n option proto all\n \
             list src_mac 02:00:00:00:00:{tv}\n option target MARK\n \
             option set_xmark 0x{slot}0000000/0xf0000000\n\
             config rule '{name}_leak_lan'\n option src lan\n option dest wan\n {mark}\n option target DROP\n"
        ));
        net.push(format!(
            "config interface '{name}'\n option proto wireguard\n option ip4table {table}\n option ip6table {table}\n\
             config rule '{name}_main'\n {mark}\n option lookup main\n option suppress_prefixlength 0\n\
             config rule '{name}_via'\n {mark}\n option lookup {table}\n\
             config rule '{name}_kill'\n {mark}\n option action unreachable\n\
             config rule6 '{name}_main6'\n {mark}\n option lookup main\n option suppress_prefixlength 0\n\
             config rule6 '{name}_kill6'\n {mark}\n option action unreachable\n\
             config rule '{name}_out'\n option out {name}\n option lookup {table}\n"
        ));
    }
    let dump = json!({ "interface": [
        { "interface": "lan", "up": true, "proto": "static", "l3_device": "br-lan", "route": [] },
        { "interface": "wan", "up": true, "proto": "dhcp", "l3_device": "eth1.31", "device": "eth1.31",
          "metric": 0,
          "route": [ { "target": "0.0.0.0", "mask": 0, "nexthop": "203.0.113.1", "source": "203.0.113.9/32" } ] },
        tunnel("wg_out", 2100),
        tunnel("wg_out2", 2101),
    ] });
    (fw.concat(), net.concat(), dump)
}

#[test]
fn a_way_out_has_its_default_route_in_the_main_table() {
    let (v4, v6) = ("0.0.0.0", "::");
    for (tables, routes, counts) in [
        (json!({}), json!([[v4]]), true),
        (json!({}), json!([[v6]]), true),
        (
            json!({"ip4table":2100,"ip6table":2100}),
            json!([[v4], [v6]]),
            false,
        ),
        // each family's own
        (json!({"ip4table":2100}), json!([[v4]]), false),
        (json!({"ip4table":2100}), json!([[v4], [v6]]), true),
        (json!({"ip6table":2100}), json!([[v6]]), false),
        (json!({"ip6table":2100}), json!([[v4], [v6]]), true),
        // main by its name: netifd has looked its number up
        (json!({"ip4table":254,"ip6table":254}), json!([[v4]]), true),
        (json!({"ip4table":254,"ip6table":254}), json!([[v6]]), true),
        // a table of the route's own, as an OpenVPN tunnel's
        (json!({}), json!([[v4, 2101], [v6, 2101]]), false),
        (json!({"ip4table":254}), json!([[v4, 2101]]), false),
        (json!({"ip4table":2100}), json!([[v4, 254]]), true),
    ] {
        let mut way = json!({"interface":"wg_out","up":true,"l3_device":"wg_out"});
        for (key, table) in tables.as_object().unwrap() {
            way[key] = table.clone();
        }
        way["route"] = routes
            .as_array()
            .unwrap()
            .iter()
            .map(|r| {
                let mut route = json!({"target":r[0],"mask":0});
                if let Some(table) = r.get(1) {
                    route["table"] = table.clone();
                }
                route
            })
            .collect();
        let dump = json!({ "interface": [way] });
        assert_eq!(lan::wans(&dump).len(), usize::from(counts), "{dump}");
    }
}

#[test]
fn tunnels_for_the_tvs_leave_a_consoles_rules_in_place() {
    let (fw, net, mut dump) = tvs_on_two_tunnels();
    let fw = Package::parse("firewall", &fw).unwrap();
    let net = Package::parse("network", &net).unwrap();
    let addresses = json!([
        {"ifname":"br-lan","addr_info":[{"local":"192.168.1.1","prefixlen":24}]},
        {"ifname":"wg_out","addr_info":[{"local":"10.2.0.2","prefixlen":32}]}
    ]);
    let read = |dump: &Value| Layout::read(&fw, &net, dump, &addresses, Ways::Queue);
    assert_eq!(lan::wans(&dump), BTreeSet::from(["eth1.31"]));
    let layout = read(&dump).unwrap();
    let lan = &layout.lans["br-lan"];
    assert!(!lan.skipped(Some("02:00:00:00:00:50")));
    assert!(lan.skipped(Some("02:00:00:00:00:51")));
    assert!(lan.skipped(Some("02:00:00:00:00:52")));
    assert!(layout.warning.is_some());
    // A tunnel in the main table takes everyone's traffic, for one family or both.
    let several = Err("Multiple internet connections are active");
    for key in ["ip4table", "ip6table"] {
        let mut one = dump.clone();
        let _table = one["interface"][2].as_object_mut().unwrap().remove(key);
        assert_eq!(read(&one).map(drop), several, "{key}");
    }
    // So does a second line, beside the tunnels.
    dump["interface"].as_array_mut().unwrap().push(json!({
        "interface":"wwan","up":true,"proto":"dhcp","l3_device":"wwan0","metric":20,
        "route":[{"target":"0.0.0.0","mask":0,"nexthop":"192.0.2.1","source":"192.0.2.7/32"}]
    }));
    assert_eq!(read(&dump).map(drop), several);
}

#[test]
fn without_a_queue_every_way_out_is_covered() {
    let (fw, net, dump, addresses) = many_ways();
    assert_eq!(lan::wans(&dump), BTreeSet::from(["eth1", "wwan0"]));
    assert!(Layout::read(&fw, &net, &dump, &addresses, Ways::Queue).is_err());
    let layout = Layout::read(&fw, &net, &dump, &addresses, Ways::Any).unwrap();
    assert_eq!(layout.warning, None);
    assert!(layout.lans.values().all(|l| l.skip.is_empty()));
    assert_eq!(layout.lans.len(), 2);
    // Only what goes by the marks themselves is in the way.
    let by_mark = |fw: &str, net: &str| {
        let fw = Package::parse(
            "firewall",
            &format!("config zone\n option name lan\n list network lan\n{fw}"),
        )
        .unwrap();
        let net = Package::parse("network", net).unwrap();
        Layout::read(&fw, &net, &dump, &addresses, Ways::Any).is_err()
    };
    assert!(!by_mark("", ""));
    for (off, refused) in [("", true), (" option disabled 1\n", false)] {
        let net = format!("config rule6 'calls'\n option tos 184\n option lookup 44\n{off}");
        assert_eq!(by_mark("", &net), refused);
    }
    for (off, refused) in [
        ("", true),
        (" option enabled 0\n", false),
        (" option enabled off\n", false),
    ] {
        let fw = format!(
            "config rule\n option src lan\n option dest *\n option target MARK\n option dscp EF\n option set_mark 1\n{off}"
        );
        assert_eq!(by_mark(&fw, ""), refused);
        assert_eq!(by_mark(&fw.replace("MARK", "mark"), ""), refused);
    }
}

#[test]
fn tailscale_leaves_the_queue_alone_except_for_an_exit_nodes_networks() {
    let (fw, _, mut dump, addresses) = many_ways();
    let _wwan = dump["interface"].as_array_mut().unwrap().remove(3);
    let page = "config rule 'tailscale_local'\n option lookup main\nconfig rule6 'tailscale_tailnet6'\n option mark 0x80000/0xff0000\n option invert 1\nconfig rule 'tailscale_own'\n option mark 0x80000/0xff0000\nconfig rule 'tailscale_after'\n option lookup main\n";
    let read = |net: &str| {
        let net = Package::parse("network", net).unwrap();
        Layout::read(&fw, &net, &dump, &addresses, Ways::Queue)
    };
    let layout = read(page).unwrap();
    assert!(!layout.lans["br-lan"].skipped(Some("02:00:00:00:00:01")));
    let exit = format!(
        "{page}config rule 'tailscale_exit_guest'\n option in guest\n option lookup 52\nconfig rule 'tailscale_rest'\n option goto 5300\n"
    );
    let layout = read(&exit).unwrap();
    assert!(layout.warning.is_some());
    assert!(!layout.lans["br-lan"].skipped(Some("02:00:00:00:00:01")));
    assert!(layout.lans["br-guest"].skipped(Some("02:00:00:00:00:01")));
    let batch = nft::render(&layout, &policy("[]"));
    let guest = batch.split("device \"br-guest\"").nth(1).unwrap();
    let whole = "ip6 daddr @local6 return\nreturn\n";
    assert!(guest.contains(whole));
    let home = batch.split("device \"br-lan\"").nth(1).unwrap();
    assert!(!home.contains(whole));
    // The VPN page's are for the devices left out already.
    let vpn = "config rule 'wg_out_via'\n option mark 0x10000000/0xf0000000\n option lookup 2100\n";
    assert!(read(vpn).is_ok());
    assert!(read(&vpn.replace("_via", "_mine")).is_err());
    // A rule of someone's own is still refused.
    assert!(read(&format!("{exit}config rule 'mine'\n option in lan\n")).is_err());
}

#[test]
fn a_downloads_mark_is_written_on_its_way_out_to_each_network() {
    let layout = layout();
    let table = restore::render(&layout);
    // The set of a rule reads a connection from the end that opened it, and
    // the set of a reply from the other.
    for phrase in [
        "destroy table netdev mf_priorities\ntable netdev mf_priorities {",
        "hook ingress device \"br-lan.21\" priority -9;",
        "hook egress device \"br-lan.21\" priority 0;",
        "hook egress device \"br-guest\" priority 0;",
        "ip saddr 192.168.2.0/24 goto learn4",
        "ip6 saddr 2001:db8:1::/64 goto learn6",
        "ip daddr @local4 return",
        "update @marked4 { ip daddr . ip saddr . meta l4proto . th dport . th sport }",
        "ip6 saddr . ip6 daddr . meta l4proto . th sport . th dport @marked6 goto restore6",
        "ip dscp 0 return",
        "@nh,8,1 1 update @bit32_4 { ip daddr",
        "@nh,13,1 0 delete @bit1_4 { ip daddr",
        "@nh,4,1 1 update @bit32_6 { ip6 daddr",
        "@nh,9,1 1 update @bit1_6 { ip6 daddr",
        "@bit1_4 ip dscp set ip dscp | 1",
    ] {
        assert!(table.contains(phrase), "{phrase}");
    }
    // Marks only: never ECN, and nothing that could drop or redirect.
    for forbidden in ["ecn", "mark set", "ct ", "drop", "reject", "priority set"] {
        assert!(!table.contains(forbidden), "{forbidden}");
    }
    // A mark's bits are in place before the connection is looked for by it.
    let learn = table.split("chain learn4 {").nth(1).unwrap();
    let learn = learn.split_once("\n}\n").unwrap().0;
    let at = |s: &str| learn.find(s).unwrap();
    assert!(at("@bit1_4") < at("update @marked4"));
    assert!(at("update @marked4") < at("update @noted4"));
    // nft 1.1 gets both of these wrong: a masked IPv6 mark never matches, and
    // listing a set with a mark in its key ends in an abort.
    assert!(!table.contains("dscp &"));
    let keys: Vec<_> = table.lines().filter(|l| l.starts_with("set ")).collect();
    assert_eq!(keys.len(), 18);
    assert!(keys.iter().all(|l| !l.contains("dscp")), "{keys:?}");
    assert!(!table.contains(". ip dscp") && !table.contains(". ip6 dscp"));
    // One that stops marking is learned again at once when it starts again.
    let forget = table.split("chain forget6 {").nth(1).unwrap();
    let forget = forget.split_once("\n}\n").unwrap().0;
    for set in ["marked6", "noted6", "bit32_6", "bit1_6"] {
        assert!(
            forget.contains(&format!("delete @{set} {{ ip6 daddr")),
            "{set}"
        );
    }
}

#[test]
fn named_game_rules_match_only_the_selected_device_and_both_disjoint_udp_ranges() {
    let rules = ["5000-5500", "7000-8000"].map(|ports| {
        json!({
            "name":"League of Legends", "device":"192.168.1.50", "enabled":true,
            "protocol":"udp","ports":ports,"priority":"gaming","preset":true,"subnet":""
        })
    });
    let p = policy(&json!(rules).to_string());
    let batch = nft::render(&layout(), &p);
    assert!(!batch.contains("League of Legends"));
    for range in ["5000-5500", "7000-8000"] {
        assert!(batch.contains(&format!(
            "ip saddr 192.168.1.50 meta l4proto udp th dport {range} counter"
        )));
    }
    for port in [4999, 5000, 5500, 5501, 6999, 7000, 8000, 8001] {
        let f = Flow {
            udp: true,
            dport: port,
            ..flow(2)
        };
        assert_eq!(
            p.protected(f, None),
            matches!(port,5000..=5500 | 7000..=8000)
        );
        assert!(!p.protected(Flow { udp: false, ..f }, None));
        assert!(!p.protected(
            Flow {
                src: "192.168.1.51".parse().unwrap(),
                ..f
            },
            None
        ));
    }
}

#[test]
fn custom_and_automatic_classification_work_independently() {
    let rule = r#"[{"enabled":true,"device":"192.168.1.50","name":"Game","protocol":"udp","ports":"7000-8000","subnet":"","priority":"gaming","preset":true}]"#;
    for (auto, custom) in [(false, true), (true, false), (true, true)] {
        let config = Package::parse("milkflint", &format!("config priorities 'priorities'\n option rules '{rule}'\n option automatic '{}'\n option custom '{}'\n option downloads 'background'\n option p2p 'observe'\n",u8::from(auto),u8::from(custom))).unwrap();
        let p = Policy::read(&config, 20000).unwrap();
        let batch = nft::render(&layout(), &p);
        assert_eq!(batch.contains("th dport 7000-8000"), custom);
        assert_eq!(batch.contains("counter rule_0"), custom);
        assert_eq!(batch.contains("ip daddr @teams4"), auto);
        assert_eq!(batch.contains("set zoom6"), auto);
        assert_eq!(batch.contains("set bulk4"), auto);
        assert_eq!(p.downloads == Mode::Background, auto);
        assert_eq!(p.p2p == Mode::Observe, auto);
        assert_eq!(
            p.protected(
                Flow {
                    udp: true,
                    dport: 7500,
                    ..flow(1)
                },
                None
            ),
            custom
        );
        assert_eq!(
            p.protected(
                Flow {
                    udp: true,
                    dst: "52.112.1.1".parse().unwrap(),
                    dport: 3478,
                    sport: 50000,
                    ..flow(1)
                },
                None
            ),
            auto
        );
    }
}

fn marked_policy(mark: &str, other: &str) -> Result<Policy> {
    let rules = format!(
        r#"[{{"enabled":true,"device":"any","protocol":"tcp","ports":"443","subnet":"","priority":"background","matchDscp":{mark}}}]"#
    );
    let config = Package::parse(
        "milkflint",
        &format!("config priorities 'priorities'\n option rules '{rules}'\n{other}\n"),
    )
    .map_err(|_| "Invalid test configuration")?;
    Policy::read(&config, 20_000)
}

#[test]
fn exact_marking_checks_both_families_before_reset_and_keeps_unmarked_flows_eligible() {
    for bad in ["-1", "null", "64", "1.5", "true", r#""46""#] {
        assert!(marked_policy(bad, "").is_err());
    }
    for dscp in 0..64 {
        let policy = marked_policy(&dscp.to_string(), "").unwrap();
        assert_eq!(policy.protected(flow(1), None), dscp == 0);
        let batch = nft::render(&layout(), &policy);
        for ip in ["ip", "ip6"] {
            let expr = format!(
                "{ip} dscp {dscp} meta l4proto tcp th dport 443 counter name rule_0 {ip} dscp set 1 return"
            );
            assert_eq!(batch.matches(&expr).count(), 2);
            assert!(
                batch.find(&expr).unwrap() < batch.find(&format!("{ip} dscp != 0 return")).unwrap()
            );
        }
    }
    let config=Package::parse("milkflint",r#"config priorities 'priorities'
    option rules '[{"enabled":true,"device":"any","protocol":"udp","ports":"19132","subnet":"","priority":"gaming","preset":true,"matchDscp":46}]'
    "#).unwrap();
    assert!(Policy::read(&config, 20_000).is_err());
}

#[test]
fn individual_trust_is_main_lan_only_and_after_explicit_rules() {
    let plain = marked_policy("1", "").unwrap();
    assert!(plain.watch);
    assert!(!plain.trust.active());
    let batch = nft::render(&layout(), &plain);
    assert!(!batch.contains("ignored_client"));
    assert!(batch.contains("timeout 1m; size 256;"));
    assert!(batch.contains("jump home4\nip dscp 32 update @watch_game"));
    assert!(batch.contains("ip6 dscp 46 update @watch_voice"));
    let list = r#" option trust_exceptions '["02:00:00:00:00:50","192.168.1.55","2001:db8:1::2"]'"#;
    for default in ["0", "1"] {
        let policy = marked_policy(
            "46",
            &format!(" option trust_devices '{default}'\n option watch_priority '0'\n{list}"),
        )
        .unwrap();
        let batch = nft::render(&layout(), &policy);
        assert!(!batch.contains("watch_") && !batch.contains("measured_"));
        for (ip, family, address) in [("ip", "4", "192.168.1.55"), ("ip6", "6", "2001:db8:1::2")] {
            let main = batch
                .split_once(&format!("chain home{family} {{"))
                .unwrap()
                .1;
            let (home, other) = main.split_once(&format!("chain guest{family} {{")).unwrap();
            assert!(
                !other
                    .split_once("\n}")
                    .unwrap()
                    .0
                    .contains("ignored_client")
            );
            assert!(home.find("rule_0").unwrap() < home.find("ignored_client").unwrap());
            assert!(home.find("ignored_client").unwrap() < home.find("reset_client").unwrap());
            if default == "0" {
                assert!(home.contains(&format!("{ip} dscp != 0 ether saddr != {{ 02:00:00:00:00:50 }} {ip} saddr != {{ {address} }} counter name ignored_client")));
            } else {
                assert_eq!(home.matches("ignored_client").count(), 2);
                assert!(home.contains(&format!(
                    "{ip} dscp != 0 {ip} saddr {{ {address} }} counter name ignored_client"
                )));
            }
        }
    }
    // only a MAC address: nothing to say of the others
    let mac = r#" option trust_devices '1'
        option trust_exceptions '["02:00:00:00:00:50"]'"#;
    let batch = nft::render(&layout(), &marked_policy("46", mac).unwrap());
    assert!(batch.contains("ether saddr { 02:00:00:00:00:50 } counter name ignored_client"));
    assert!(!batch.contains("saddr {  }"), "{batch}");
    for bad in [
        " option trust_devices 'yes'",
        " option watch_priority '2'",
        " option trust_exceptions 'bad'",
        r#" option trust_exceptions '["any"]'"#,
        r#" option trust_exceptions '["192.168.1.1/32"]'"#,
    ] {
        assert!(marked_policy("0", bad).is_err());
    }
    let long = serde_json::to_string(&vec!["192.168.1.100"; 65]).unwrap();
    assert!(marked_policy("0", &format!(" option trust_exceptions '{long}'")).is_err());
}

#[test]
fn a_swarms_size_and_pace_come_from_the_settings() {
    let read = |extra: &str| {
        let config = Package::parse(
            "milkflint",
            &format!("config priorities 'priorities'\n option p2p 'background'\n{extra}"),
        )
        .unwrap();
        Policy::read(&config, 20_000)
    };
    let usual = read("").unwrap();
    assert_eq!(
        (usual.swarm_peers, usual.swarm_kbit),
        (10, policy::SWARM_KBIT)
    );
    assert_eq!(u64::try_from(usual.swarm_peers), Ok(policy::SWARM_PEERS));
    let own = read(" option p2p_min_peers '4'\n option p2p_min_kbit '400'\n").unwrap();
    assert_eq!((own.swarm_peers, own.swarm_kbit), (4, 400));
    for bad in [
        " option p2p_min_peers '2'\n",
        " option p2p_min_peers '101'\n",
        " option p2p_min_peers 'ten'\n",
        " option p2p_min_peers '+10'\n",
        " option p2p_min_kbit '99'\n",
        " option p2p_min_kbit '1000001'\n",
        " option p2p_min_kbit '2e3'\n",
        " option p2p_min_kbit '20000000000000000000000'\n",
        " option p2p_min_kbit '00000400'\n",
    ] {
        assert!(read(bad).is_err(), "{bad}");
    }
    let most = read(" option p2p_min_kbit '1000000'\n").unwrap();
    assert_eq!(most.swarm_kbit, 1_000_000);
    let peers = |n: u16| -> Vec<Flow> {
        (1..=n)
            .map(|i| Flow {
                udp: true,
                dport: 40000,
                ..flow(i)
            })
            .collect()
    };
    // four peers at 60 kB a tick each: 960 kbit/s between them
    assert!(replay(&usual, &peers(4), 60_000).is_empty());
    assert_eq!(replay(&own, &peers(4), 60_000).len(), 4);
    assert!(replay(&own, &peers(3), 60_000).is_empty());
    // the pace: 400 kbit/s is 100 kB a tick between the four
    assert!(replay(&own, &peers(4), 24_000).is_empty());
    assert_eq!(replay(&own, &peers(4), 25_000).len(), 4);
    // a higher floor leaves alone what the usual one takes
    let high = read(" option p2p_min_kbit '8000'\n").unwrap();
    assert_eq!(replay(&usual, &peers(10), 60_000).len(), 10);
    assert!(replay(&high, &peers(10), 60_000).is_empty());
}

// Feed *increments* so these traces read like interval samples. Start with
// old counters already high to catch accidental use of lifetime totals.
fn trace(p: &Policy, f: Flow, intervals: &[(u64, u64, u64)]) -> Vec<Vec<Hit>> {
    let mut d = Detector::default();
    let mut s = point(0, 80_000, 500_000_000);
    assert!(d.update(p, HashMap::from([(f, s)])).is_empty());
    intervals
        .iter()
        .map(|&(ms, up, down)| {
            s.ms += ms;
            s.up += up;
            s.down += down;
            d.update(p, HashMap::from([(f, s)]))
        })
        .collect()
}

#[test]
fn fast_download_uses_both_elapsed_intervals_and_respects_modes() {
    let mut p = policy("[]");
    p.kbit = 500_000;
    // 300 Mbit/s on a 500 Mbit/s line, with jitter either side of 2 s.
    let mut times = [(1800, 100_000, 67_500_000), (2200, 100_000, 82_500_000)];
    let tcp = flow(1);
    let hits = trace(&p, tcp, &times);
    assert!(hits[0].is_empty());
    assert!(hits[1][0].background && hits[1][0].download);
    let udp = Flow { udp: true, ..tcp };
    assert!(!trace(&p, udp, &times)[1][0].background);
    p.downloads = Mode::Observe;
    assert!(!trace(&p, tcp, &times)[1][0].background);
    p.downloads = Mode::Off;
    assert!(trace(&p, tcp, &times)[1].is_empty());
    p.downloads = Mode::Background;
    times[1].2 -= 1;
    assert!(trace(&p, tcp, &times)[1].is_empty());
    times[1] = (2200, 12_000_000, 82_500_000);
    assert!(trace(&p, tcp, &times)[1].is_empty());
    // at the same pace, but a look that came late
    times[1] = (4000, 100_000, 150_000_000);
    assert!(trace(&p, tcp, &times)[1].is_empty());
}

#[test]
fn bursts_and_old_totals_cannot_supply_missing_evidence() {
    let mut p = policy("[]");
    p.kbit = 200_000;
    let burst = (2000, 100_000, 45_000_000);
    let trickle = (2000, 100, 10_000);
    // Over 25% on average, but alternating full-speed video segments
    // and pauses. No pair qualifies and the lower tail stays small.
    let segments = [burst, trickle].repeat(20);
    assert!(trace(&p, flow(1), &segments).iter().all(Vec::is_empty));
    // One stall in a sustained transfer is acceptable.
    let steady = (2000, 100_000, 17_000_000);
    let hits = trace(&p, flow(1), &[steady, trickle, steady, steady, steady]);
    assert!(hits[..4].iter().all(Vec::is_empty));
    assert!(hits[4][0].background);
    // One look at traffic both ways decides nothing.
    let both = (2000, 10_000_000, 17_000_000);
    let hits = trace(&p, flow(1), &[steady, steady, steady, steady, both]);
    assert!(hits.iter().all(Vec::is_empty));
    // A single missed scan cannot stand in for two observations.
    let gap = (4600, 100_000, 100_000_000);
    let hits = trace(&p, flow(1), &[burst, gap, burst, burst]);
    assert!(hits[..3].iter().all(Vec::is_empty));
    assert!(hits[3][0].background);
}

#[test]
fn slow_line_needs_continuous_pressure_and_fresh_bytes() {
    let mut p = policy("[]");
    p.kbit = 8_000;
    let half = (2000, 20_000, 1_000_000);
    let mut samples = [half; 8];
    let hits = trace(&p, flow(1), &samples);
    assert!(hits[..7].iter().all(Vec::is_empty));
    assert!(hits[7][0].background);
    samples[1].2 -= 1;
    assert!(trace(&p, flow(1), &samples).iter().all(Vec::is_empty));
    // A slower file can still earn 32 MiB across more than 16 polls.
    let hits = trace(&p, flow(1), &[(2000, 10_000, 524_288); 64]);
    assert!(hits[..63].iter().all(Vec::is_empty));
    assert!(hits[63][0].background);
    // All of a very slow line is no large file for a while.
    p.kbit = 1000;
    let hits = trace(&p, flow(1), &[(2000, 5000, 250_000); 20]);
    assert!(hits.iter().all(Vec::is_empty));
}

#[test]
fn parallel_download_requires_independent_matching_sockets() {
    let mut p = policy("[]");
    p.kbit = 500_000;
    let run = |parts: &[(u64, u64)]| {
        let mut d = Detector::default();
        let mut hits = Vec::new();
        for t in 0..=5 {
            let samples = parts
                .iter()
                .enumerate()
                .map(|(i, &(up, down))| {
                    let f = Flow {
                        sport: u16::try_from(3000 + i).unwrap(),
                        ..flow(1)
                    };
                    (f, point(t, up * t, down * t))
                })
                .collect();
            hits.push(d.update(&p, samples));
        }
        hits
    };
    let part = (20_000, 26_000_000);
    let call = (2_000_000, 2_000_000);
    let small = (10_000, 1_000_000);
    let hits = run(&[part, part, part, call, small]);
    assert!(hits[1].is_empty());
    for tick in &hits[2..] {
        assert_eq!(tick.len(), 3);
        assert!(tick.iter().all(|h| h.background && h.flow.sport < 3003));
    }
    assert!(run(&[part, part, call]).iter().all(Vec::is_empty));
    // Even if both smaller requests meet the individual minimum, one
    // big file cannot decide their priority.
    let side = (10_000, 2_000_000);
    let hits = run(&[(100_000, 85_000_000), side, side]);
    assert_eq!(hits[4].len(), 1);
    assert_eq!(hits[5].len(), 1);
    assert_eq!(hits[5][0].flow.sport, 3000);
}

#[test]
fn duplex_transition_clears_download_evidence_before_reentry() {
    let mut p = policy("[]");
    p.kbit = 500_000;
    let file = (2000, 100_000, 100_000_000);
    let call = (2000, 250_000, 250_000);
    let hits = trace(&p, flow(1), &[file, file, call, call, file, file]);
    assert!(hits[1][0].background && hits[2][0].background);
    assert!(hits[3].is_empty() && hits[4].is_empty());
    assert!(hits[5][0].background);
    // A pause with next to nothing either way is no change of use.
    let pause = (2000, 10_000, 10_000);
    let hits = trace(&p, flow(1), &[file, file, pause, pause]);
    assert!(hits[1..].iter().all(|v| v.len() == 1));
    // What went both ways before a file started doesn't unmark it.
    let sync = (2000, 60_000_000, 60_000_000);
    let hits = trace(
        &p,
        flow(1),
        &[sync, sync, sync, sync, sync, file, file, file],
    );
    assert!(hits[..6].iter().all(Vec::is_empty));
    assert!(hits[6..].iter().all(|v| v.len() == 1));
}

fn peer_trace(p: &Policy, ticks: u64, traffic: impl Fn(u64, u16) -> (u64, u64)) -> Vec<Vec<Hit>> {
    drained_peer_trace(p, ticks, &[], traffic)
}

// At each tick in `drains` every counter starts again from zero half way
// through the interval, as an accounting collector leaves them.
fn drained_peer_trace(
    p: &Policy,
    ticks: u64,
    drains: &[u64],
    traffic: impl Fn(u64, u16) -> (u64, u64),
) -> Vec<Vec<Hit>> {
    let mut d = Detector::default();
    let mut totals = HashMap::new();
    (0..=ticks)
        .map(|t| {
            for i in 1..=10 {
                let f = Flow {
                    udp: true,
                    dport: 40000,
                    ..flow(i)
                };
                let s = totals.entry(f).or_insert_with(|| point(0, 20_000, 20_000));
                let (up, down) = if t == 0 { (0, 0) } else { traffic(t, i) };
                *s = if drains.contains(&t) {
                    point(t, up / 2, down / 2)
                } else {
                    point(t, s.up + up, s.down + down)
                };
            }
            d.update(p, totals.clone())
        })
        .collect()
}

#[test]
fn swarm_early_and_steady_boundaries_apply_in_either_direction() {
    let mut p = policy("[]");
    for (per_poll, first) in [
        (49_999, None),
        (50_000, Some(5)),
        (99_999, Some(5)),
        (100_000, Some(2)),
    ] {
        for seed in [true, false] {
            let hits = peer_trace(&p, 6, |_, _| {
                if seed {
                    (per_poll, 300)
                } else {
                    (300, per_poll)
                }
            });
            assert_eq!(hits.iter().position(|v| !v.is_empty()), first);
            for tick in hits.iter().filter(|v| !v.is_empty()) {
                assert_eq!(tick.len(), 10);
                assert!(tick.iter().all(|h| h.background && h.p2p && !h.download));
            }
        }
    }
    p.swarm_kbit = 4000;
    p.p2p = Mode::Observe;
    let hits = peer_trace(&p, 2, |_, _| (500, 200_000));
    assert_eq!(hits[2].len(), 10);
    assert!(hits[2].iter().all(|h| !h.background));
    p.p2p = Mode::Off;
    assert!(
        peer_trace(&p, 6, |_, _| (500, 200_000))
            .iter()
            .all(Vec::is_empty)
    );
}

#[test]
fn swarm_rejects_one_way_noise_sequential_bursts_and_stale_peers() {
    let p = policy("[]");
    // Old non-zero counters are not fresh replies.
    assert!(
        peer_trace(&p, 8, |_, _| (0, 200_000))
            .iter()
            .all(Vec::is_empty)
    );
    // Nor is what nobody answers.
    let unanswered = peer_trace(&p, 8, |_, _| (200_000, 0));
    assert!(unanswered.iter().all(Vec::is_empty));
    let bursts = peer_trace(&p, 8, |t, _| {
        if t % 2 == 0 {
            (500, 200_000)
        } else {
            (500, 500)
        }
    });
    assert!(bursts.iter().all(Vec::is_empty));
    // Nine active peers plus a tenth that stopped after one interval.
    let stale = peer_trace(&p, 8, |t, i| {
        if i == 10 && t > 1 {
            (0, 0)
        } else {
            (500, 200_000)
        }
    });
    assert!(stale.iter().all(Vec::is_empty));
    // Do not add upstream and downstream, even across different IPs.
    let split = peer_trace(
        &p,
        8,
        |_, i| if i <= 5 { (75_000, 500) } else { (500, 75_000) },
    );
    assert!(split.iter().all(Vec::is_empty));
}

#[test]
fn parallel_ports_on_one_remote_cannot_carry_a_lobby() {
    let p = policy("[]");
    let mut d = Detector::default();
    for t in 0..=10 {
        let mut samples = HashMap::new();
        // Nine modest but active peers plus 16 busy sockets at one IP.
        for i in 2..=10 {
            let _old = samples.insert(flow(i), point(t, 300 * t, 15_000 * t));
        }
        for port in 40000..40016 {
            let f = Flow {
                dport: port,
                ..flow(1)
            };
            let _old = samples.insert(f, point(t, 300 * t, 200_000 * t));
        }
        assert!(d.update(&p, samples).is_empty());
    }
    // Four addresses with four sockets each, that answer every other time.
    let mut four = Detector::default();
    for t in 0..=10 {
        let sockets = (1..=4).flat_map(|i| (0..4).map(move |n| (i, 40000 + n)));
        let samples = sockets.map(|(i, dport)| {
            let f = Flow { dport, ..flow(i) };
            (f, point(t, 75_000 * t, 10_000 * t.div_ceil(2)))
        });
        assert!(four.update(&p, samples.collect()).is_empty());
    }
}

#[test]
fn a_dissolved_swarm_cannot_renew_its_mark_with_keepalives() {
    let p = policy("[]");
    let hits = peer_trace(&p, 8, |t, i| {
        if t <= 2 || i == 1 {
            (500, 120_000)
        } else {
            (50, 50)
        }
    });
    for (t, tick) in hits.iter().enumerate().take(7).skip(2) {
        assert_eq!(tick.len(), 10);
        assert!(tick.iter().all(|h| h.remaining_ms == (7 - t as u64) * 2000));
    }
    assert!(hits[7..].iter().all(Vec::is_empty));
    // One of them is a large file as well, which holds no swarm's mark.
    let hits = peer_trace(&p, 14, |t, i| match (t, i) {
        (_, 1) => (500, 3_000_000),
        (..=8, _) => (500, 120_000),
        _ => (50, 50),
    });
    let file = |t: usize| {
        hits[t].iter().find(|h| {
            h.flow
                == Flow {
                    udp: true,
                    dport: 40000,
                    ..flow(1)
                }
        })
    };
    for t in 8..=12 {
        let hit = file(t).unwrap();
        assert!(hit.download && hit.background);
        assert_eq!(hit.remaining_ms, (13 - t as u64) * 2000);
    }
    assert!(!file(13).unwrap().background);
}

// The kernel's counters for one download, zeroed half way through every
// fifteenth interval: nlbwmon's 30 seconds at this sampler's two.
fn drained_trace(p: &Policy, per_tick: (u64, u64), ticks: u64) -> Vec<bool> {
    let mut d = Detector::default();
    let (mut up, mut down) = (80_000, 500_000_000);
    (0..=ticks)
        .map(|t| {
            if t > 0 && t % 15 == 10 {
                (up, down) = (per_tick.0 / 2, per_tick.1 / 2);
            } else if t > 0 {
                up += per_tick.0;
                down += per_tick.1;
            }
            d.update(p, HashMap::from([(flow(1), point(t, up, down))]))
                .first()
                .is_some_and(|h| h.background && h.download)
        })
        .collect()
}

#[test]
fn an_accounting_drain_keeps_a_download_and_what_it_has_shown() {
    let mut p = policy("[]");
    p.kbit = 8_000;
    // Half of a slow line: found on sustained use before the first drain,
    // and still a download after each one.
    let found = drained_trace(&p, (20_000, 1_000_000), 60);
    assert_eq!(found.iter().position(|&f| f), Some(8));
    assert!(found[8..].iter().all(|&f| f));
    // Under a third of it: only its bytes can show it, and 32 MiB takes
    // longer than the 30 seconds between two drains. They add up across
    // them, short of what each drained interval hid.
    let found = drained_trace(&p, (10_000, 600_000), 80);
    let first = found.iter().position(|&f| f).unwrap();
    assert!((56..=62).contains(&first), "found at {first}");
    assert!(found[first..].iter().all(|&f| f));
    // One way shows more than before the drain, the other less.
    let mut d = Detector::default();
    let found = (0..=8).position(|t| {
        let s = if t < 4 {
            point(t, 10 * t, 500_000_000 + 1_000_000 * t)
        } else {
            point(t, 20_000 * (t - 3), 1_000_000 * (t - 3))
        };
        !d.update(&p, HashMap::from([(flow(1), s)])).is_empty()
    });
    assert_eq!(found, Some(8));
}

#[test]
fn an_accounting_drain_does_not_unmark_a_swarm() {
    let p = policy("[]");
    // 2.4 Mbit/s between ten peers, drained every 30 seconds.
    let hits = drained_peer_trace(&p, 40, &[8, 23, 38], |_, _| (500, 60_000));
    let first = hits.iter().position(|v| !v.is_empty()).unwrap();
    assert_eq!(first, 5);
    for tick in &hits[first..] {
        assert_eq!(tick.len(), 10);
        assert!(tick.iter().all(|h| h.background && h.remaining_ms > 0));
    }
}

#[test]
fn a_squeezed_swarm_is_held_and_a_slower_one_is_let_go() {
    let p = policy("[]");
    // Found at 2.4 Mbit/s. As Background on a busy line it then gets 600
    // kbit/s, then 400 kbit/s from tick 31 and its first pace from tick 51.
    let pace = |t: u64| match t {
        0..=6 | 51.. => 60_000,
        7..=30 => 15_000,
        _ => 10_000,
    };
    let hits = peer_trace(&p, 60, |t, _| (500, pace(t)));
    assert!(hits[..5].iter().all(Vec::is_empty));
    for tick in &hits[5..=30] {
        assert_eq!(tick.len(), 10);
        assert!(tick.iter().all(|h| h.background && h.p2p));
    }
    // Below a quarter of the pace it is let go within the ten-second window
    // and the ten-second lease, and stays so.
    let gone = hits[31..].iter().position(Vec::is_empty).unwrap() + 31;
    assert!(gone <= 41, "let go at {gone}");
    // Found again only as any swarm is: 2 Mbit/s over ten seconds.
    assert!(hits[gone..54].iter().all(Vec::is_empty));
    assert!(hits[54..].iter().all(|v| v.len() == 10));
    // The lower pace holds a swarm. It never finds one.
    assert!(
        peer_trace(&p, 30, |_, _| (500, 15_000))
            .iter()
            .all(Vec::is_empty)
    );
    // Three marked peers get no replies at all for a while (Background can
    // starve a connection's packets) and the device goes on sending to
    // them: they stay with the swarm the other seven still hold.
    let starved = peer_trace(&p, 30, |t, i| match (t, i) {
        (..=6, _) => (500, 60_000),
        (_, 8..) => (15_000, 0),
        _ => (500, 20_000),
    });
    assert!(starved[5..].iter().all(|v| v.len() == 10));
}

#[test]
fn a_held_swarm_takes_new_peers_and_needs_half_of_them() {
    let mut p = policy("[]");
    // Nine peers make this swarm. A tenth joins once it is held at 600
    // kbit/s, a pace that would not get it found.
    p.swarm_peers = 9;
    let late = peer_trace(&p, 30, |t, i| match (t, i) {
        (..=16, 10) => (0, 0),
        (..=12, _) => (500, 70_000),
        _ => (500, 17_000),
    });
    assert!(late[5..=16].iter().all(|v| v.len() == 9));
    let joined = late.iter().position(|v| v.len() == 10).unwrap();
    assert!((18..=21).contains(&joined), "joined at {joined}");
    assert!(late[joined..].iter().all(|v| v.len() == 10));
    p.swarm_peers = 10;
    // Five of ten peers still hold it at that pace. Four do not.
    for (left, held) in [(5, true), (4, false)] {
        let hits = peer_trace(&p, 40, |t, i| match (t, i) {
            (..=8, _) => (500, 60_000),
            (_, i) if i <= left => (500, 32_000),
            // all but quiet
            _ => (100, 800),
        });
        assert_eq!(hits[8].len(), 10);
        assert_eq!(hits[40].len(), if held { 5 } else { 0 }, "{left} peers");
    }
    // Nor does one that moves it all for the others.
    let one = peer_trace(&p, 40, |t, i| match (t, i) {
        (..=8, _) => (500, 60_000),
        (_, 1) => (500, 200_000),
        _ => (100, 1500),
    });
    assert_eq!((one[8].len(), one[40].len()), (10, 0));
    // One that pauses for a moment stays.
    let pause = peer_trace(&p, 12, |t, i| {
        if (t, i) == (10, 3) {
            (0, 0)
        } else {
            (500, 60_000)
        }
    });
    assert!(pause[5..].iter().all(|v| v.len() == 10));
}

#[test]
fn one_missed_sample_is_not_a_close() {
    let mut p = policy("[]");
    p.kbit = 200_000;
    let other = flow(2);
    // A marked download and a bystander. The download is missing from one
    // pass over the table, then from two.
    let run = |missing: &[u64]| {
        let mut d = Detector::default();
        (0..=12)
            .map(|t| {
                let mut samples = HashMap::from([(other, point(t, 100 * t, 100 * t))]);
                if !missing.contains(&t) {
                    let _new = samples.insert(flow(1), point(t, 100_000 * t, 45_000_000 * t));
                }
                d.update(&p, samples).len()
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(run(&[])[2..], [1; 11]);
    // Missed once, it keeps its place in the set and what it has shown.
    assert_eq!(run(&[6])[2..], [1; 11]);
    // Missed twice, it is gone, and found again as a new connection is.
    assert_eq!(run(&[6, 7])[6..], [1, 0, 0, 0, 1, 1, 1]);
    // The same when it is the only connection there is: the sample then has
    // nothing in it but its time.
    let mut d = Detector::default();
    let lone = |d: &mut Detector, t: u64| {
        let samples = HashMap::from([(flow(1), point(t, 100_000 * t, 45_000_000 * t))]);
        d.sample(&p, t * 2000, samples, HashMap::new).len()
    };
    assert_eq!([0, 1, 2, 3].map(|t| lone(&mut d, t)), [0, 0, 1, 1]);
    assert_eq!(d.sample(&p, 8000, HashMap::new(), HashMap::new).len(), 1);
    assert_eq!(lone(&mut d, 5), 1);
    assert_eq!(d.sample(&p, 12_000, HashMap::new(), HashMap::new).len(), 1);
    assert_eq!(d.sample(&p, 14_000, HashMap::new(), HashMap::new).len(), 0);
    assert_eq!(lone(&mut d, 8), 0);
}

#[test]
fn confirm_a_second_miss_once_before_forgetting_active_downloads() {
    let p = policy("[]");
    let mut d = Detector::default();
    // As in the latency VM, three 2 Mbit/s streams together meet the
    // threshold on a 20 Mbit/s line. None would qualify on its own.
    let sockets = [53104, 53112, 53120].map(|sport| Flow { sport, ..flow(1) });
    let counters = |t| point(t, t * 10_000, t * 500_000);
    let all = |t| HashMap::from(sockets.map(|f| (f, counters(t))));
    let mut retries = 0;
    let mut no_retry = || {
        retries += 1;
        HashMap::new()
    };
    for t in 0..=6 {
        let _hits = d.sample(&p, t * 2000, all(t), &mut no_retry);
    }
    // The paged kernel listing misses the same two active sockets twice.
    let short = |t| HashMap::from([(sockets[0], counters(t))]);
    assert_eq!(d.sample(&p, 14_000, short(7), &mut no_retry).len(), 3);
    assert_eq!(retries, 0);
    let hits = d.sample(&p, 16_000, short(8), || {
        retries += 1;
        // The first flow is already in this poll. Its later reading
        // must not replace the first reading or count a drain twice.
        let mut again = all(8);
        let _old = again.insert(sockets[0], point(8, 0, 0));
        again
    });
    assert_eq!(hits.len(), 3);
    assert_eq!(retries, 1);
    for hit in hits {
        assert!(hit.download && hit.background);
        assert_eq!(
            hit.bytes,
            if hit.flow == sockets[0] {
                510_000
            } else {
                1_020_000
            }
        );
    }
    // Two genuine closes still leave the set on schedule.
    assert_eq!(d.sample(&p, 18_000, short(9), HashMap::new).len(), 3);
    assert_eq!(d.sample(&p, 20_000, short(10), HashMap::new).len(), 1);
    // Too late to bridge a sample. Do not spend a second scan on it.
    assert!(
        d.sample(&p, 26_000, HashMap::new(), || {
            retries += 1;
            all(13)
        })
        .is_empty()
    );
    assert_eq!(retries, 1);
}

#[test]
fn reject_partial_or_ambiguous_named_counters() {
    let valid = "counter rule_1 { packets 12 bytes 90 }";
    for invalid in [
        "",
        "garbage",
        "table inet mf_priorities { counter rule_1 { packets 1 bytes 22 }",
        "table inet mf_priorities { counter rule_1 { packets -1 bytes 0 } }",
        "table inet mf_priorities { counter rule_1 { packets 18446744073709551616 bytes 0 } }",
        &format!("table inet mf_priorities {{ {valid} {valid} }}"),
        &format!("table inet mf_priorities {{ {valid} }} table"),
        &format!("table inet mf_priorities {{ {valid} counter bad {{ packets 1 }} }}"),
        "table inet mf_priorities { chain lan { } }",
        "table inet mf_priorities { counter rule-1 { packets 1 bytes 0 } }",
        "table inet mf_priorities { counter rule_1 { packets 1 quota 0 } }",
        "table inet fw4 { }",
    ] {
        assert!(counters(invalid).is_none(), "{invalid}");
    }
}

#[test]
fn a_network_whose_hook_went_with_its_device_is_missed() {
    // The test layout sorts the guest bridge first: the main LAN is lan_1.
    let layout = layout();
    let devices = || layout.lans.keys();
    assert_eq!(devices().collect::<Vec<_>>(), ["br-guest", "br-lan.21"]);
    // As nft lists them on the router's kernel.
    let hook = |i: usize, device: &str| {
        format!(
            "\tchain lan_{i} {{\n\t\ttype filter hook ingress {device}priority filter - 10; policy accept;\n\t\tmeta pkttype != host return\n\t\tether saddr != {{ 02:00:00:00:00:44 }} return\n\t}}\n"
        )
    };
    let table = |chains: &str| {
        format!(
            "table inet mf_priorities {{\n\tcounter rule_0 {{\n\t\tpackets 0 bytes 0\n\t}}\n\tchain home4 {{\n\t\tip dscp != 0 return\n\t}}\n{chains}}}\n"
        )
    };
    let guest = hook(0, "device \"br-guest\" ");
    let home = hook(1, "device \"br-lan.21\" ");
    assert!(status::hooked(
        &table(&(guest.clone() + &home)),
        status::CLASSIFY,
        devices()
    ));
    // Our own batch reads the same way.
    assert!(status::hooked(
        &nft::render(&layout, &policy("[]")),
        status::CLASSIFY,
        devices()
    ));
    for missing in [
        // What the kernel leaves when the device is set up again: the chain
        // with its rules, on no device.
        table(&(guest.clone() + &hook(1, ""))),
        table(&(hook(0, "") + &home)),
        table(&guest),
        table(&home),
        table(""),
        // Another network's hook cannot stand in for it.
        table(&(guest.clone() + &hook(1, "device \"br-guest\" "))),
        table(&(hook(1, "") + &guest + &hook(2, "device \"br-lan.21\" "))),
        String::new(),
    ] {
        assert!(
            !status::hooked(&missing, status::CLASSIFY, devices()),
            "{missing}"
        );
    }
    assert!(status::hooked("", status::CLASSIFY, std::iter::empty()));
    // The table that puts downloads' marks back has two hooks a network.
    let restore = restore::render(&layout);
    let gone = restore.replacen("hook egress device \"br-lan.21\" ", "hook egress ", 1);
    assert_ne!(restore, gone);
    for (hook, still) in [(status::LEARN, true), (status::RESTORE, false)] {
        assert!(status::hooked(&restore, hook, devices()));
        assert_eq!(status::hooked(&gone, hook, devices()), still);
    }
}

#[test]
fn only_the_kernels_own_answer_says_marks_cant_be_put_back() {
    // A timeout, a busy router or a device gone for a moment: tried again.
    assert_eq!(Restored::failed(Some(true)), Restored::Retrying);
    assert_eq!(Restored::failed(None), Restored::Retrying);
    assert_eq!(Restored::failed(Some(false)), Restored::Nowhere);
    assert_eq!(json!(Restored::Retrying), "retrying");
    assert_eq!(json!(Restored::Nowhere), "nowhere");
    // It asks for the hook the table needs, on a device that's always there,
    // and doesn't name the table itself.
    assert!(restore::PROBE.contains("type filter hook egress device \"lo\" priority 0;"));
    assert!(!restore::PROBE.contains("mf_priorities {"));
}

#[test]
fn installation_identity_and_detector_status_have_separate_lifetimes() {
    let dir = tempfile::tempdir().unwrap();
    let root = Root::at(dir.path());
    for detector in [Detection::Active, Detection::Unavailable, Detection::Off] {
        status::publish(
            Classifier::Installed("sample"),
            detector,
            &root,
            None,
            Some(Marks {
                queue: "off",
                restored: Restored::Router,
                line_kbit: 0,
                warning: Some("Skipped"),
            }),
            &[],
            None,
        );
        let reply = root.read_json(STATUS).unwrap();
        assert_eq!(
            (&reply["queue"], &reply["restored"], &reply["warning"]),
            (&json!("off"), &json!("router"), &json!("Skipped"))
        );
        assert_eq!(reply["line_kbit"], Value::Null);
        assert_eq!(reply["generation"], "sample");
        assert_eq!(reply["classifier_state"], "active");
        assert_eq!(reply["detector_state"], json!(detector));
    }
    for state in [Classifier::Uncertain, Classifier::Off] {
        status::stopped(&root, state, Some("Stopped"));
        let reply = root.read_json(STATUS).unwrap();
        assert_eq!(reply.get("generation"), Some(&Value::Null));
        assert_ne!(reply["classifier_state"], "active");
        // Nothing is installed, so nothing is claimed for it.
        assert_eq!(reply.get("restored"), Some(&Value::Null));
    }
}

#[test]
fn render_coalesces_intervals_without_auto_merge() {
    let batch = nft::render(&layout(), &policy("[]"));
    assert!(!batch.contains("auto-merge"));
    assert!(batch.contains("221.122.63.0-221.122.64.255"));
    assert!(batch.contains("::/127"));
    assert!(batch.contains("10.64.1.2, 127.0.0.0/8"));
}

#[test]
fn diagnostic_failure_logs_include_operation_timing_status_and_counts() {
    let timed = Output {
        code: None,
        signal: Some(9),
        stdout: Vec::new(),
        stderr: Vec::new(),
        timed_out: true,
        truncated: false,
    };
    assert_eq!(
        format_cmd_failure("install", NFT, 4003, &timed, Some(2148)),
        "op=install prog=/usr/sbin/nft elapsed_ms=4003 code=none signal=9 timed_out=true truncated=false batch_bytes=2148"
    );
    let failed = Output {
        code: Some(1),
        signal: None,
        stdout: Vec::new(),
        stderr: b"line one\n  line two \n".to_vec(),
        timed_out: false,
        truncated: true,
    };
    assert_eq!(
        format_cmd_failure("check_table", NFT, 19, &failed, None),
        "op=check_table prog=/usr/sbin/nft elapsed_ms=19 code=1 signal=none timed_out=false truncated=true stderr=line one | line two"
    );
    let err = std::io::Error::from_raw_os_error(2);
    let refresh_line = format_refresh_failure(12, 7, 3, 812, &err);
    assert!(
        refresh_line
            .starts_with("op=refresh elapsed_ms=12 v4=7 v6=3 batch_bytes=812 errno=2 error="),
        "{refresh_line}"
    );
    let odd = format_refresh_failure(0, 0, 0, 0, &std::io::Error::other("odd"));
    assert!(odd.ends_with(" errno=none error=odd"), "{odd}");
    let bare = format_refresh_failure(0, 0, 0, 0, &std::io::Error::other(""));
    assert!(bare.ends_with(" batch_bytes=0 errno=none"), "{bare}");
    let long = collapse_stderr(&"no such file ".repeat(100));
    assert_eq!(long.len(), MAX_LOG_STDERR + 3);
    assert!(long.ends_with("..."));
    // Error logs must never leak client addresses from the batch.
    assert!(!refresh_line.contains("192.168."));
    assert!(!refresh_line.contains("2001:db8:"));
}

#[test]
fn bulk_max_refresh_batch_fits_netlink_limits_for_both_families() {
    let flows: Vec<(Flow, u64)> = (0..BULK_MAX)
        .map(|i| {
            let port = u16::try_from(10_000 + i).unwrap();
            let f = if i % 2 == 0 {
                Flow {
                    src: "192.168.1.50".parse().unwrap(),
                    dst: std::net::IpAddr::V4(std::net::Ipv4Addr::new(
                        198,
                        18,
                        u8::try_from(i / 256).unwrap(),
                        u8::try_from(i % 256).unwrap(),
                    )),
                    udp: i % 4 == 0,
                    sport: port,
                    dport: 443,
                }
            } else {
                Flow {
                    src: "2001:db8:1::50".parse().unwrap(),
                    dst: std::net::IpAddr::V6(std::net::Ipv6Addr::new(
                        0x2001,
                        0x0db8,
                        2,
                        0,
                        0,
                        0,
                        0,
                        u16::try_from(i).unwrap(),
                    )),
                    udp: i % 3 == 0,
                    sport: port,
                    dport: 443,
                }
            };
            (f, 10_000)
        })
        .collect();
    let batch = nft::refresh_batch(&flows).unwrap();
    assert_eq!((batch.v4, batch.v6), (BULK_MAX / 2, BULK_MAX / 2));
    // Must stay well under the default 212 KiB socket wmem even at BULK_MAX.
    assert!(batch.bytes.len() < 128 * 1024, "len={}", batch.bytes.len());
    // One with no time left would never expire, and none crosses families.
    let mut none = vec![(flow(1), 0), (flow(1), 10_000)];
    none[1].0.src = "2001:db8:1::50".parse().unwrap();
    let batch = nft::refresh_batch(&none).unwrap();
    assert_eq!((batch.v4, batch.v6), (0, 0));
}

#[test]
fn tagged_pppoe_and_usb_failover_ignore_tunnel_and_vlan_queues() {
    let milk = Package::parse("milkflint", MILK).unwrap();
    let primary = "pppoe-mf_lan4";
    for usb in ["usb0", "wwan0"] {
        let queues = format!(
            "config queue 'work'\n option interface br-net3\n option enabled 1\nconfig queue 'vpn'\n option interface wg_out\n option enabled 1\n{}{}",
            SQM.replace("pppoe-wan", primary),
            SQM.replace("eth1", "backup")
                .replace("pppoe-wan", usb)
                .replace("20000", "6000")
        );
        let sqm = Package::parse("sqm", &queues).unwrap();
        for (wired, expected_dev, rate) in [
            (true, primary, 20_000),
            (false, usb, 6_000),
            (true, primary, 20_000),
        ] {
            let dump = json!({"interface":[
                {"interface":"mfwan_lan4","device":"lan4.40","l3_device":primary,"up":wired,"route":[{"mask":0}]},
                {"interface":"wan6","l3_device":primary,"up":wired,"route":[{"target":"::","mask":0}]},
                {"interface":"wan_usb","l3_device":usb,"up":!wired,"route":[{"mask":0}]},
                tunnel("wg_out", 2100),
                {"interface":"net3","l3_device":"br-net3","up":true,"route":[{"mask":24}]}
            ]});
            let wans = lan::wans(&dump);
            assert_eq!(wans, BTreeSet::from([expected_dev]));
            assert_eq!(
                Queue::read(Some(&sqm), &milk, &wans, true),
                Queue::Sorted(rate)
            );
        }
    }
}

#[test]
fn unnamed_queue_on_parent_port_matches_vlan_wan() {
    let milk = Package::parse(
        "milkflint",
        "config cake 'cake'\n\toption dscp_restore '1'\nconfig priorities 'priorities'\n\toption enabled '1'\n",
    )
    .unwrap();
    let sqm = Package::parse("sqm", &SQM.replace("pppoe-wan", "eth1")).unwrap();
    let wans = BTreeSet::from(["eth1.35"]);
    assert_eq!(
        Queue::read(Some(&sqm), &milk, &wans, false),
        Queue::Sorted(20_000)
    );
}

#[test]
fn ports_are_written_as_they_came() {
    use super::policy::Ports;
    for text in ["", "443", "30000-30010"] {
        assert_eq!(Ports::try_from(text.to_owned()).unwrap().to_string(), text);
    }
    assert_eq!(
        Ports::try_from("80-80".to_owned()).unwrap().to_string(),
        "80"
    );
}

#[test]
fn settings_out_of_bounds_are_refused_with_why() {
    let read = |options: &str| {
        let text = format!("config priorities 'priorities'\n{options}");
        Policy::read(&Package::parse("milkflint", &text).unwrap(), 20_000).map(drop)
    };
    let rule = |more: &str| {
        format!(
            " option rules '[{{\"enabled\":true,\"device\":\"192.168.1.4\",\"protocol\":\"any\",\"ports\":\"\",\"priority\":\"background\",{more}}}]'\n"
        )
    };
    let invalid = "Invalid priority rules";
    let check = "Check the devices, services and port ranges in priority rules";
    for (options, why) in [
        (" option p2p 'on'\n".to_owned(), "Unknown detector setting"),
        (
            " option automatic 0\n option custom 0\n".to_owned(),
            "Both priority switches are off",
        ),
        (
            format!(" option rules '{}'\n", " ".repeat(16_385)),
            "Priority rules too long",
        ),
        (
            format!(" option trust_exceptions '{}'\n", " ".repeat(4097)),
            "Device trust list too long",
        ),
        (rule("\"subnet\":\"198.18.0.0/+4\""), invalid),
        (
            rule(&format!("\"subnet\":\"\",\"name\":\"{}\"", "n".repeat(65))),
            check,
        ),
    ] {
        assert_eq!(read(&options), Err(why), "{options}");
    }
    assert_eq!(read(&rule("\"subnet\":\"\",\"name\":\"Printer\"")), Ok(()));
    // as much as the page lets in
    let named = format!("\"subnet\":\"\",\"name\":\"{}\"", "n".repeat(64));
    assert_eq!(read(&rule(&named)), Ok(()));
    let list = |of: &str, n: usize| format!("[{}]", vec![of; n].join(","));
    let one = rule("\"subnet\":\"\"");
    let one = one.split_once('[').unwrap().1.split_once(']').unwrap().0;
    let rules = |n| read(&format!(" option rules '{}'\n", list(one, n)));
    assert_eq!((rules(64), rules(65)), (Ok(()), Err(check)));
    let devices = |n| {
        read(&format!(
            " option trust_exceptions '{}'\n",
            list("\"192.168.1.4\"", n)
        ))
    };
    assert_eq!(devices(64), Ok(()));
    assert!(devices(65).unwrap_err().starts_with("Choose up to 64"));
    let long = |key: &str, n: usize| format!(" option {key} '[{}]'\n", " ".repeat(n - 2));
    assert_eq!(read(&long("rules", 16_384)), Ok(()));
    assert_eq!(read(&long("trust_exceptions", 4096)), Ok(()));
}

#[test]
fn a_network_without_its_address_is_waited_for() {
    let (fw, _, dump, _) = many_ways();
    let net = Package::parse("network", "").unwrap();
    let read = |fw: &Package, addresses: Value, ways| {
        Layout::read(fw, &net, &dump, &addresses, ways).map(|l| l.lans.len())
    };
    let guest = json!({"ifname":"br-guest","addr_info":[{"local":"192.168.2.1","prefixlen":24}]});
    let lan = |address: Value| json!([guest, {"ifname":"br-lan","addr_info":[address]}]);
    let waiting = Err("Waiting for the main LAN");
    assert_eq!(read(&fw, json!([guest]), Ways::Any), waiting);
    assert_eq!(read(&fw, lan(json!({"local":"soon"})), Ways::Any), waiting);
    let bare = lan(json!({"local":"192.168.1.1"}));
    assert_eq!(read(&fw, bare, Ways::Any), Err("Missing subnet mask"));
    let odd = lan(json!({"local":"192.168.1.1","prefixlen":33}));
    assert_eq!(read(&fw, odd, Ways::Any), Err("Invalid LAN prefix"));
    let good = lan(json!({"local":"192.168.1.1","prefixlen":24}));
    assert_eq!(read(&fw, good.clone(), Ways::Any), Ok(2));
    // whose devices a rule marks for a VPN has to be known
    let odd = Package::parse(
        "firewall",
        "config zone\n option name lan\n list network lan\nconfig rule\n option target MARK\n option src lan\n option dest *\n list src_mac phone\n",
    )
    .unwrap();
    let mut one = dump.clone();
    let _wwan = one["interface"].as_array_mut().unwrap().remove(3);
    assert_eq!(
        Layout::read(&odd, &net, &one, &good, Ways::Queue).map(drop),
        Err("Invalid policy routing device")
    );
}

#[test]
fn a_devices_mac_is_known_from_the_neighbours() {
    use milkflint_sys::netlink::Neighbor;
    let seen = Neighbor {
        family: 2,
        ifindex: 7,
        state: 2,
        dst: Some("192.168.1.50".parse().unwrap()),
        lladdr: Some(vec![2, 0, 0, 0, 0, 0x50]),
        confirmed: None,
    };
    let unknown = Neighbor {
        lladdr: None,
        ..seen
    };
    assert_eq!(reader::ether(&unknown), None);
    let (ip, mac) = reader::ether(&seen).unwrap();
    assert_eq!(
        (ip.to_string(), mac.as_str()),
        ("192.168.1.50".to_owned(), "02:00:00:00:00:50")
    );
    // a rule for one device has the kernel asked for them
    let device = policy(
        "[{\"enabled\":true,\"device\":\"02:00:00:00:00:50\",\"protocol\":\"udp\",\"ports\":\"\",\"priority\":\"background\",\"subnet\":\"\"}]",
    );
    let dir = tempfile::tempdir().unwrap();
    crate::tests::write(&Root::at(dir.path()), "/proc/net/nf_conntrack", "");
    let mut plain = layout();
    for lan in plain.lans.values_mut() {
        lan.skip.clear();
    }
    // or for one the VPN takes, by its address
    for (layout, policy) in [(&layout(), &policy("[]")), (&plain, &device)] {
        let read = reader::read(&Root::at(dir.path()), layout, policy, 0);
        if cfg!(target_os = "linux") {
            assert_eq!(read.unwrap().len(), 0);
        } else {
            assert_eq!(read.unwrap_err(), "Device addresses unavailable.");
        }
    }
    let mut off = device;
    off.rules[0].enabled = false;
    for nobody in [&policy("[]"), &off] {
        let read = reader::read(&Root::at(dir.path()), &plain, nobody, 0);
        assert_eq!(read.unwrap().len(), 0, "nobody to ask about");
    }
}

#[test]
fn lines_of_the_table_that_are_no_download() {
    let p = policy("[]");
    let known = ["192.168.1.50", "192.168.9.50"]
        .map(|ip| (ip.parse().unwrap(), "02:00:00:00:00:50".to_owned()))
        .into();
    let read = |text: &str| reader::parse(text.as_bytes(), &layout(), &p, &known, 0);
    let line = "ipv4     2 tcp      6 431990 ESTABLISHED src=192.168.1.50 dst=198.51.100.7 sport=59652 dport=443 packets=2 bytes=100 src=198.51.100.7 dst=10.64.1.2 sport=443 dport=59652 packets=3 bytes=200 [ASSURED] mark=0 zone=0 use=2\n";
    assert_eq!(read(line).unwrap().len(), 1);
    for other in [
        line.replace("ESTABLISHED", "TIME_WAIT"),
        line.replace("tcp      6", "gre      47"),
        // a device of the LAN's, and one in no network of the router's
        line.replace("198.51.100.7", "192.168.1.60"),
        line.replace("192.168.1.50", "192.168.9.50"),
        // the guests' network, whose devices get none
        line.replace("192.168.1.50", "192.168.2.50"),
        line.replace("bytes=200", "bytes=0"),
        // what comes in to a server at home
        line.replace(
            "src=192.168.1.50 dst=198.51.100.7",
            "src=198.51.100.7 dst=10.64.1.2",
        )
        .replace(
            "src=198.51.100.7 dst=10.64.1.2 sport=443",
            "src=192.168.1.50 dst=198.51.100.7 sport=443",
        ),
        line.replace("198.51.100.7", "127.0.0.1"),
        line.replace("198.51.100.7", "0.0.0.0"),
    ] {
        assert_eq!(read(&other).unwrap().len(), 0, "{other}");
    }
    for bad in [
        line.replace("bytes=200", "bytes=-2"),
        line.replace("[ASSURED]", "bytes=3"),
        line.replace("dport=443", "dport=99999"),
        line.trim_end().to_owned(),
        format!("{}\n", "x".repeat(2100)),
    ] {
        assert!(read(&bad).is_err(), "{bad}");
    }
    // a rule of its own says what it is already
    let ruled = policy(
        r#"[{"enabled":true,"device":"any","protocol":"tcp","ports":"443","subnet":"","priority":"video"}]"#,
    );
    let own = reader::parse(line.as_bytes(), &layout(), &ruled, &known, 0);
    assert_eq!(own.unwrap().len(), 0);
    // a device the VPN takes: what's inside its tunnel can't be told
    let taken = [(
        "192.168.1.50".parse().unwrap(),
        "02:00:00:00:00:88".to_owned(),
    )]
    .into();
    let skipped = reader::parse(line.as_bytes(), &layout(), &p, &taken, 0);
    assert_eq!(skipped.unwrap().len(), 0);
    let torn = [line.as_bytes(), b"ipv4 \xff\n"].concat();
    assert!(reader::parse(torn.as_slice(), &layout(), &p, &known, 0).is_err());
    let many = line.repeat(crate::connections::model::MAX_LINES + 1);
    assert_eq!(
        read(&many).unwrap_err(),
        "Connection table exceeds the scan limit."
    );
}

#[test]
fn a_rate_carried_by_what_went_up_earlier_is_no_steady_download() {
    let mut p = policy("[]");
    p.kbit = 200_000;
    let mut times = [(2000, 100_000, 14_000_000); 5];
    assert!(trace(&p, flow(1), &times)[4][0].background);
    times[0].1 = 30_000_000;
    assert!(trace(&p, flow(1), &times)[4].is_empty());
}

#[test]
fn a_large_download_left_open_is_let_go() {
    let p = policy("[]");
    let mut d = Detector::default();
    let at = |ms, up, down| HashMap::from([(flow(1), Sample { ms, up, down })]);
    for t in 0..=5 {
        drop(d.update(&p, at(2000 * t, 100_000 * t, 7_000_000 * t)));
    }
    // it stands still, and is missing from the sample ten seconds on
    for t in 6..=9 {
        assert_eq!(d.update(&p, at(2000 * t, 500_000, 35_000_000)).len(), 1);
    }
    assert!(
        d.sample(&p, 20_000, HashMap::new(), HashMap::new)
            .is_empty()
    );

    // or what's left of it goes both ways, too little to be a call
    let mut d = Detector::default();
    for t in 0..=5 {
        drop(d.update(&p, at(2000 * t, 100_000 * t, 7_000_000 * t)));
    }
    let held: Vec<usize> = (1..=20)
        .map(|t| {
            d.update(
                &p,
                at(10_000 + 2000 * t, 500_000 + 2000 * t, 35_000_000 + 2000 * t),
            )
            .len()
        })
        .collect();
    assert_eq!((held[0], held[19]), (1, 0), "{held:?}");
}
