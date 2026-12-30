//! The watcher's rules on fixtures, as the router test suite
//! checked `vpn-watch.uc`, and the page's readers.

use proptest::prelude::*;
use serde_json::json;

use super::*;

const T: i64 = 1_764_000_000;

fn wg() -> Tunnel {
    Tunnel::legacy()
}

/// A sample as [`sample`] makes them.
fn s(at: i64, rx: i64, tx: i64, hs: i64, ka: Option<i64>) -> Sample {
    s_up(at, rx, tx, hs, ka, true)
}

fn s_up(at: i64, rx: i64, tx: i64, hs: i64, ka: Option<i64>, up_if: bool) -> Sample {
    Sample {
        up_if,
        handshakes: true,
        hs,
        rx,
        tx,
        keepalive: ka,
        at,
    }
}

#[test]
fn sample_reads_both_dumps() {
    let one = "cHJpdmF0ZQ==\tcHVibGlj\t51820\toff\n\
               cGVlcg==\t(none)\t203.0.113.5:51820\t0.0.0.0/0,::/0\t1764000000\t9000\t20000\t25\n";
    let x = sample("wg_out", Some(one), true, T + 5);
    assert_eq!(
        (x.hs, x.rx, x.tx, x.keepalive),
        (1_764_000_000, 9000, 20000, Some(25))
    );
    assert!(x.up_if);
    assert_eq!(x.at, T + 5);

    let all = "wg_in\tcHJpdg==\tcHVi\t51821\toff\n\
               wg_in\tcGhvbmU=\t(none)\t198.51.100.7:4500\t10.0.1.2/32\t1764000100\t777\t888\toff\n\
               wg_out\tcHJpdmF0ZQ==\tcHVibGlj\t0\t0x2000\n\
               wg_out\tcGVlcg==\t(none)\t203.0.113.5:51820\t0.0.0.0/0\t1763999000\t100\t200\toff\n\
               wg_out\tc2Vjb25k\tcHNr\t203.0.113.6:51820\t::/0\t1763999500\t1000\t2000\t30\n";
    let x = sample("wg_out", Some(all), true, T);
    // only wg_out's peers, rx and tx summed, the newest handshake
    assert_eq!((x.rx, x.tx, x.hs), (1100, 2200, 1_763_999_500));
    // a peer's keepalive, the other's off
    assert_eq!(x.keepalive, Some(30));

    let never =
        "cHJpdmF0ZQ==\tcHVibGlj\t51820\toff\ncGVlcg==\t(none)\t(none)\t0.0.0.0/0\t0\t0\t0\toff\n";
    let x = sample("wg_out", Some(never), true, T);
    assert_eq!((x.keepalive, x.hs), (None, 0));
    // no wg_out in the kernel is down, whatever netifd says
    let x = sample("wg_out", Some(""), true, T);
    assert_eq!((x.up_if, x.rx, x.tx, x.hs), (false, 0, 0, 0));
    assert!(!sample("wg_out", Some(one), false, T).up_if);
    assert!(!sample("wg_out", None, true, T).up_if);
    // junk numbers count as nothing, negative ones too
    let junk = "a\tb\t1\toff\np\t(none)\t(none)\t(none)\tx\t-5\t1.5\t-3\n";
    let x = sample("wg_out", Some(junk), true, T);
    assert_eq!((x.hs, x.rx, x.tx, x.keepalive), (0, 0, 1, None));
}

#[test]
fn judge_after_the_clock_is_set_back() {
    // data went out with nothing back, before and after
    let back = T - 86_400;
    let mut h: Vec<Sample> = [T, back, back + 10, back + 20]
        .iter()
        .zip([20_000, 30_000, 40_000, 50_000])
        .map(|(at, tx)| s(*at, 5000, tx, *at, Some(25)))
        .collect();
    assert_eq!(judge(&mut h, back + 20), Some("no-answer"));
    assert_eq!(h.len(), 3, "the one from before it says nothing");
}

#[test]
fn judge_suspects() {
    let mut h = vec![
        s(T, 5000, 20000, T - 60, Some(25)),
        s(T + 16, 5000, 30000, T - 60, Some(25)),
    ];
    assert_eq!(
        judge(&mut h, T + 16),
        Some("no-answer"),
        "tx +10 kB, rx +0 over 16 s"
    );
    let mut h = vec![
        s(T, 5000, 20000, T - 60, Some(25)),
        s(T + 14, 5000, 30000, T - 60, Some(25)),
    ];
    assert_eq!(judge(&mut h, T + 14), None, "... over 14 s is nothing yet");
    let mut h = vec![
        s(T, 5000, 20000, T - 60, Some(25)),
        s(T + 10, 5600, 30000, T - 60, Some(25)),
        s(T + 20, 5600, 30000, T - 60, Some(25)),
    ];
    assert_eq!(
        judge(&mut h, T + 20),
        None,
        "rx grew after the data was sent"
    );
    let mut h = vec![
        s(T, 5000, 20000, T - 60, Some(25)),
        s(T + 10, 9000, 90000, T - 60, Some(25)),
        s(T + 20, 13000, 160_000, T - 60, Some(25)),
    ];
    assert_eq!(judge(&mut h, T + 20), None, "a busy tunnel");

    assert_eq!(
        judge(&mut vec![s(T, 5000, 20000, T - 181, Some(25))], T),
        Some("no-answer")
    );
    assert_eq!(
        judge(&mut vec![s(T, 5000, 20000, T - 180, Some(25))], T),
        None
    );
    assert_eq!(
        judge(&mut vec![s(T, 5000, 20000, T - 181, None)], T),
        None,
        "no keepalive: age ignored"
    );
    let mut h = vec![
        s(T, 5000, 20000, T - 5000, None),
        s(T + 10, 5000, 20000, T - 5000, None),
        s(T + 20, 5000, 20000, T - 5000, None),
    ];
    assert_eq!(
        judge(&mut h, T + 20),
        None,
        "an idle tunnel without keepalive"
    );

    let mut h = vec![
        s(T, 5000, 20000, T - 60, Some(25)),
        s_up(T + 10, 5000, 20000, T - 60, Some(25), false),
    ];
    assert_eq!(judge(&mut h, T + 10), Some("interface"));

    let zeros = |ats: &[i64]| -> Vec<Sample> { ats.iter().map(|a| s(*a, 0, 0, 0, None)).collect() };
    assert_eq!(
        judge(&mut zeros(&[T, T + 10, T + 20, T + 31]), T + 31),
        Some("no-handshake")
    );
    assert_eq!(
        judge(&mut zeros(&[T, T + 10, T + 20, T + 29]), T + 29),
        None
    );
    let mut h = vec![
        s_up(T, 0, 0, 0, Some(25), false),
        s_up(T + 10, 0, 0, 0, Some(25), false),
        s(T + 20, 0, 0, 0, Some(25)),
        s(T + 40, 0, 0, 0, Some(25)),
    ];
    assert_eq!(
        judge(&mut h, T + 40),
        None,
        "counted from when the interface came up"
    );
}

#[test]
fn judge_keepalives_resets_and_history() {
    // keepalives alone (32 bytes each) aren't data waiting for an answer
    let mut h = vec![
        s(T, 5000, 20000, T - 100, Some(25)),
        s(T + 10, 5000, 20032, T - 100, Some(25)),
        s(T + 20, 5000, 20032, T - 100, Some(25)),
        s(T + 30, 5000, 20064, T - 100, Some(25)),
        s(T + 40, 5000, 20064, T - 100, Some(25)),
        s(T + 50, 5000, 20096, T - 100, Some(25)),
    ];
    assert_eq!(judge(&mut h, T + 50), None);
    // data sent in the last step: 10 s isn't 15 s yet
    let mut h = vec![
        s(T, 5000, 20000, T - 60, Some(25)),
        s(T + 10, 5000, 20000, T - 60, Some(25)),
        s(T + 20, 5000, 20000, T - 60, Some(25)),
        s(T + 30, 5000, 25000, T - 60, Some(25)),
    ];
    assert_eq!(judge(&mut h, T + 30), None);
    h.push(s(T + 40, 5000, 25296, T - 60, Some(25)));
    assert_eq!(judge(&mut h, T + 40), Some("no-answer"));

    // netifd made wg_out again: its counters start from 0
    let old = s(T + 10, 5000, 25000, T - 60, Some(25));
    let mut h = vec![
        s(T, 5000, 20000, T - 60, Some(25)),
        old.clone(),
        s(T + 20, 0, 148, 0, Some(25)),
    ];
    assert_eq!(judge(&mut h, T + 20), None, "counters reset is nothing");
    assert_eq!(
        (h.len(), h[0].at),
        (1, T + 20),
        "... and the history before it is cleared"
    );
    h.push(s(T + 30, 0, 444, 0, Some(25)));
    h.push(s(T + 40, 0, 740, 0, Some(25)));
    assert_eq!(judge(&mut h, T + 40), Some("no-answer"));
    assert!(
        !answered(Some(&old), Some(&h[0]), false),
        "the new interface's empty counters aren't an answer"
    );
    let mut h = vec![
        s(T, 5000, 20000, T - 60, Some(25)),
        s_up(T + 10, 5000, 20000, T - 60, Some(25), false),
        s_up(T + 20, 0, 0, 0, Some(25), false),
    ];
    assert_eq!(judge(&mut h, T + 20), Some("interface"));

    let mut h: Vec<Sample> = (0..40)
        .map(|i| {
            s(
                T + i * 10,
                5000 + i * 1000,
                20000 + i * 1000,
                T + i * 10 - 5,
                Some(25),
            )
        })
        .collect();
    let _ = judge(&mut h, T + 390);
    assert!(
        h.len() <= 13 && h.last().unwrap().at == T + 390,
        "the last two minutes"
    );
    assert_eq!(judge(&mut Vec::new(), T), None);
}

#[test]
fn answered_windows() {
    let before = s(T, 5000, 20000, T - 60, Some(25));
    assert!(answered(
        Some(&before),
        Some(&s(T + 2, 5092, 20148, T - 60, Some(25))),
        false
    ));
    assert!(!answered(
        Some(&before),
        Some(&s(T + 2, 5000, 20148, T - 60, Some(25))),
        false
    ));
    assert!(answered(
        Some(&before),
        Some(&s(T + 2, 5000, 20148, T - 60, Some(25))),
        true
    ));
    assert!(answered(
        Some(&before),
        Some(&s(T + 2, 5000, 20148, T + 1, Some(25))),
        false
    ));
    assert!(!answered(None, None, false));
}

const F: Event = Event {
    suspect: Some("no-answer"),
    probed: true,
    answered: false,
    now: 0,
};
const A: Event = Event {
    suspect: Some("no-answer"),
    probed: true,
    answered: true,
    now: 0,
};
const Q: Event = Event {
    suspect: None,
    probed: false,
    answered: false,
    now: 0,
};
const I: Event = Event {
    suspect: Some("interface"),
    probed: true,
    answered: false,
    now: 0,
};

/// The states after each event, the n-th at `t0 + n * 10`.
fn run(st: &State, evs: &[Event], t0: i64) -> Vec<State> {
    let mut st = st.clone();
    let mut out = Vec::new();
    for (i, ev) in evs.iter().enumerate() {
        let now = t0 + (i64::try_from(i).unwrap() + 1) * 10;
        st = step(&st, &Event { now, ..*ev });
        out.push(st.clone());
    }
    out
}

fn ups(states: &[State]) -> String {
    states
        .iter()
        .map(|x| if x.up { 'U' } else { 'D' })
        .collect()
}

#[test]
fn step_counts() {
    let start = start(T);
    assert_eq!(
        state_text(&start, None),
        r#"{ "up": true, "since": 1764000000, "reason": null, "dns_ok": null }"#
    );
    let r = run(&start, &[F, F, F], T);
    assert_eq!(ups(&r), "UUD");
    assert_eq!(
        (r[2].reason.clone(), r[2].since.clone()),
        (json!("no-answer"), json!(T + 30))
    );
    assert_eq!(ups(&run(&start, &[F, F, A, F], T)), "UUUU");
    assert_eq!(ups(&run(&start, &[F, F, Q, F], T)), "UUUU");
    let fi = Event {
        suspect: Some("interface"),
        ..F
    };
    assert_eq!(run(&start, &[fi, fi, fi], T)[2].reason, json!("interface"));
    let _ = step(&start, &Event { now: T + 10, ..F });
    assert_eq!(start.fails, 0, "the state it was given is left alone");

    let down = r[2].clone();
    let r = run(&down, &[A, A, A], T + 30);
    assert_eq!(
        ups(&r),
        "DDU",
        "up after the third, with no wait for a fresh handshake"
    );
    assert_eq!(
        (r[2].since.clone(), r[2].reason.clone()),
        (json!(T + 60), Value::Null)
    );
    assert_eq!((r[2].fails, r[2].oks), (0, 0));
    assert_eq!(ups(&run(&down, &[A, A, F, A, A, A], T + 30)), "DDDDDU");
    assert_eq!(ups(&run(&down, &[F, F, F, F], T + 30)), "DDDD");
    assert_eq!(run(&down, &[F, F], T + 30)[1].since, json!(T + 30));
    assert_eq!(ups(&run(&down, &[A, A, Q, A], T + 30)), "DDDU");
    // the interface down needs 3 probes, with no shortcut
    assert_eq!(ups(&run(&start, &[I, I, I], T)), "UUD");

    // a busy tunnel whose DNS probes time out never goes down
    let mut st = start;
    for i in 0..20 {
        let b = s(
            T + i * 10,
            100_000 + i * 50000,
            200_000 + i * 90000,
            T - 60,
            Some(25),
        );
        let a = s(
            T + i * 10 + 2,
            100_000 + i * 50000 + 9000,
            200_000 + i * 90000 + 16000,
            T - 60,
            Some(25),
        );
        st = step(
            &st,
            &Event {
                suspect: Some("no-answer"),
                probed: true,
                answered: answered(Some(&b), Some(&a), false),
                now: T + i * 10 + 2,
            },
        );
        assert!(st.up);
    }
}

#[test]
fn plan_says_what_a_change_does() {
    let p = |wu, wk, u, k| {
        let a = plan(Side { up: wu, ks: wk }, Side { up: u, ks: k });
        format!("{:?}/{}/{}", a.table, a.cut, a.reload)
    };
    assert_eq!(p(true, false, false, false), "Some(Off)/true/true");
    assert_eq!(p(true, true, false, true), "Some(On)/false/true");
    assert_eq!(p(false, false, true, false), "Some(Delete)/true/true");
    assert_eq!(p(false, true, true, true), "Some(Delete)/false/true");
    assert_eq!(p(false, false, true, true), "Some(Delete)/true/true");
    assert_eq!(p(false, true, true, false), "Some(Delete)/true/true");
    assert_eq!(p(false, false, false, true), "Some(On)/true/true");
    assert_eq!(p(false, true, false, false), "Some(Off)/true/true");
    assert_eq!(p(true, true, false, false), "Some(Off)/true/true");
    assert_eq!(p(true, false, false, true), "Some(On)/false/true");
    assert_eq!(p(true, false, true, true), "None/false/false");
    assert_eq!(p(false, true, false, true), "None/false/false");
    assert_eq!(p(true, false, true, false), "None/false/false");
}

#[test]
fn dns_ok_from_the_probes() {
    assert_eq!(dns_state(Some(true), false, Some(true), true), None);
    assert_eq!(dns_state(Some(false), true, None, true), Some(false));
    assert_eq!(dns_state(None, true, None, true), None);
    assert_eq!(dns_state(Some(false), true, Some(true), false), Some(true));
    assert_eq!(dns_state(Some(true), true, Some(false), true), Some(false));
    assert_eq!(dns_state(Some(true), true, Some(false), false), Some(true));
}

/// The line of `text` with `part` in it.
fn line_with<'a>(text: &'a str, part: &str) -> &'a str {
    text.split('\n')
        .find(|l| l.contains(part))
        .unwrap_or_default()
}

fn names(v: &[&str]) -> Vec<Value> {
    v.iter().map(|d| json!(d)).collect()
}

#[test]
fn the_down_tables() {
    let off = down_ruleset(&wg(), false, &names(&["br-lan", "br-guest"]), 0);
    assert!(off.contains("table inet milkflint_vpn_down_wg_out {"));
    assert!(off.contains(r#""br-lan", "br-guest""#));
    assert!(off.contains("type filter hook prerouting priority mangle + 1;"));
    assert!(off.contains(
        "iifname @ifaces meta mark & 0xf0000000 == 0x10000000 meta mark set meta mark & 0x0fffffff"
    ));
    for none in ["redirect", "reject", "drop"] {
        assert!(!off.contains(none));
    }

    let on = down_ruleset(&wg(), true, &names(&["br-lan"]), 2);
    assert!(on.contains("table inet milkflint_vpn_down_wg_out {"));
    assert!(on.contains("type nat hook prerouting priority dstnat - 6;"));
    assert!(on.contains("redirect to :5455"));
    assert!(line_with(&on, "redirect").contains(
        "iifname @ifaces meta mark & 0xf0000000 == 0x10000000 meta l4proto { tcp, udp } th dport 53 "
    ));
    assert!(on.contains("type filter hook input priority filter - 1;"));
    assert!(line_with(&on, "dport 853 ").contains("reject"));
    assert!(line_with(&on, "ct original proto-dst 53").contains(
        "iifname @ifaces meta mark & 0xf0000000 == 0x10000000 meta l4proto { tcp, udp } th dport != 5455 ct original proto-dst 53 "
    ));
    assert!(line_with(&on, "ct original proto-dst 53").contains("drop"));
    assert!(line_with(&on, "dport 853 ").contains("meta mark & 0xf0000000 == 0x10000000"));
    assert!(on.contains("type filter hook forward priority filter - 1;"));
    assert!(line_with(&on, "th dport { 53, 853 }").contains("drop"));
    assert!(line_with(&on, "redirect").contains("2 direct sites"));
    assert!(!on.contains("meta mark set"));
    assert!(!on.contains("priority mangle"));
    assert!(down_ruleset(&wg(), true, &[], 1).contains("only the 1 direct site\""));
    assert!(down_ruleset(&wg(), true, &[], 0).contains("which answers nothing\""));

    let odd = down_ruleset(
        &wg(),
        false,
        &[
            json!("br-lan"),
            json!("a\"b"),
            json!("c\\d"),
            json!(""),
            Value::Null,
            json!("eth0.2"),
            json!("x".repeat(16)),
        ],
        0,
    );
    assert!(odd.contains(r#"elements = { "br-lan", "eth0.2" }"#));
    assert!(!down_ruleset(&wg(), true, &[], 0).contains("elements"));
    // the whole of one, byte for byte
    assert_eq!(
        down_ruleset(&wg(), false, &names(&["br-lan"]), 0),
        "table inet milkflint_vpn_down_wg_out\ndelete table inet milkflint_vpn_down_wg_out\ntable inet milkflint_vpn_down_wg_out {\n\
         \tset ifaces {\n\t\ttype ifname\n\t\telements = { \"br-lan\" }\n\t}\n\
         \tchain prerouting {\n\t\ttype filter hook prerouting priority mangle + 1; policy accept;\n\
         \t\tiifname @ifaces meta mark & 0xf0000000 == 0x10000000 meta mark set meta mark & 0x0fffffff counter comment \"MilkFlint: VPN down, no kill switch: its devices go out directly\"\n\
         \t}\n}\n"
    );
}

#[test]
fn the_probe() {
    let q = probe_query(0x1234);
    assert_eq!((q[0], q[1]), (18, 52));
    assert_eq!((q[2], q[5]), (1, 1), "one question, recursion desired");
    let name = b"\x01a\x0croot-servers\x03net\x00";
    assert!(q.windows(name.len()).any(|w| w == name));
    assert_eq!(&q[q.len() - 4..], &[0, 1, 0, 1]);
    let mut reply = vec![0x12, 0x34, 0x81, 0x80, 0, 1, 0, 1, 0, 0, 0, 0];
    reply.extend_from_slice(&q[12..]);
    assert!(probe_reply(&reply, &probe_query(0x1234)));
    let mut refused = reply.clone();
    refused[3] = 0x85;
    assert!(
        probe_reply(&refused, &probe_query(0x1234)),
        "a REFUSED reply still answers"
    );
    assert!(!probe_reply(&reply, &probe_query(0x1235)));
    assert!(!probe_reply(&q, &probe_query(0x1234)), "the query itself");
    assert!(!probe_reply(&[0x12, 0x34, 0x81], &probe_query(0x1234)));
    assert!(!probe_reply(&[], &probe_query(0x1234)));
    let servers = |v: &[&str]| -> Vec<String> { v.iter().map(|s| (*s).to_owned()).collect() };
    assert_eq!(
        [
            probe_server(Some(&[]), 0),
            probe_server(None, 1),
            probe_server(Some(&[]), 2)
        ],
        ["1.1.1.1", "9.9.9.9", "1.1.1.1"]
    );
    let two = servers(&["10.64.0.1", "10.64.0.2"]);
    assert_eq!(
        [
            probe_server(Some(&two), 0),
            probe_server(Some(&two), 1),
            probe_server(Some(&two[..1]), 7)
        ],
        ["10.64.0.1", "10.64.0.2", "10.64.0.1"]
    );
}

#[test]
fn the_pages_readers() {
    assert!(is_key("MBJ38+ZvIO1PpRML4f7jvfyxhGsxuetUUaJw6no6bEI="));
    assert!(
        !is_key("MBJ38+ZvIO1PpRML4f7jvfyxhGsxuetUUaJw6no6bEB="),
        "its last character"
    );
    assert!(!is_key("MBJ38+ZvIO1PpRML4f7jvfyxhGsxuetUUaJw6no6bEI=\n"));
    assert!(!is_key(&format!("{}A=", "!".repeat(42))));
    assert!(!is_key(""));

    let dump = "wg_in\tPRIV\tPUBIN\t51821\t0x2000\n\
                wg_in\tPEER1\tPSK\t192.0.2.1:51820\t10.0.0.2/32,fd00::2/128\t1764000000\t100\t200\t25\n\
                wg_in\tPEER2\t(none)\t(none)\t(none)\t0\t0\t0\toff\n\
                wg_x\tPEER3\t(none)\t(none)\t(none)\t0\t0\t0\toff\n\
                wg_out\tPRIV\tPUBOUT\t0\toff\n\n";
    assert_eq!(
        Value::Array(interfaces(dump)),
        json!([
            { "name": "wg_in", "public_key": "PUBIN", "listen_port": 51821, "fwmark": "0x2000", "peers": [
                { "public_key": "PEER1", "endpoint": "192.0.2.1:51820", "allowed_ips": ["10.0.0.2/32", "fd00::2/128"],
                  "latest_handshake": 1_764_000_000, "rx_bytes": 100, "tx_bytes": 200, "keepalive": 25 },
                { "public_key": "PEER2", "endpoint": null, "allowed_ips": [], "latest_handshake": 0,
                  "rx_bytes": 0, "tx_bytes": 0, "keepalive": null } ] },
            { "name": "wg_out", "public_key": "PUBOUT", "listen_port": null, "fwmark": null, "peers": [] }
        ])
    );

    let udp = "  sl  local_address rem_address   st\n\
               0: 00000000:0035 00000000:0000 07\n\
               1: 0100007F:0035 00000000:0000 07\n\
               2: 00000000:CA6D 00000000:0000 07\n";
    let udp6 = "  sl  local_address\n 3: 00000000000000000000000000000000:0043 x\n 4: junk\n";
    assert_eq!(udp_ports(&[udp, udp6]), vec![53, 67, 51821]);
    // TCP: only what listens (0A); a connection to the web interface (01) isn't a port in use
    let tcp = "  sl  local_address rem_address   st tx_queue\n\
               0: 00000000:0016 00000000:0000 0A 00000000:00000000\n\
               1: 0101A8C0:0050 0201A8C0:D431 01 00000000:00000000\n\
               2: 0101A8C0:D432 5DB8D822:01BB 01 00000000:00000000\n";
    let tcp6 = "  sl  local_address\n\
                3: 00000000000000000000000000000000:08AE 00000000000000000000000000000000:0000 0A\n 4: junk\n";
    assert_eq!(tcp_ports(&[tcp, tcp6]), vec![22, 2222]);

    assert_eq!(tunnel_state(None), Value::Null);
    assert_eq!(tunnel_state(Some("{\"up\":fal")), Value::Null);
    assert_eq!(tunnel_state(Some("{\"up\":\"false\"}")), Value::Null);
    assert_eq!(
        tunnel_state(Some(
            r#"{"up":false,"since":5,"reason":"no-answer","dns_ok":null}"#
        )),
        json!({ "up": false, "since": 5, "reason": "no-answer", "dns_ok": null })
    );
    assert_eq!(
        tunnel_state(Some(
            r#"{"up":true,"since":"12","reason":"other","dns_ok":1}"#
        )),
        json!({ "up": true, "since": 12, "reason": null, "dns_ok": null })
    );
    assert_eq!(
        tunnel_state(Some("{'up':false, /* x */ 'since':1.5,}")),
        json!({ "up": false, "since": 1.5, "reason": null, "dns_ok": null })
    );
}

#[test]
fn resuming_from_a_state_file() {
    let now = T;
    assert_eq!(resumed(&Value::Null, false, now), None);
    assert_eq!(resumed(&json!({ "up": true }), false, now), None);
    let (st, dns) = resumed(
        &json!({ "up": false, "since": 5, "reason": "interface", "dns_ok": true }),
        false,
        now,
    )
    .unwrap();
    assert_eq!(
        (st.up, st.since, st.reason, dns),
        (false, json!(5), json!("interface"), Some(true))
    );
    // the table there, no file: down since now
    let (st, dns) = resumed(&Value::Null, true, now).unwrap();
    assert_eq!(
        (st.since, st.reason, dns),
        (json!(now), json!("no-answer"), None)
    );
    // up as 0 is down, since as text
    let (st, _) = resumed(
        &json!({ "up": 0, "since": "12", "reason": [1] }),
        false,
        now,
    )
    .unwrap();
    assert_eq!((&st.since, &st.reason), (&json!(12), &json!([1])));
    assert_eq!(
        state_text(&st, Some(false)),
        r#"{ "up": false, "since": 12, "reason": [ 1 ], "dns_ok": false }"#
    );
    assert_eq!(seconds_since(100, &json!(40)), "60");
    assert_eq!(seconds_since(100, &json!(39.5)), "60.5");
    assert!(
        loose_false(Some(&json!("")))
            && loose_false(Some(&json!("0")))
            && !loose_false(Some(&Value::Null))
    );
    assert!(
        loose_true(Some(&json!(1)))
            && loose_true(Some(&json!("1")))
            && !loose_true(Some(&json!("true")))
    );
}

#[test]
fn openvpn_samples_and_judging() {
    // the device's counters, netifd's flag; no device is down
    let x = sample_dev(Some((5000, 20000)), true, T);
    assert_eq!(
        (x.up_if, x.handshakes, x.rx, x.tx, x.hs, x.keepalive),
        (true, false, 5000, 20000, 0, None)
    );
    assert!(!sample_dev(Some((1, 2)), false, T).up_if);
    let gone = sample_dev(None, true, T);
    assert_eq!((gone.up_if, gone.rx, gone.tx), (false, 0, 0));
    let o = |at: i64, rx: i64, tx: i64| sample_dev(Some((rx, tx)), true, at);
    // no handshakes to wait for: an idle tunnel long after it came up is fine
    let mut h = vec![
        o(T, 0, 0),
        o(T + 10, 0, 0),
        o(T + 20, 0, 0),
        o(T + 40, 0, 0),
    ];
    assert_eq!(judge(&mut h, T + 40), None);
    // ... but data out with nothing back is suspect, as WireGuard's
    let mut h = vec![o(T, 5000, 20000), o(T + 16, 5000, 30000)];
    assert_eq!(judge(&mut h, T + 16), Some("no-answer"));
    let mut h = vec![
        o(T, 5000, 20000),
        o(T + 10, 5600, 30000),
        o(T + 20, 5600, 30000),
    ];
    assert_eq!(judge(&mut h, T + 20), None);
    // the device gone is the interface
    let mut h = vec![o(T, 5000, 20000), sample_dev(None, true, T + 10)];
    assert_eq!(judge(&mut h, T + 10), Some("interface"));
    // a probe's window: rx grew
    assert!(answered(
        Some(&o(T, 5000, 20000)),
        Some(&o(T + 2, 5092, 20148)),
        false
    ));
    assert!(!answered(
        Some(&o(T, 5000, 20000)),
        Some(&o(T + 2, 5000, 20148)),
        false
    ));
}

#[test]
fn a_second_tunnels_down_table() {
    let two = Tunnel {
        name: "ovpn_out2".into(),
        kind: Kind::OpenVpn,
        slot: 3,
    };
    let on = down_ruleset(&two, true, &names(&["br-lan"]), 0);
    assert!(on.starts_with(
        "table inet milkflint_vpn_down_ovpn_out2\ndelete table inet milkflint_vpn_down_ovpn_out2\ntable inet milkflint_vpn_down_ovpn_out2 {\n"
    ));
    assert!(line_with(&on, "redirect").contains(
        "iifname @ifaces meta mark & 0xf0000000 == 0x30000000 meta l4proto { tcp, udp } th dport 53 counter redirect to :5457 "
    ));
    assert!(line_with(&on, "ct original proto-dst 53").contains("th dport != 5457 "));
    assert!(!on.contains("0x10000000") && !on.contains("5455"));
    let off = down_ruleset(&two, false, &names(&["br-lan"]), 0);
    assert!(off.contains(
        "iifname @ifaces meta mark & 0xf0000000 == 0x30000000 meta mark set meta mark & 0x0fffffff"
    ));
}

proptest! {
    #[test]
    fn readers_never_panic(text in ".{0,400}", tabs in proptest::collection::vec("[^\n]{0,20}", 0..12)) {
        let line = tabs.join("\t");
        let dump = format!("{text}\n{line}\nwg_out\t{line}");
        let _ = sample("wg_out", Some(&dump), true, T);
        let _ = interfaces(&dump);
        let _ = udp_ports(&[&text, &line]);
        let _ = tunnel_state(Some(&text));
        let mut h = vec![sample("wg_out", Some(&dump), true, T), sample("wg_out", Some(&line), false, T + 10)];
        let _ = judge(&mut h, T + 20);
        let _ = probe_reply(text.as_bytes(), &probe_query(7));
    }
}

#[test]
fn values_the_page_has_no_use_for() {
    // the watcher's file holding something else, and one without a time
    assert_eq!(tunnel_state(Some("[ true ]")), Value::Null);
    assert_eq!(tunnel_state(Some(r#"{ "up": true }"#))["since"], 0);
    // netifd's flag as a number or text
    for (v, up) in [
        (json!(true), true),
        (json!(1), true),
        (json!("1.0"), true),
        (json!(1.5), false),
        (json!("yes"), false),
        (json!([1]), false),
    ] {
        assert_eq!(loose_true(Some(&v)), up, "{v}");
    }
    assert!(!loose_true(None));
}

#[test]
fn a_check_without_a_probe_changes_nothing_while_down() {
    let down = State {
        up: false,
        oks: 2,
        reason: json!("no-answer"),
        ..start(T)
    };
    let ev = Event {
        suspect: None,
        probed: false,
        answered: false,
        now: T + 10,
    };
    assert_eq!(step(&down, &ev), down);
    // nor what failed so far, for one that's up and suspected
    let up = State {
        fails: 2,
        ..start(T)
    };
    let suspected = Event {
        suspect: Some("no-answer"),
        ..ev
    };
    assert_eq!(step(&up, &suspected), up);
    assert_eq!(judge(&mut Vec::new(), T), None);
}
