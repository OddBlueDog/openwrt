//! The forwarder's arguments, mode and table on fixtures, as
//! the router test suite checked `vpn-dns.uc`.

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
    }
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
    let args = dnsmasq_args(&c, Mode::Refuse).unwrap();
    assert!(args.iter().any(|a| a == "--no-resolv"));
    assert_eq!(
        servers_of(&args),
        [
            "--server=/bank.example/127.0.0.1#53",
            "--server=/tv.example/127.0.0.1#53"
        ]
    );
    assert!(!args.iter().any(|a| a.contains("rebind")));
    let none = dnsmasq_args(&conf("", "", "", None, None), Mode::Refuse).unwrap();
    assert_eq!(servers_of(&none), Vec::<&str>::new());
    assert_eq!(
        none,
        [
            "--conf-file=/dev/null",
            "--keep-in-foreground",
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
    let args = dnsmasq_args(&vc, Mode::Normal).unwrap();
    let direct: Vec<&str> = args
        .iter()
        .filter(|a| {
            a.starts_with("--server=/bank.example/") || a.starts_with("--server=/tv.example/")
        })
        .map(String::as_str)
        .collect();
    assert_eq!(
        direct,
        [
            "--server=/bank.example/127.0.0.1#53",
            "--server=/tv.example/127.0.0.1#53"
        ]
    );
    assert!(!args.iter().any(|a| a.contains("bad")));
    let plain = dnsmasq_args(&conf("", "", "", None, on), Mode::Normal).unwrap();
    assert!(!plain.iter().any(|a| a.contains("example")));
    // the whole of it, in order
    assert_eq!(
        plain.get(8).map(String::as_str),
        Some("--server=/lan/127.0.0.1#53")
    );
    assert_eq!(
        plain.get(11).map(String::as_str),
        Some("--server=/d.f.ip6.arpa/127.0.0.1#53")
    );
    assert_eq!(
        plain.get(27).map(String::as_str),
        Some("--server=/31.172.in-addr.arpa/127.0.0.1#53")
    );
    assert_eq!(
        &plain[28..],
        [
            "--server=9.9.9.9",
            "--stop-dns-rebind",
            "--rebind-domain-ok=/lan/"
        ]
    );
    // Use VPN's DNS off: none
    assert_eq!(
        dnsmasq_args(&conf(DIRECT, "", "", None, None), Mode::Normal),
        None
    );

    // the DNS page's records, rebind domains, a list domain, junk cache size
    let dhcp = "config dnsmasq\n\toption cachesize '150'\n\toption rebind_localhost '1'\n\
                \tlist rebind_domain '/plex.direct/'\n\tlist rebind_domain '//x.example//'\n\tlist rebind_domain 'bad/one'\n\
                config domain 'r1'\n\toption name 'nas.home'\nconfig domain 'r2'\n\toption name 'bad name'\n\
                config domain 'r3'\n\toption name 'nas.home'\n";
    let a = dnsmasq_args(&conf(dhcp, "", "", None, on), Mode::Normal).unwrap();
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
            "--rebind-domain-ok=/plex.direct/"
        ],
        "one slash each side comes off: //x.example// keeps one, and isn't a name"
    );
    let odd = "config dnsmasq\n\tlist domain 'lan'\n\tlist domain 'home'\n\toption cachesize '12abc'\n\toption rebind_protection '0'\n";
    let a = dnsmasq_args(&conf(odd, "", "", None, on), Mode::Normal).unwrap();
    assert!(a.iter().any(|x| x == "--cache-size=1000"));
    assert!(
        !a.iter()
            .any(|x| x.contains("rebind") || x.contains("/lan/") || x.contains("/home/"))
    );
}

#[test]
fn the_forwarders_mode() {
    let down = Some(r#"{"up":false,"since":1,"reason":"no-answer","dns_ok":null}"#);
    let ck = conf("", KILL, "", None, None);
    let cn = conf("", "", "", None, None);
    assert_eq!(forwarder_mode(&ck, down), Mode::Refuse);
    assert_eq!(forwarder_mode(&cn, down), Mode::Normal);
    let off = format!("{KILL}\toption disabled '1'\n");
    assert_eq!(
        forwarder_mode(&conf("", &off, "\toption disabled '1'\n", None, None), down),
        Mode::Normal
    );
    assert_eq!(
        forwarder_mode(&conf("", KILL, "\toption disabled '1'\n", None, None), down),
        Mode::Normal
    );
    assert_eq!(
        forwarder_mode(&conf("", KILL, "", Some(""), None), down),
        Mode::Normal
    );
    assert_eq!(
        forwarder_mode(&conf("", &off, "", None, None), down),
        Mode::Normal
    );
    assert_eq!(
        forwarder_mode(
            &ck,
            Some(r#"{"up":true,"since":1,"reason":null,"dns_ok":true}"#)
        ),
        Mode::Normal
    );
    assert_eq!(forwarder_mode(&ck, Some("not json")), Mode::Normal);
    assert_eq!(forwarder_mode(&ck, None), Mode::Normal);
    assert_eq!(
        forwarder_mode(&ck, Some(r#"{"up":0}"#)),
        Mode::Refuse,
        "0 == false"
    );
}

#[test]
fn the_forwarders_table() {
    let passwd = "root:x:0:0:root:/root:/bin/ash\nadguardvpn:x:854:854:adguardvpn:/var/run/adguardvpn:/bin/false\n";
    assert_eq!(vpn_uid(passwd).as_deref(), Some("854"));
    assert_eq!(vpn_uid("xadguardvpn:x:1:1::/:/bin/false\n"), None);
    assert_eq!(
        vpn_uid("adguardvpn:x:abc:1::/:\nadguardvpn:x:9:9::/:\n").as_deref(),
        Some("9")
    );
    assert_eq!(vpn_uid(""), None);
    let c = conf("", "", "", None, None);
    assert!(
        ruleset_wanted(&c, Mode::Refuse, Some("854")),
        "refuse mode, Use VPN's DNS off"
    );
    assert!(!ruleset_wanted(&c, Mode::Normal, Some("854")));
    assert!(!ruleset_wanted(&c, Mode::Refuse, None));
    let rr = ruleset("854", &[], &[]);
    assert!(rr.contains("table inet milkflint_vpn_dns {"));
    assert!(rr.contains("redirect to :5455"));
    assert!(rr.contains("meta skuid 854 meta mark set meta mark & 0x0fffffff | 0x10000000"));
    assert!(!rr.contains("elements"));
    let t = ruleset(
        "854",
        &[json!("br-lan"), json!("a\"b"), json!("bad\nline")],
        &[json!("br-guest")],
    );
    assert!(t.contains("\t\telements = { \"br-lan\" }\n"));
    assert!(
        t.contains("\tset intercept {\n\t\ttype ifname\n\t\telements = { \"br-guest\" }\n\t}\n")
    );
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
        sp.servers().unwrap(),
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
    // the guest zone's and the masqueraded one's (`_w1`); `_X` isn't an intercept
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
    let m = marked(&c, &l3);
    assert_eq!(m.macs, [vec!["AA:BB:CC:00:00:01".to_owned()]]);
    assert_eq!(
        m.zones,
        [(vec![json!("br-lan")], vec!["aa:bb:cc:00:00:02".to_owned()])]
    );
    assert!(
        is_mark_rule("wg_out_mark_a_1")
            && !is_mark_rule("wg_out_mark_")
            && !is_mark_rule("wg_out_mark_A")
    );
}
