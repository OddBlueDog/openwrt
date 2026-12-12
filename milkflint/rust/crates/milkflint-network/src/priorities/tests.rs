#![allow(
    clippy::unwrap_used,
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    clippy::shadow_unrelated,
    reason = "test fixtures"
)]
use super::*;
use detect::{Flow, Sample};
use std::collections::HashMap;

fn policy(rules: &str) -> Policy {
    let config = Package::parse("milkflint", &format!("config priorities 'priorities'\n option rules '{rules}'\n option p2p 'background'\n option downloads 'background'\n")).unwrap();
    Policy::read(&config, 20_000).unwrap()
}

fn layout() -> Layout {
    let fw = Package::parse("firewall", "config zone\n option name lan\n list network lan\nconfig zone\n option name guest\n list network guest\nconfig rule 'wg_out_mark_lan'\n option target MARK\n option src lan\n list src_mac 02:00:00:00:00:88\n").unwrap();
    let net = Package::parse("network", "").unwrap();
    let dump = json!({"interface":[{"interface":"lan","up":true,"proto":"static","l3_device":"br-lan.21"},{"interface":"guest","up":true,"proto":"static","l3_device":"br-guest"}]});
    let ips = json!([{"ifname":"br-lan.21","addr_info":[{"local":"192.168.1.1","prefixlen":24},{"local":"2001:db8:1::1","prefixlen":64}]},{"ifname":"br-guest","addr_info":[{"local":"192.168.2.1","prefixlen":24}]},{"ifname":"wan","addr_info":[{"local":"10.64.1.2","prefixlen":24}]}]);
    Layout::read(&fw, &net, &dump, &ips).unwrap()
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
    assert!(active_rate(&empty, &empty).is_err());
    let p = Policy::read(&empty, 20000).unwrap();
    assert_eq!((p.p2p, p.downloads), (Mode::Background, Mode::Background));
    let choices = Package::parse(
        "milkflint",
        "config priorities 'priorities'\n option p2p 'off'\n option downloads 'observe'\n",
    )
    .unwrap();
    let p = Policy::read(&choices, 20000).unwrap();
    assert_eq!((p.p2p, p.downloads), (Mode::Off, Mode::Observe));
    assert_eq!(nft::CLEAR, "destroy table inet mf_priorities\n");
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
    assert!(tick(&mut d, 14, 1, 10).is_empty());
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
    let (packets, bytes) = counters("counter rule_1 { packets 404 bytes 500 }");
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
        assert!(
            nft::refresh(&[(hits[0].flow, hits[0].remaining_ms)])
                .contains(&format!("timeout {expected}ms"))
        );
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
    let batch = nft::refresh(
        &hits
            .iter()
            .map(|h| (h.flow, h.remaining_ms))
            .collect::<Vec<_>>(),
    );
    assert!(batch.contains("add element inet mf_priorities bulk6"));
    assert!(!batch.contains("add element inet mf_priorities bulk4"));
}

#[test]
fn queue_follows_a_pppoe_move_and_rejects_an_incompatible_edit() {
    let config = Package::parse("milkflint", "config priorities 'priorities'\n option queue eth1\n option interface eth1\nconfig cake 'cake'\n option dscp_restore 1\n").unwrap();
    let settings = "config queue 'eth1'\n option interface pppoe-wan\n option enabled 1\n option script layer_cake.qos\n option qdisc cake\n option download 20000\n option squash_ingress 0\n option iqdisc_opts 'nat diffserv4 wash'\n option eqdisc_opts 'dual-srchost diffserv4'\n";
    let rate = |s: &str| active_rate(&Package::parse("sqm", s).unwrap(), &config);
    assert_eq!(rate(settings), Ok(20_000));
    assert!(rate(&settings.replace("wash", "nowash")).is_err());
    assert!(rate(&settings.replace("diffserv4", "diffserv8")).is_err());
    assert_eq!(rate(&settings.replace("enabled 1", "enabled 0")), Ok(0));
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
    let layout = Layout::read(&fw, &net, &dump, &addresses).unwrap();
    let lan = &layout.lans["br-lan"];
    assert!(layout.warning.is_some());
    assert!(lan.skipped(None));
    assert!(lan.skipped(Some("02:00:00:00:00:45")));
    assert!(!lan.skipped(Some("02:00:00:00:00:44")));
    let batch = nft::render(&layout, &policy("[]"));
    assert!(batch.contains("ether saddr != { 02:00:00:00:00:44 } return"));
    let custom = Package::parse("network", "config rule6 'route'\n option lookup 44\n").unwrap();
    assert!(Layout::read(&fw, &custom, &dump, &addresses).is_err());
    dump["interface"].as_array_mut().unwrap().push(json!({
        "interface":"wan2","up":true,"l3_device":"wan1","route":[{"mask":0}]
    }));
    assert!(Layout::read(&fw, &net, &dump, &addresses).is_err());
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
    ] {
        assert!(read(bad).is_err(), "{bad}");
    }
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
