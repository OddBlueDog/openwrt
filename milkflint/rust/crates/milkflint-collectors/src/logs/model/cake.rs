//! CAKE and the other queues, for the debug log: `tc -s -j`'s counters read,
//! compared between two reads and written as the ucode keeper wrote them.

use std::collections::{HashMap, HashSet};

use milkflint_core::names::speed_limit_mac;
use milkflint_core::uc::{self, truthy};
use milkflint_core::uc_sort::sort_by;
use serde_json::Value;

use super::fmt::{add, bits, int, kb, ms_of_us, num, number, s_arg, trim};

/// A CAKE qdisc's counters.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct CakeQ {
    bytes: f64,
    pkts: f64,
    drops: f64,
    backlog: f64,
    qlen: f64,
    mem: f64,
    limit: f64,
    av: f64,
    pk: f64,
    marks: f64,
}

/// Interfaces with CAKE, plus detailed counters and root qdiscs for the
/// WAN port and its ifb.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Cake {
    interfaces: Vec<String>,
    limited_devices: usize,
    q: Vec<(String, CakeQ)>,
    root: HashMap<String, String>,
    /// When it was read (monotonic s).
    t: f64,
}

impl Cake {
    fn status(&self) -> String {
        let n = self.limited_devices;
        let limits = || format!("{n} device speed limit{}", if n == 1 { "" } else { "s" });
        match (self.interfaces.is_empty(), n) {
            (true, 0) => "inactive on all interfaces".to_owned(),
            (true, _) => format!("enabled only for {}", limits()),
            (false, 0) => format!("enabled on {}", self.interfaces.join(", ")),
            (false, _) => format!("enabled on {}; {}", self.interfaces.join(", "), limits()),
        }
    }

    /// When it was read (monotonic s).
    pub const fn t(&self) -> f64 {
        self.t
    }

    /// Says when it was read.
    pub const fn set_t(&mut self, t: f64) {
        self.t = t;
    }

    /// What `dev`'s root qdisc is (`cake 8001:`).
    pub fn root(&self, dev: &str) -> Option<&str> {
        self.root.get(dev).map(String::as_str)
    }
}

/// ucode's `max(a, b)`: `b` only when it is bigger.
fn umax(a: f64, b: f64) -> f64 {
    if b > a { b } else { a }
}

/// A `tc -s -j qdisc show` section's list (`json(trim(x) || '[]')`), empty
/// when it isn't JSON or isn't a list.
pub fn qdiscs(section: Option<&[u8]>) -> Vec<Value> {
    let t = trim(section.unwrap_or_default());
    let t = if t.is_empty() { &b"[]"[..] } else { t };
    match serde_json::from_slice(t) {
        Ok(Value::Array(list)) => list,
        _ => Vec::new(),
    }
}

/// Read the same router-wide queue list as Smart Queue. A failed or
/// incomplete read cannot tell us that CAKE is off.
pub fn cake_now(tc: &[u8], devs: [&str; 2]) -> Option<Cake> {
    let rows = serde_json::from_slice::<Vec<Value>>(tc).ok()?;
    let mut out = Cake::default();
    let mut limited = HashSet::new();
    for q in &rows {
        let dev = q.get("dev")?.as_str()?.trim();
        let kind = q.get("kind")?.as_str()?;
        if dev.is_empty() || kind.is_empty() {
            return None;
        }
        if matches!(kind, "cake" | "cake_mq") {
            // Both directions embed the same client's MAC. Count the device
            // once and keep that identifier out of the periodic log.
            if let Some(mac) = speed_limit_mac(dev) {
                let _ = limited.insert(mac);
                continue;
            }
            if !out.interfaces.iter().any(|d| d == dev) {
                out.interfaces.push(dev.to_owned());
            }
        }
        // Guest networks and per-device limits can add many queues.
        // Only the WAN pair needs per-queue deltas in the debug log.
        if !devs.contains(&dev) {
            continue;
        }
        if truthy(q.get("root")) {
            drop(out.root.insert(
                dev.to_owned(),
                format!(
                    "{} {}",
                    uc::template(q.get("kind")),
                    uc::template(q.get("handle"))
                ),
            ));
        }
        if kind != "cake" {
            continue;
        }
        let (mut av, mut pk, mut marks) = (0.0, 0.0, 0.0);
        if let Some(tins) = q.get("tins").and_then(Value::as_array) {
            for t in tins {
                av = umax(av, number(t.get("avg_delay_us")));
                pk = umax(pk, number(t.get("peak_delay_us")));
                marks += number(t.get("ecn_mark"));
            }
        }
        let at = if truthy(q.get("root")) {
            "handle"
        } else {
            "parent"
        };
        let key = format!("{dev} {}", uc::template(q.get(at)));
        let n = |k: &str| number(q.get(k));
        let cq = CakeQ {
            bytes: n("bytes"),
            pkts: n("packets"),
            drops: n("drops"),
            backlog: n("backlog"),
            qlen: n("qlen"),
            mem: n("memory_used"),
            limit: n("memory_limit"),
            av,
            pk,
            marks,
        };
        out.q.push((key, cq));
    }
    out.limited_devices = limited.len();
    Some(out)
}

/// A number as ucode's template strings write it.
pub fn num_text(x: f64) -> String {
    if x.fract() == 0.0 && x.abs() < 9.0e15 {
        format!("{}", int(x))
    } else if x.is_nan() {
        "NaN".to_owned()
    } else {
        milkflint_core::ucjson::g14(x)
    }
}

/// The CAKE qdiscs that moved: rate, drops, backlog, memory and delays.
pub fn cake_text(a: Option<&Cake>, b: &Cake, secs: f64) -> String {
    let status = b.status();
    let mut keys: Vec<&(String, CakeQ)> = b.q.iter().collect();
    sort_by(&mut keys, |x, y| x.0.cmp(&y.0));
    let mut parts = Vec::new();
    for (k, q) in keys {
        let prev = a.and_then(|a| a.q.iter().find(|(pk, _)| pk == k).map(|(_, v)| v));
        // A replacement can reuse a handle, including across a failed read.
        let p = prev.filter(|p| q.bytes >= p.bytes && q.pkts >= p.pkts && q.drops >= p.drops);
        let reset = prev.is_some() && p.is_none();
        let before = p.copied().unwrap_or_default();
        #[allow(clippy::float_cmp, reason = "ucode's ==: exact, on counters")]
        let still = q.bytes == before.bytes
            && q.pkts == before.pkts
            && q.drops == before.drops
            && q.marks == before.marks
            && q.backlog == 0.0
            && q.qlen == 0.0;
        if still && !reset {
            continue;
        }
        let mut t = k.clone();
        match p {
            Some(p) => add(
                &mut t,
                format_args!(
                    " {} {} pkt/s, drops +{}",
                    bits((q.bytes - p.bytes) * 8.0 / secs),
                    num((q.pkts - p.pkts) / secs),
                    int(q.drops - p.drops)
                ),
            ),
            None if reset => t.push_str(" (counters reset)"),
            None => t.push_str(" (first sample)"),
        }
        if let Some(p) = p.filter(|p| q.marks > p.marks) {
            add(&mut t, format_args!(", marks +{}", int(q.marks - p.marks)));
        }
        add(
            &mut t,
            format_args!(
                ", backlog {} {}p, mem {} of {}, delay av {} pk {}",
                kb(q.backlog),
                num_text(q.qlen),
                kb(q.mem),
                kb(q.limit),
                ms_of_us(q.av),
                ms_of_us(q.pk)
            ),
        );
        parts.push(t);
    }
    if !parts.is_empty() {
        format!("{status}; {}", parts.join("; "))
    } else if !b.q.is_empty() {
        format!("{status}; WAN queues idle")
    } else {
        status
    }
}

/// A qdisc's line in a snapshot, or `None` for an empty CAKE queue below
/// the root (counted instead).
pub fn tc_line(dev: &str, q: &Value) -> Option<String> {
    let field_of = |k: &str| q.get(k);
    let g = field_of;
    if !truthy(g("root"))
        && g("kind").and_then(Value::as_str) == Some("cake")
        && !truthy(g("packets"))
        && !truthy(g("backlog"))
    {
        return None;
    }
    let val = |k: &str| number(g(k));
    let parent = if truthy(g("parent")) {
        format!("parent {}", uc::template(g("parent")))
    } else {
        "root".to_owned()
    };
    let mut line = format!(
        "tc {dev} {} {} {parent}, sent {} {} pkts, dropped {}, overlimits {}, requeues {}, backlog {} {}p",
        s_arg(g("kind")),
        s_arg(g("handle")),
        kb(val("bytes")),
        int(val("packets")),
        int(val("drops")),
        int(val("overlimits")),
        int(val("requeues")),
        kb(val("backlog")),
        int(val("qlen"))
    );
    if g("memory_used").is_some_and(|v| !v.is_null()) {
        add(
            &mut line,
            format_args!(
                ", memory {} of {}",
                kb(val("memory_used")),
                kb(val("memory_limit"))
            ),
        );
    }
    if truthy(g("capacity_estimate")) {
        add(
            &mut line,
            format_args!(", capacity {}", bits(val("capacity_estimate") * 8.0)),
        );
    }
    if let Some(tins) = g("tins").and_then(Value::as_array) {
        for (i, tin) in tins.iter().enumerate() {
            let tv = |k: &str| number(tin.get(k));
            add(
                &mut line,
                format_args!(
                    "; tin {i}: delay pk {} av {} sp {}, drops {}, marks {}, flows sparse {} bulk {} unresponsive {}",
                    ms_of_us(tv("peak_delay_us")),
                    ms_of_us(tv("avg_delay_us")),
                    ms_of_us(tv("base_delay_us")),
                    int(tv("drops")),
                    int(tv("ecn_mark")),
                    int(tv("sparse_flows")),
                    int(tv("bulk_flows")),
                    int(tv("unresponsive_flows"))
                ),
            );
        }
    }
    Some(line)
}

#[cfg(test)]
#[allow(
    clippy::panic_in_result_fn,
    clippy::let_underscore_must_use,
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    clippy::indexing_slicing,
    reason = "tests"
)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use serde_json::json;

    #[test]
    fn device_limits_count_once_without_logging_mac_addresses() {
        let wan = ["eth1", "ifb4eth1"];
        let mut rows = vec![
            json!({"dev":"sld020000000001","kind":"cake","root":true}),
            json!({"dev":"slu020000000001","kind":"cake","root":true}),
        ];
        let line = |rows: &[Value]| {
            let c = cake_now(&serde_json::to_vec(rows).unwrap(), wan).unwrap();
            cake_text(None, &c, 10.0)
        };
        assert_eq!(line(&rows), "enabled only for 1 device speed limit");
        rows.push(json!({"dev":"sld020000000002","kind":"cake","root":true}));
        rows.push(json!({"dev":"pppoe-wan","kind":"cake","root":true}));
        assert_eq!(line(&rows), "enabled on pppoe-wan; 2 device speed limits");
    }

    #[test]
    fn new_and_reset_queues_keep_backlogs_and_never_subtract_old_counters() {
        let sample = |bytes: u64, drops: u64, backlog: u64| {
            let rows = json!([
                {"dev":"eth1","kind":"cake","root":true,"handle":"1:","bytes":0},
                {"dev":"ifb4eth1","kind":"cake_mq","root":true,"handle":"2:"},
                {"dev":"ifb4eth1","kind":"cake","parent":"2:1","handle":"0:",
                 "bytes":bytes,"drops":drops,"backlog":backlog}
            ]);
            cake_now(&serde_json::to_vec(&rows).unwrap(), ["eth1", "ifb4eth1"]).unwrap()
        };
        let queued = sample(0, 0, 512);
        assert!(
            cake_text(None, &queued, 10.0).starts_with(
                "enabled on eth1, ifb4eth1; ifb4eth1 2:1 (first sample), backlog 512 B"
            )
        );
        let busy = sample(10000, 5, 0);
        let reset = sample(0, 0, 0);
        let line = cake_text(Some(&busy), &reset, 10.0);
        assert!(line.contains("ifb4eth1 2:1 (counters reset)"), "{line}");
        assert!(
            !line.contains("pkt/s") && !line.contains("drops +"),
            "{line}"
        );
        assert!(cake_text(Some(&reset), &busy, 10.0).contains("8 kbit/s 0 pkt/s, drops +5"));
    }

    #[test]
    fn cake_lines() {
        let tc1 = json!([
            {"dev": "eth1", "kind": "cake", "handle": "8001:", "root": true, "bytes": 1000, "packets": 10, "drops": 0, "backlog": 0, "qlen": 0, "memory_used": 2048, "memory_limit": 4_194_304, "tins": [{"avg_delay_us": 100, "peak_delay_us": 900, "ecn_mark": 1}, {"avg_delay_us": 300, "peak_delay_us": 200, "ecn_mark": 2}]}
        ]);
        let a = cake_now(tc1.to_string().as_bytes(), ["eth1", "ifb4eth1"]).unwrap();
        assert_eq!(a.root("eth1"), Some("cake 8001:"));
        assert_eq!(
            cake_text(None, &a, 10.0),
            "enabled on eth1; eth1 8001: (first sample), backlog 0 B 0p, mem 2 KB of 4.0 MB, delay av 300 us pk 900 us"
        );
        let tc2 = json!([
            {"dev": "eth1", "kind": "cake", "handle": "8001:", "root": true, "bytes": 1_251_000, "packets": 1010, "drops": 3, "backlog": 1514, "qlen": 1, "memory_used": 2048, "memory_limit": 4_194_304, "tins": [{"avg_delay_us": 1500, "peak_delay_us": 900, "ecn_mark": 5}]}
        ]);
        let b = cake_now(tc2.to_string().as_bytes(), ["eth1", "ifb4eth1"]).unwrap();
        assert_eq!(
            cake_text(Some(&a), &b, 10.0),
            "enabled on eth1; eth1 8001: 1.0 Mbit/s 100 pkt/s, drops +3, marks +2, backlog 1 KB 1p, mem 2 KB of 4.0 MB, delay av 1.5 ms pk 900 us"
        );
        assert_eq!(
            cake_text(Some(&b), &b, 10.0),
            "enabled on eth1; eth1 8001: 0 kbit/s 0 pkt/s, drops +0, backlog 1 KB 1p, mem 2 KB of 4.0 MB, delay av 1.5 ms pk 900 us"
        );
        assert_eq!(
            cake_text(Some(&a), &a, 10.0),
            "enabled on eth1; WAN queues idle"
        );
        assert_eq!(
            tc_line("eth1", &json!({"kind": "cake", "handle": "8001:", "root": true, "bytes": 5, "packets": 1, "capacity_estimate": 125_000, "memory_used": 10, "tins": [{"drops": 2}]})).unwrap(),
            "tc eth1 cake 8001: root, sent 5 B 1 pkts, dropped 0, overlimits 0, requeues 0, backlog 0 B 0p, memory 10 B of 0 B, capacity 1.0 Mbit/s; tin 0: delay pk 0 us av 0 us sp 0 us, drops 2, marks 0, flows sparse 0 bulk 0 unresponsive 0"
        );
        assert_eq!(
            tc_line(
                "eth1",
                &json!({"kind": "cake", "handle": "0:", "parent": "1:1"})
            ),
            None
        );
        // no memory figures, no tins; a queue below the root says where
        assert_eq!(
            tc_line(
                "eth1",
                &json!({"kind": "fq_codel", "handle": "0:", "parent": "1:2"})
            )
            .unwrap(),
            "tc eth1 fq_codel 0: parent 1:2, sent 0 B 0 pkts, dropped 0, overlimits 0, requeues 0, backlog 0 B 0p"
        );
        assert_eq!(qdiscs(Some(b"not json")), Vec::<Value>::new());
        // tc's list, but not all of it: CAKE may be on
        for odd in [
            "{}",
            r#"[{"kind":"mq"}]"#,
            r#"[{"dev":" ","kind":"mq"}]"#,
            r#"[{"dev":"eth1","kind":""}]"#,
        ] {
            assert_eq!(
                cake_now(odd.as_bytes(), ["eth1", "ifb4eth1"]),
                None,
                "{odd}"
            );
        }
        assert_eq!(num_text(3.0), "3");
        assert_eq!(num_text(2.5), "2.5");
        assert_eq!(num_text(f64::NAN), "NaN");
    }

    proptest! {
        #[test]
        fn a_list_of_anything_never_panics(bytes in prop::collection::vec(any::<u8>(), 0..400)) {
            if let Some(cake) = cake_now(&bytes, ["eth1", "x"]) {
                let _ = cake_text(None, &cake, 0.0);
            }
        }
    }
}
