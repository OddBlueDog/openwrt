//! The forwarder's arguments, mode and table on fixtures, as
//! the router test suite checked `vpn-dns.uc`.

use milkflint_sys::uci::Package;
use milkflint_sys::vpn::Kind;
use serde_json::json;

use super::*;

const WG: &str = "config interface 'wg_out'\n\toption proto 'wireguard'\n";
const KILL: &str = "config rule 'wg_out_kill'\n\toption mark '0x10000000/0xf0000000'\n\toption action 'unreachable'\n";
const MARK: &str = "config rule 'wg_out_mark_lan'\n\toption src 'lan'\n\toption target 'MARK'\n";
const DIRECT: &str = "config domain 'wg_out_direct'\n\tlist domain 'bank.example'\n\tlist domain 'tv.example'\n\tlist domain 'bad name'\n";

fn pkg(name: &str, text: &str) -> Package {
    Package::parse(name, text).unwrap()
}

/// `dhcp`, then: network sections after `wg_out`, options of `wg_out`
/// itself, the firewall (the mark by default), `milkflint`'s `vpn_client`
/// options.
fn conf(dhcp: &str, extra: &str, wg_opts: &str, fw: Option<&str>, meta: Option<&str>) -> Configs {
    Configs {
        network: Some(pkg("network", &format!("{WG}{wg_opts}{extra}"))),
        firewall: Some(pkg("firewall", fw.unwrap_or(MARK))),
        milkflint: Some(pkg(
            "milkflint",
            &format!(
                "config vpn_client 'vpn_client'\n{}",
                meta.unwrap_or("\toption use_vpn_dns '0'\n")
            ),
        )),
        dhcp: Some(pkg("dhcp", dhcp)),
        ..Configs::default()
    }
}

/// `wg_out` as these configs have it.
fn wg(c: &Configs) -> Tunnel {
    c.tunnel("wg_out").unwrap()
}

/// The forwarders' argument for the sites that go direct.
const DIRECT_FILE: &str = "--servers-file=/var/run/milkflint/vpn-direct.servers";

fn files_of(args: &[String]) -> Vec<&str> {
    args.iter()
        .filter(|a| a.starts_with("--servers-file="))
        .map(String::as_str)
        .collect()
}

fn servers_of(args: &[String]) -> Vec<&str> {
    args.iter()
        .filter(|a| a.starts_with("--server="))
        .map(String::as_str)
        .collect()
}

#[test]
fn refuse_mode() {
    let c = conf(DIRECT, "", "", None, None);
    assert_eq!(c.direct(None), ["bank.example", "tv.example"]);
    assert_eq!(
        conf("", "", "", None, None).direct(None),
        Vec::<String>::new()
    );
    let args = dnsmasq_args(&c, &wg(&c), Mode::Refuse).unwrap();
    assert!(args.iter().any(|a| a == "--no-resolv"));
    // the sites in their file, however many: no server of its own
    assert_eq!(servers_of(&args), Vec::<&str>::new());
    assert_eq!(files_of(&args), [DIRECT_FILE]);
    assert_eq!(
        direct_servers_text(&c.direct(None)),
        "server=/bank.example/127.0.0.1#53\nserver=/tv.example/127.0.0.1#53\n"
    );
    assert_eq!(direct_servers_text(&[]), "");
    assert!(!args.iter().any(|a| a.contains("rebind")));
    let plain = conf("", "", "", None, None);
    let none = dnsmasq_args(&plain, &wg(&plain), Mode::Refuse).unwrap();
    assert_eq!(servers_of(&none), Vec::<&str>::new());
    assert_eq!(files_of(&none), Vec::<&str>::new());
    assert_eq!(
        none,
        [
            "--conf-file=/dev/null",
            "--keep-in-foreground",
            "--pid-file=",
            "--no-resolv",
            "--no-hosts",
            "--no-poll",
            "--port=5455",
            "--cache-size=1000",
            "--local-ttl=0"
        ]
    );
}

#[test]
fn normal_mode() {
    let on = Some("\toption use_vpn_dns '1'\n\toption dns '9.9.9.9'\n");
    let vc = conf(DIRECT, "", "", None, on);
    let args = dnsmasq_args(&vc, &wg(&vc), Mode::Normal).unwrap();
    assert_eq!(files_of(&args), [DIRECT_FILE]);
    assert!(!args.iter().any(|a| a.contains("example")));
    assert!(!args.iter().any(|a| a.contains("bad")));
    let pc = conf("", "", "", None, on);
    let plain = dnsmasq_args(&pc, &wg(&pc), Mode::Normal).unwrap();
    assert!(!plain.iter().any(|a| a.contains("example")));
    // the whole of it, in order
    assert_eq!(
        plain.get(9).map(String::as_str),
        Some("--server=/lan/127.0.0.1#53")
    );
    assert_eq!(
        plain.get(12).map(String::as_str),
        Some("--server=/d.f.ip6.arpa/127.0.0.1#53")
    );
    assert_eq!(
        plain.get(28).map(String::as_str),
        Some("--server=/31.172.in-addr.arpa/127.0.0.1#53")
    );
    assert_eq!(
        &plain[29..],
        [
            "--server=9.9.9.9@wg_out",
            "--stop-dns-rebind",
            "--rebind-domain-ok=/lan/"
        ]
    );
    // Use VPN's DNS off: none
    let off = conf(DIRECT, "", "", None, None);
    assert_eq!(dnsmasq_args(&off, &wg(&off), Mode::Normal), None);

    // the DNS page's records, rebind domains, a list domain, junk cache size
    let dhcp = "config dnsmasq\n\toption cachesize '150'\n\toption rebind_localhost '1'\n\
                \tlist rebind_domain '/plex.direct/'\n\tlist rebind_domain '/a.example/b.example/'\n\tlist rebind_domain '/bad name/x.example//'\n\tlist rebind_domain '/'\n\
                config domain 'r1'\n\toption name 'nas.home'\nconfig domain 'r2'\n\toption name 'bad name'\n\
                config domain 'r3'\n\toption name 'nas.home'\n";
    let dc = conf(dhcp, "", "", None, on);
    let a = dnsmasq_args(&dc, &wg(&dc), Mode::Normal).unwrap();
    assert!(a.iter().any(|x| x == "--cache-size=150"));
    assert_eq!(a.iter().filter(|x| x.contains("nas.home")).count(), 2);
    let tail: Vec<&str> = a
        .iter()
        .skip_while(|x| *x != "--stop-dns-rebind")
        .map(String::as_str)
        .collect();
    assert_eq!(
        tail,
        [
            "--stop-dns-rebind",
            "--rebind-localhost-ok",
            "--rebind-domain-ok=/lan/",
            "--rebind-domain-ok=/nas.home/",
            "--rebind-domain-ok=/plex.direct/",
            "--rebind-domain-ok=/a.example/",
            "--rebind-domain-ok=/b.example/",
            "--rebind-domain-ok=/x.example/",
            "--rebind-domain-ok=//",
            "--rebind-domain-ok=//"
        ],
        "each name of an entry, and what isn't a name left out"
    );
    let odd = "config dnsmasq\n\tlist domain 'lan'\n\tlist domain 'home'\n\toption cachesize '12abc'\n\toption rebind_protection '0'\n";
    let oc = conf(odd, "", "", None, on);
    let a = dnsmasq_args(&oc, &wg(&oc), Mode::Normal).unwrap();
    assert!(a.iter().any(|x| x == "--cache-size=1000"));
    assert!(
        !a.iter()
            .any(|x| x.contains("rebind") || x.contains("/lan/") || x.contains("/home/"))
    );
}

/// The exceptions a forwarder starts with for `dnsmasq`'s options, its own
/// domain's left out.
fn exceptions(options: &str) -> Vec<String> {
    let c = conf(
        &format!("config dnsmasq\n{options}"),
        "",
        "",
        None,
        Some("\toption use_vpn_dns '1'\n\toption dns '10.0.0.1'\n"),
    );
    let args = dnsmasq_args(&c, &wg(&c), Mode::Normal).unwrap();
    args.iter()
        .filter_map(|a| a.strip_prefix("--rebind-domain-ok="))
        .filter(|d| *d != "/lan/")
        .map(str::to_owned)
        .collect()
}

#[test]
fn exceptions_are_split_as_dnsmasq_splits_them() {
    // what dnsmasq 2.93 let through for each, asked for names under both
    // domains, one that only ends the same, and one without a dot ("//")
    for (entry, want) in [
        ("/a.example/", &["/a.example/"][..]),
        ("a.example", &["/a.example/"]),
        ("/a.example", &["/a.example/"]),
        ("/a.example/b.example/", &["/a.example/", "/b.example/"]),
        ("a.example/b.example", &["/a.example/", "/b.example/"]),
        ("/a.example / b.example/", &["/a.example/", "/b.example/"]),
        ("/my_nas.example/", &["/my_nas.example/"]),
        // names without a dot: only where an entry asks for them
        ("/", &["//"]),
        ("//", &["//"]),
        ("//a.example/", &["//", "/a.example/"]),
        ("/a.example//", &["/a.example/", "//"]),
        (
            "/a.example//b.example/",
            &["/a.example/", "//", "/b.example/"],
        ),
        // not a name, so nothing, rather than the names without a dot
        ("/two words/", &[]),
        ("/*.a.example/", &[]),
    ] {
        let list = format!("\tlist rebind_domain '{entry}'\n");
        assert_eq!(exceptions(&list), want, "{entry}");
    }
}

#[test]
fn an_exception_that_isnt_in_a_list_is_none() {
    // the router's own DNS passes over it (config_list_foreach)
    let one = "\toption rebind_domain '/a.example/ /b.example/'\n";
    assert_eq!(exceptions(one), Vec::<String>::new());
    assert_eq!(exceptions(""), Vec::<String>::new());
    // uci makes one list of an option and a list by the same name
    let both = "\toption rebind_domain '/a.example/'\n\tlist rebind_domain '/b.example/'\n";
    assert_eq!(exceptions(both), ["/a.example/", "/b.example/"]);
    // with the protection off there's nothing to be excepted from
    let off = "\toption rebind_protection '0'\n\tlist rebind_domain '/a.example/'\n";
    assert_eq!(exceptions(off), Vec::<String>::new());
}

#[test]
fn the_forwarders_mode() {
    let down = Some(r#"{"up":false,"since":1,"reason":"no-answer","dns_ok":null}"#);
    let ck = conf("", KILL, "", None, None);
    let cn = conf("", "", "", None, None);
    let t = Tunnel::legacy();
    assert_eq!(forwarder_mode(&ck, &t, down), Mode::Refuse);
    assert_eq!(forwarder_mode(&cn, &t, down), Mode::Normal);
    let off = format!("{KILL}\toption disabled '1'\n");
    assert_eq!(
        forwarder_mode(
            &conf("", &off, "\toption disabled '1'\n", None, None),
            &t,
            down
        ),
        Mode::Normal
    );
    assert_eq!(
        forwarder_mode(
            &conf("", KILL, "\toption disabled '1'\n", None, None),
            &t,
            down
        ),
        Mode::Normal
    );
    assert_eq!(
        forwarder_mode(&conf("", KILL, "", Some(""), None), &t, down),
        Mode::Normal
    );
    assert_eq!(
        forwarder_mode(&conf("", &off, "", None, None), &t, down),
        Mode::Normal
    );
    assert_eq!(
        forwarder_mode(
            &ck,
            &t,
            Some(r#"{"up":true,"since":1,"reason":null,"dns_ok":true}"#)
        ),
        Mode::Normal
    );
    assert_eq!(forwarder_mode(&ck, &t, Some("not json")), Mode::Normal);
    assert_eq!(forwarder_mode(&ck, &t, None), Mode::Normal);
    assert_eq!(
        forwarder_mode(&ck, &t, Some(r#"{"up":0}"#)),
        Mode::Refuse,
        "0 == false"
    );
}

#[test]
fn the_forwarders_table() {
    let passwd =
        "root:x:0:0:root:/root:/bin/ash\ndnsmasq:x:453:453:dnsmasq:/var/run/dnsmasq:/bin/false\n";
    assert!(has_user(passwd, "dnsmasq") && has_user(passwd, "root"));
    assert!(!has_user("xdnsmasq:x:1:1::/:/bin/false\n", "dnsmasq"));
    assert!(!has_user("dnsmasqx:x:1:1::/:/bin/false\n", "dnsmasq"));
    assert!(!has_user("", "dnsmasq"));
    let c = conf("", "", "", None, None);
    let t = wg(&c);
    assert!(
        forwarder_wanted(&c, &t, Mode::Refuse),
        "refuse mode, Use VPN's DNS off"
    );
    assert!(!forwarder_wanted(&c, &t, Mode::Normal));
    let rr = ruleset(std::slice::from_ref(&t), &[], &[]);
    assert!(rr.contains("table inet milkflint_vpn_dns {"));
    assert!(rr.contains("redirect to :5455"));
    assert!(rr.contains(
        "meta mark & 0xf0000000 == 0x10000000 meta l4proto { tcp, udp } th dport 53 iifname @home"
    ));
    // An owner match would affect the main dnsmasq too.
    assert!(!rr.contains("skuid"));
    assert!(rr.contains("hook output priority mangle - 1"));
    assert!(!rr.contains("elements"));
    let none = ruleset(&[], &[], &[]);
    assert!(!none.contains("redirect"));
    let t = ruleset(
        &[t],
        &[json!("br-lan"), json!("a\"b"), json!("bad\nline")],
        &[json!("br-guest")],
    );
    assert!(t.contains("\t\telements = { \"br-lan\" }\n"));
    assert!(
        t.contains("\tset intercept {\n\t\ttype ifname\n\t\telements = { \"br-guest\" }\n\t}\n")
    );
}

/// `wg_out` (slot 1) and an OpenVPN tunnel `ovpn_out` (slot 2), both with
/// home devices, `ovpn_out` "Use VPN's DNS" from its server.
fn two_tunnels(kill2: bool, runtime: Option<&str>) -> Configs {
    let net = format!(
        "{WG}\toption addresses '10.64.0.2/32'\n\
         config rule 'wg_out_via'\n\toption mark '0x10000000/0xf0000000'\n\
         config interface 'ovpn_out'\n\toption proto 'none'\n\toption device 'ovpn_out'\n\
         config rule 'ovpn_out_via'\n\toption mark '0x20000000/0xf0000000'\n{}",
        if kill2 {
            "config rule 'ovpn_out_kill'\n\toption action 'unreachable'\n"
        } else {
            ""
        }
    );
    let fw = "config rule 'wg_out_mark_lan'\n\toption src 'lan'\n\tlist src_mac 'aa:bb:cc:00:00:01'\n\
              config rule 'ovpn_out_mark_lan'\n\toption src 'lan'\n\tlist src_mac '!aa:bb:cc:00:00:01'\n";
    let mf = "config vpn_client 'vpn_client'\n\toption use_vpn_dns '1'\n\toption dns '10.64.0.1'\n\
              config vpn_tunnel 'ovpn_out'\n\toption use_vpn_dns '1'\n";
    let mut c = Configs {
        network: Some(pkg("network", &net)),
        firewall: Some(pkg("firewall", fw)),
        milkflint: Some(pkg("milkflint", mf)),
        dhcp: Some(pkg("dhcp", DIRECT)),
        openvpn: Some(pkg(
            "openvpn",
            "config openvpn 'ovpn_out'\n\toption enabled '1'\n",
        )),
        ..Configs::default()
    };
    if let Some(r) = runtime {
        drop(c.runtime.insert("ovpn_out".into(), r.into()));
    }
    c
}

#[test]
fn a_second_tunnels_forwarder() {
    let c = two_tunnels(
        false,
        Some(r#"{"up":true,"ipv6":"","dns":["10.8.0.1","fd00::1"]}"#),
    );
    let o = c.tunnel("ovpn_out").unwrap();
    assert_eq!((o.kind, o.slot, o.dns_port()), (Kind::OpenVpn, 2, 5456));
    let args = dnsmasq_args(&c, &o, Mode::Normal).unwrap();
    assert!(args.iter().any(|a| a == "--port=5456"));
    assert_eq!(
        servers_of(&args)
            .iter()
            .filter(|a| a.contains('@'))
            .collect::<Vec<_>>(),
        [&"--server=10.8.0.1@ovpn_out"],
        "the pushed servers, bound to its device; no IPv6 without an IPv6 address"
    );
    assert_eq!(files_of(&args), [DIRECT_FILE]);
    // the domains its server pushed: the VPN's own names may have private addresses; no one else's
    assert!(!args.iter().any(|a| a.contains("corp.example")));
    let named = two_tunnels(
        false,
        Some(r#"{"up":true,"dns":["10.8.0.1"],"domains":["corp.example.com","bad/name",7]}"#),
    );
    let nargs = dnsmasq_args(&named, &named.tunnel("ovpn_out").unwrap(), Mode::Normal).unwrap();
    assert_eq!(
        nargs
            .iter()
            .filter(|a| a.starts_with("--rebind-domain-ok="))
            .collect::<Vec<_>>(),
        [
            "--rebind-domain-ok=/lan/",
            "--rebind-domain-ok=/corp.example.com/"
        ]
    );
    let w = wg(&c);
    let wargs = dnsmasq_args(&c, &w, Mode::Normal).unwrap();
    assert!(wargs.iter().any(|a| a == "--port=5455"));
    assert!(
        !dnsmasq_args(&named, &wg(&named), Mode::Normal)
            .unwrap()
            .iter()
            .any(|a| a.contains("corp.example"))
    );
    assert!(wargs.iter().any(|a| a == "--server=10.64.0.1@wg_out"));
    // both forwarders, each its own redirect
    let both = forwarders(&c, |_| None);
    assert_eq!(
        both.iter()
            .map(|(t, m)| (t.name.as_str(), *m))
            .collect::<Vec<_>>(),
        [("wg_out", Mode::Normal), ("ovpn_out", Mode::Normal)]
    );
    let tunnels: Vec<Tunnel> = both.into_iter().map(|(t, _)| t).collect();
    let r = ruleset(&tunnels, &[json!("br-lan")], &[]);
    for (dev, mark) in [("wg_out", "0x10000000"), ("ovpn_out", "0x20000000")] {
        assert!(r.contains(&format!("oifname \"{dev}\" meta l4proto {{ tcp, udp }} th dport 53 meta mark set meta mark & 0x0fffffff | {mark}")));
    }
    let lines: Vec<&str> = r.split('\n').filter(|l| l.contains("redirect")).collect();
    assert_eq!(lines.len(), 4);
    assert!(
        lines[0].contains("== 0x10000000 ")
            && lines[0].ends_with("its VPN DNS\"")
            && lines[0].contains("redirect to :5455 ")
    );
    assert!(
        lines[2].contains("== 0x20000000 ")
            && lines[2].contains("@home")
            && lines[2].contains("redirect to :5456 ")
    );
    assert!(
        lines[3].contains("== 0x20000000 ")
            && lines[3].contains("@intercept")
            && lines[3].contains("redirect to :5456 ")
    );
    // nothing pushed yet: no forwarder for it; down with its kill switch: refuse mode
    let c = two_tunnels(true, None);
    assert_eq!(dnsmasq_args(&c, &o, Mode::Normal), None);
    let down = r#"{"up":false}"#.to_owned();
    let st = |t: &Tunnel| (t.name == "ovpn_out").then(|| down.clone());
    let both = forwarders(&c, st);
    assert_eq!(
        both.iter()
            .map(|(t, m)| (t.name.as_str(), *m))
            .collect::<Vec<_>>(),
        [("wg_out", Mode::Normal), ("ovpn_out", Mode::Refuse)]
    );
    let refuse = dnsmasq_args(&c, &o, Mode::Refuse).unwrap();
    assert!(refuse.iter().any(|a| a == "--port=5456"));
    assert_eq!(servers_of(&refuse), Vec::<&str>::new());
    assert_eq!(files_of(&refuse), [DIRECT_FILE]);
    // wg_out's own mode isn't touched by ovpn_out's state
    assert_eq!(forwarder_mode(&c, &wg(&c), Some(&down)), Mode::Normal);
    // not connected yet since boot, its watcher with no word yet: its kill switch refuses already,
    // rather than leave the lookups to the router's own DNS until its server's are known
    assert_eq!(forwarder_mode(&c, &o, None), Mode::Refuse);
    assert_eq!(
        forwarder_mode(&two_tunnels(false, None), &o, None),
        Mode::Normal,
        "without the kill switch the router's DNS answers meanwhile"
    );
    // connected: its server's DNS, or none (the router's DNS then, as the page says)
    for runtime in [
        r#"{"up":true,"dns":["10.8.0.1"]}"#,
        r#"{"up":true,"dns":[]}"#,
    ] {
        assert_eq!(
            forwarder_mode(&two_tunnels(true, Some(runtime)), &o, None),
            Mode::Normal,
            "{runtime}"
        );
    }
    // down again, its servers still known: the watcher's word decides, as before
    let known = two_tunnels(true, Some(r#"{"up":false,"dns":["10.8.0.1"]}"#));
    assert_eq!(forwarder_mode(&known, &o, None), Mode::Normal);
    assert_eq!(forwarder_mode(&known, &o, Some(&down)), Mode::Refuse);
}

#[test]
fn lists_as_uci_and_fw4_take_them() {
    let sp = conf(
        "",
        "",
        "\toption addresses '10.66.0.2/32 fd00:66::2/128'\n",
        None,
        Some("\toption use_vpn_dns '1'\n\toption dns '10.66.0.1 10.66.0.3 fd00:66::1'\n"),
    );
    assert_eq!(
        sp.vpn_dns_servers(&wg(&sp)).unwrap(),
        ["10.66.0.1", "10.66.0.3", "fd00:66::1"]
    );
    let spd = conf(
        "config domain 'wg_out_direct'\n\toption domain 'bank.example tv.example'\n",
        "",
        "",
        None,
        None,
    );
    assert_eq!(spd.direct(None), ["bank.example", "tv.example"]);

    // the page's host rule, in lower case, once each; the others for the log
    let names = [
        "BBC.co.uk",
        "bbc.co.uk",
        "a-b.example",
        "lan",
        "-a.example",
        "a-.example",
        "a..example",
        "1.2.3.4",
        "a.b_c.example",
        "x.example.",
        "a/b.example",
        "ok.example",
    ];
    let dhcp: String = std::iter::once("config ipset 'wg_out_direct'\n".to_owned())
        .chain(names.iter().map(|d| format!("\tlist domain '{d}'\n")))
        .collect();
    let mut left = Vec::new();
    assert_eq!(
        conf(&dhcp, "", "", None, None).direct(Some(&mut left)),
        ["bbc.co.uk", "a-b.example", "ok.example"]
    );
    assert_eq!(
        left,
        [
            "lan",
            "-a.example",
            "a-.example",
            "a..example",
            "1.2.3.4",
            "a.b_c.example",
            "x.example.",
            "a/b.example"
        ]
    );
}

#[test]
fn redirects_and_marks_follow_the_active_zones() {
    let c = Configs {
        firewall: Some(pkg(
            "firewall",
            "config zone\n option name lan\n option device br-main\n\
             config zone\n option name lan\n option device br-other\n\
             config zone\n option name old\n option enabled off\n option device br-old\n\
             config zone\n option name wan\n option masq yes\n option device eth1\n\
             config zone\n option name wan6\n option masq6 true\n option device eth2\n\
             config redirect milkflint_dns_intercept\n option src lan\n\
             config redirect milkflint_dns_intercept_old\n option src old\n\
             config redirect milkflint_dns_intercept_wan\n option src wan\n option enabled no\n\
             config rule wg_out_mark_lan\n option src lan\n\
             config rule wg_out_mark_wan\n option src wan\n option enabled false\n",
        )),
        ..Configs::default()
    };
    let l3 = BTreeMap::new();
    let home = vec![json!("br-main"), json!("br-other")];
    assert_eq!(zone_devices(&c, &l3), (home.clone(), home.clone()));
    assert_eq!(
        marked(&c, &l3, &Tunnel::legacy()).zones,
        [(home, Vec::new())]
    );
}

#[test]
fn zones_and_marked_devices() {
    let network = "config interface 'lan'\n\toption device 'br-lan'\nconfig interface 'ghost'\n\toption ifname 'eth7'\n\
                   config interface 'iot'\n\tlist device 'x'\n";
    let firewall = "config zone\n\toption name 'lan'\n\tlist network 'lan'\n\
                    config zone\n\toption name 'wan'\n\toption masq '1'\n\toption network 'wan'\n\
                    config zone\n\toption name 'guest'\n\toption device 'br-guest  eth9'\n\toption network 'lan ghost iot'\n\
                    config zone\n\toption name 'off'\n\toption enabled '0'\n\toption device 'br-off'\n\
                    config redirect 'milkflint_dns_intercept'\n\toption src 'guest'\n\
                    config redirect 'milkflint_dns_intercept_X'\n\toption src 'lan'\n\
                    config redirect 'milkflint_dns_intercept_w1'\n\toption src 'wan'\n\
                    config redirect 'milkflint_dns_intercept_off'\n\toption enabled '0'\n\toption src 'off'\n\
                    config rule 'wg_out_mark_lan'\n\toption src 'lan'\n\
                    config rule 'wg_out_mark_guest'\n\toption src 'guest'\n\tlist src_mac 'AA:BB:CC:00:00:01'\n\
                    config rule 'wg_out_mark_off'\n\toption enabled '0'\n\toption src 'wan'\n\
                    config rule 'wg_out_skip'\n\tlist src_mac 'aa:bb:cc:00:00:02'\n";
    let c = Configs {
        network: Some(pkg("network", network)),
        firewall: Some(pkg("firewall", firewall)),
        ..Configs::default()
    };
    let dump = json!({ "interface": [
        { "interface": "lan", "l3_device": "br-lan", "device": "eth0" },
        { "interface": "wan", "device": "eth1" },
        { "interface": "dead", "l3_device": "", "device": "" },
        "junk"
    ] });
    let l3 = l3_devices(&c, Some(&dump));
    assert_eq!(l3.get("lan"), Some(&json!("br-lan")));
    assert_eq!(l3.get("wan"), Some(&json!("eth1")));
    assert_eq!(
        l3.get("ghost"),
        Some(&json!("eth7")),
        "UCI's ifname for one netifd doesn't have"
    );
    assert_eq!(l3.get("iot"), Some(&json!(["x"])));
    assert!(!l3.contains_key("dead"));
    let (home, intercept) = zone_devices(&c, &l3);
    // sorted as text: a list's `[ "x" ]` first, as ucode's sort() has it
    assert_eq!(
        home,
        [
            json!(["x"]),
            json!("br-guest"),
            json!("br-lan"),
            json!("eth7"),
            json!("eth9")
        ]
    );
    // the guest zone's and the masqueraded one's (`_w1`); `_X` isn't an
    // intercept, `_off` is turned off
    assert_eq!(
        intercept,
        [
            json!(["x"]),
            json!("br-guest"),
            json!("br-lan"),
            json!("eth1"),
            json!("eth7"),
            json!("eth9")
        ]
    );
    let m = marked(&c, &l3, &Tunnel::legacy());
    assert_eq!(m.macs, [vec!["AA:BB:CC:00:00:01".to_owned()]]);
    assert_eq!(
        m.zones,
        [(vec![json!("br-lan")], vec!["aa:bb:cc:00:00:02".to_owned()])]
    );
}

#[test]
fn share_rules_with_negated_macs() {
    assert_eq!(
        split_macs(&[
            "aa:bb:cc:00:00:01".into(),
            "!AA:BB:CC:00:00:02".into(),
            "! aa:bb:cc:00:00:03".into(),
            "!".into(),
            " ".into(),
            "aa:bb:cc:00:00:02".into(),
        ]),
        (
            vec!["aa:bb:cc:00:00:01".to_owned()],
            vec![
                "AA:BB:CC:00:00:02".to_owned(),
                "aa:bb:cc:00:00:03".to_owned()
            ]
        ),
        "a MAC both listed and negated isn't matched"
    );
    let network = "config interface 'lan'\n\toption device 'br-lan'\nconfig interface 'guest'\n\toption device 'br-guest'\n";
    let firewall = "config zone\n\toption name 'lan'\n\tlist network 'lan'\n\
                    config zone\n\toption name 'guest'\n\tlist network 'guest'\n\
                    config rule 'wg_out2_mark_lan'\n\toption src 'lan'\n\tlist src_mac '!aa:bb:cc:00:00:01'\n\tlist src_mac '!aa:bb:cc:00:00:02'\n\
                    config rule 'wg_out2_mark6_lan'\n\toption src 'lan'\n\tlist src_mac '!aa:bb:cc:00:00:01'\n\tlist src_mac '!aa:bb:cc:00:00:02'\n\
                    config rule 'wg_out2_mark6_guest'\n\toption src 'guest'\n\
                    config rule 'wg_out_mark_lan'\n\toption src 'lan'\n\tlist src_mac 'aa:bb:cc:00:00:01'\n\
                    config rule 'wg_out_skip'\n\tlist src_mac 'aa:bb:cc:00:00:09'\n";
    let c = Configs {
        network: Some(pkg("network", network)),
        firewall: Some(pkg("firewall", firewall)),
        ..Configs::default()
    };
    let l3 = l3_devices(&c, None);
    let two = Tunnel {
        name: "wg_out2".into(),
        kind: Kind::WireGuard,
        slot: 2,
    };
    let m = marked(&c, &l3, &two);
    assert!(m.macs.is_empty(), "wg_out's listed device isn't wg_out2's");
    assert_eq!(
        m.zones,
        [
            (
                vec![json!("br-lan")],
                vec![
                    "aa:bb:cc:00:00:01".to_owned(),
                    "aa:bb:cc:00:00:02".to_owned()
                ]
            ),
            (vec![json!("br-guest")], Vec::new()),
        ],
        "every home device but the two (the IPv6 twin once), the guest network whole; wg_out_skip is wg_out's"
    );
    let m = marked(&c, &l3, &Tunnel::legacy());
    assert_eq!(m.macs, [vec!["aa:bb:cc:00:00:01".to_owned()]]);
    assert_eq!(m.zones, Vec::new());
}

#[test]
fn the_tailnets_names_come_from_the_router() {
    let dhcp = "config dnsmasq\n\tlist server '/tail1234.ts.net/100.100.100.100'\n\
                \tlist rebind_domain '/tail1234.ts.net/'\n";
    let on = "\toption use_vpn_dns '1'\n\toption dns '10.64.0.1'\n";
    let c = conf(dhcp, "", "", None, Some(on));
    let args = dnsmasq_args(&c, &wg(&c), Mode::Normal).unwrap();
    let count = |a: &str| args.iter().filter(|x| *x == a).count();
    assert_eq!(count("--server=/tail1234.ts.net/127.0.0.1#53"), 1);
    assert_eq!(count("--rebind-domain-ok=/tail1234.ts.net/"), 1);
}

#[test]
fn what_leaves_a_forwarder_or_a_zone_out() {
    // turned off, it has no forwarder to refuse with either
    let c = conf("", "", "\toption disabled '1'\n", None, None);
    assert_eq!(dnsmasq_args(&c, &wg(&c), Mode::Refuse), None);
    // names dnsmasq couldn't take
    let c = conf(
        "config dnsmasq\n\tlist rebind_domain '/work.example/'\n\tlist rebind_domain 'two words'\n",
        "",
        "",
        None,
        Some("\toption use_vpn_dns '1'\n\toption dns '10.0.0.1'\n"),
    );
    let args = dnsmasq_args(&c, &wg(&c), Mode::Normal).unwrap();
    let rebind: Vec<&str> = args
        .iter()
        .filter_map(|a| a.strip_prefix("--rebind-domain-ok="))
        .collect();
    assert_eq!(rebind, ["/lan/", "/work.example/"]);
    // nor a domain of the router's own that isn't one
    let c = conf(
        "config dnsmasq\n\toption domain 'two words'\n",
        "",
        "",
        None,
        Some("\toption use_vpn_dns '1'\n\toption dns '10.0.0.1'\n"),
    );
    let args = dnsmasq_args(&c, &wg(&c), Mode::Normal).unwrap();
    assert!(args.contains(&"--stop-dns-rebind".to_owned()));
    assert!(!args.iter().any(|a| a.contains("two words")));
    // two zones on one device, one of them caught twice
    let firewall = "config zone\n\toption name 'a'\n\toption device 'br-lan'\n\
                    config zone\n\toption name 'b'\n\toption device 'br-lan'\n\tlist network 'gone'\n\
                    config redirect 'milkflint_dns_intercept_a'\n\toption src 'a'\n\
                    config redirect 'milkflint_dns_intercept_b'\n\toption src 'b'\n\
                    config redirect 'milkflint_dns_intercept_c'\n\toption src 'gone'\n";
    let c = Configs {
        firewall: Some(pkg("firewall", firewall)),
        ..Configs::default()
    };
    let one = vec![json!("br-lan")];
    assert_eq!(zone_devices(&c, &l3_devices(&c, None)), (one.clone(), one));
}
