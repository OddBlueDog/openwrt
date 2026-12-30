//! The handler: who is who worked out (the kernel's addresses, the zones,
//! `network.interface dump`), the table read, the rows picked.

use std::collections::HashSet;
use std::io::{BufRead as _, BufReader};
use std::sync::Arc;

use milkflint_core::{inet, uc, uc_sort};
use milkflint_sys::uci::Uci;
use milkflint_sys::{Root, netlink};
use milkflint_ubus::{ArgType, Call, HandlerError, Object, Policy};
use serde::Deserialize;
use serde_json::{Value, json};

use super::model::{self, Owner, Reader, Where};

/// `{ family: 'ipv4', addrs: [ 'router' ], rows: 0, search: [ … ] }`.
pub const LIST: &Policy = &[
    ("family", ArgType::String),
    ("addrs", ArgType::Array),
    ("rows", ArgType::Int32),
    ("search", ArgType::Array),
];

/// `list`'s arguments.
#[derive(Debug, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ListArgs {
    /// `ipv4` or `ipv6` (anything else: both).
    pub family: Option<String>,
    /// Owners whose rows to keep: `router` or addresses.
    pub addrs: Option<Value>,
    /// Rows to return, 0 to 500 (default 200).
    pub rows: Option<i64>,
    /// The search box's words.
    pub search: Option<Value>,
}

/// utime + stime of this process in milliseconds (`/proc/self/stat`
/// fields 14 and 15, 10 ms ticks).
fn cpu_ms(root: &Root) -> i64 {
    let s = root
        .read("/proc/self/stat")
        .ok()
        .flatten()
        .unwrap_or_default();
    // the name (field 2) may hold spaces: count from the last ')'
    let from = s.rfind(')').map_or(1, |i| i.saturating_add(2));
    let rest = s.as_bytes().get(from..).unwrap_or_default();
    let rest = String::from_utf8_lossy(rest);
    let f: Vec<&str> = rest.split(' ').collect();
    let tick = |i: usize| {
        f.get(i)
            .map_or(uc::Num::Int(0), |t| uc::to_number(t))
            .as_i64()
            .unwrap_or(0)
    };
    tick(11).saturating_add(tick(12)).saturating_mul(10)
}

/// The router's addresses (the kernel's, `fe80::` ones too), canonical:
/// the local end of a point-to-point link, else the address.
fn router_addresses() -> HashSet<String> {
    [netlink::AF_INET, netlink::AF_INET6]
        .into_iter()
        .flat_map(|family| netlink::addresses(family).unwrap_or_default())
        .filter_map(|a| inet::Ip::from_bytes(&a.local.or(a.address)?))
        .map(|ip| inet::ntop(&ip))
        .collect()
}

/// The prefixes of the networks whose zone doesn't masquerade, and
/// `fe80::/10`.
async fn inside_prefixes(call: &Call, uci: &Uci) -> Vec<model::Prefix> {
    let nets: HashSet<String> =
        milkflint_sys::zones::inside_networks(uci.load("firewall").ok().flatten().as_ref())
            .into_iter()
            .collect();
    let (masters, relay) = model::relay_masters(uci.load("dhcp").ok().flatten().as_ref());
    let dump: Option<Value> = call
        .bus()
        .call("network.interface", "dump", &json!({}))
        .await
        .ok();
    model::inside_prefixes(&nets, &masters, relay, dump.as_ref())
}

/// `/proc/net/nf_conntrack`, a line at a time, up to the reader's stop.
fn read_table(root: &Root, place: &Where, build: bool) -> model::Parsed {
    let mut reader = Reader::new(place, build);
    if let Ok(file) = std::fs::File::open(root.path("/proc/net/nf_conntrack")) {
        let mut lines = BufReader::with_capacity(64 * 1024, file);
        let mut buf = Vec::with_capacity(512);
        loop {
            buf.clear();
            match lines.read_until(b'\n', &mut buf) {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
            let line = buf.strip_suffix(b"\n").unwrap_or(&buf);
            if !reader.line(&String::from_utf8_lossy(line)) {
                break;
            }
        }
    }
    reader.finish()
}

/// What was asked, checked.
struct Ask {
    family: Option<String>,
    keep: Option<HashSet<String>>,
    terms: Option<Vec<model::Term>>,
    rows: usize,
}

impl Ask {
    fn from(args: ListArgs) -> Self {
        Self {
            family: args.family.filter(|f| f == "ipv4" || f == "ipv6"),
            keep: model::wanted(args.addrs.as_ref()),
            terms: model::search_terms(args.search.as_ref()),
            rows: model::clamp_rows(args.rows),
        }
    }

    /// Entries are only built when rows are wanted, or a family or search
    /// is counted: the owners' sums alone give an addrs-only count.
    const fn needs_entries(&self) -> bool {
        self.rows > 0 || self.family.is_some() || self.terms.is_some()
    }

    fn keeps(&self, e: &model::Entry) -> bool {
        self.family.as_deref().is_none_or(|f| e.l3 == f)
            && self.keep.as_ref().is_none_or(|k| k.contains(&e.owner))
            && self.terms.as_deref().is_none_or(|t| model::found(e, t))
    }
}

/// The reply, its `cost_ms` still 0.
fn answer(root: &Root, place: &Where, ask: &Ask) -> Value {
    let want = ask.needs_entries();
    let r = read_table(root, place, want);
    let mut devices: Vec<Owner> = r.owners;
    uc_sort::sort_by(&mut devices, |a, b| b.bytes.cmp(&a.bytes));
    let (rows, matched): (Vec<&model::Entry>, usize) = if want {
        model::pick(&r.entries, |e| ask.keeps(e), ask.rows)
    } else {
        let n: i64 = devices
            .iter()
            .filter(|d| ask.keep.as_ref().is_none_or(|k| k.contains(&d.addr)))
            .map(|d| d.n)
            .sum();
        (Vec::new(), usize::try_from(n).unwrap_or(0))
    };
    let number = |path: &str| uc::num(root.read(path).ok().flatten().as_deref());
    json!({
        "total": r.total,
        "count": number("/proc/sys/net/netfilter/nf_conntrack_count"),
        "max": number("/proc/sys/net/netfilter/nf_conntrack_max"),
        "offloaded": r.offloaded,
        "partial": r.partial,
        "cost_ms": 0,
        "family": { "ipv4": r.total.saturating_sub(r.ipv6), "ipv6": r.ipv6 },
        "proto": {
            "tcp": r.tcp,
            "udp": r.udp,
            "other": r.total.saturating_sub(r.tcp).saturating_sub(r.udp),
        },
        "devices": devices,
        "rows": rows,
        "cut": matched.saturating_sub(rows.len()),
    })
}

async fn list(call: Call, root: Arc<Root>, args: ListArgs) -> Result<Value, HandlerError> {
    let t0 = cpu_ms(&root);
    let ask = Ask::from(args);
    let uci = Uci::new((*root).clone());
    let inside = inside_prefixes(&call, &uci).await;
    let reading = Arc::clone(&root);
    // the table can be megabytes: read it off the runtime's threads
    let mut reply = tokio::task::spawn_blocking(move || {
        let place = Where {
            router: router_addresses(),
            inside,
        };
        answer(&reading, &place, &ask)
    })
    .await
    .map_err(|e| HandlerError::unknown(format!("reading the table: {e}")))?;
    let cost = Value::from(cpu_ms(&root).saturating_sub(t0));
    drop(
        reply
            .as_object_mut()
            .map(|o| o.insert("cost_ms".to_owned(), cost)),
    );
    Ok(reply)
}

/// `milkflint.connections`.
pub fn objects(root: Root) -> Vec<Object> {
    let root = Arc::new(root);
    vec![Object::new("milkflint.connections").method(
        "list",
        LIST,
        move |call: Call, a: ListArgs| list(call, Arc::clone(&root), a),
    )]
}

#[cfg(test)]
#[allow(
    clippy::panic_in_result_fn,
    clippy::let_underscore_must_use,
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    reason = "tests"
)]
mod tests {
    use super::*;

    fn root_with(table: &str) -> (tempfile::TempDir, Root) {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        for (path, text) in [
            ("/proc/net/nf_conntrack", table),
            ("/proc/sys/net/netfilter/nf_conntrack_count", "12\n"),
            ("/proc/sys/net/netfilter/nf_conntrack_max", "65536\n"),
            (
                "/proc/self/stat",
                "1 (milk flint) S 1 1 1 0 -1 0 0 0 0 0 7 3 0 0",
            ),
        ] {
            let p = root.path(path);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
        (dir, root)
    }

    fn place() -> Where {
        Where {
            router: std::iter::once("198.51.100.2".to_owned()).collect(),
            inside: ["192.168.1.0/24", "fe80::/10"]
                .into_iter()
                .filter_map(model::Prefix::parse)
                .collect(),
        }
    }

    const FIXTURE: &str = include_str!("testdata/conntrack-fixture.txt");

    #[test]
    fn cpu_time() {
        let (_dir, root) = root_with("");
        assert_eq!(cpu_ms(&root), 100);
        assert_eq!(cpu_ms(&Root::at("/nonexistent")), 0);
    }

    #[test]
    fn the_summary_and_rows() {
        let (_dir, root) = root_with(FIXTURE);
        let ask = Ask::from(ListArgs::default());
        let v = answer(&root, &place(), &ask);
        assert_eq!(v["total"], 12);
        assert_eq!(
            (v["count"].clone(), v["max"].clone()),
            (json!(12), json!(65536))
        );
        assert_eq!(v["rows"].as_array().unwrap().len(), 11);
        assert_eq!(v["cut"], 0);
        assert_eq!(v["devices"][0]["addr"], "192.168.1.37");
        let keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            [
                "total",
                "count",
                "max",
                "offloaded",
                "partial",
                "cost_ms",
                "family",
                "proto",
                "devices",
                "rows",
                "cut"
            ]
        );
        let row_keys: Vec<&str> = v["rows"][0]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(
            row_keys,
            [
                "l3",
                "l4",
                "state",
                "owner",
                "remote",
                "rport",
                "lport",
                "out_bytes",
                "in_bytes",
                "offloaded",
                "inbound"
            ]
        );
        let dev_keys: Vec<&str> = v["devices"][0]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(dev_keys, ["addr", "n", "bytes", "out", "in"]);
    }

    #[test]
    fn rows_zero_counts_from_the_owners() {
        let (_dir, root) = root_with(FIXTURE);
        let args = ListArgs {
            rows: Some(0),
            addrs: Some(json!(["router"])),
            ..ListArgs::default()
        };
        let v = answer(&root, &place(), &Ask::from(args));
        assert_eq!(v["rows"], json!([]));
        let router = v["devices"]
            .as_array()
            .unwrap()
            .iter()
            .find(|d| d["addr"] == "router")
            .unwrap();
        assert_eq!(v["cut"], router["n"]);
    }

    #[test]
    fn filters() {
        let (_dir, root) = root_with(FIXTURE);
        let v6 = ListArgs {
            family: Some("ipv6".to_owned()),
            ..ListArgs::default()
        };
        let v = answer(&root, &place(), &Ask::from(v6));
        assert!(
            v["rows"]
                .as_array()
                .unwrap()
                .iter()
                .all(|r| r["l3"] == "ipv6")
        );
        assert_eq!(v["family"], json!({"ipv4": 10, "ipv6": 2}));
        let odd = ListArgs {
            family: Some("nope".to_owned()),
            ..ListArgs::default()
        };
        let v = answer(&root, &place(), &Ask::from(odd));
        assert_eq!(v["rows"].as_array().unwrap().len(), 11);
        let search = ListArgs {
            rows: Some(500),
            search: Some(json!([{"text": "udp"}, {"text": "52009"}])),
            ..ListArgs::default()
        };
        let v = answer(&root, &place(), &Ask::from(search));
        assert_eq!(v["rows"].as_array().unwrap().len(), 1);
        assert_eq!(v["rows"][0]["rport"], 443);
    }

    #[tokio::test]
    async fn the_page_gets_the_table_with_who_is_who() {
        let table = FIXTURE.replace("198.51.100.2", "127.0.0.1");
        let (_dir, root) = root_with(&table);
        for (config, text) in [
            (
                "firewall",
                "config zone\n\toption name 'lan'\n\tlist network 'lan'\n\
                 config zone\n\toption name 'wan'\n\toption masq '1'\n\tlist network 'wan'\n",
            ),
            ("dhcp", "config dhcp 'lan'\n\toption interface 'lan'\n"),
        ] {
            crate::tests::write(&root, &format!("/etc/config/{config}"), text);
        }
        let dump = json!({ "interface": [
            { "interface": "lan", "ipv4-address": [ { "address": "192.168.1.1", "mask": 24 } ] },
            { "interface": "wan", "ipv4-address": [ { "address": "198.51.100.7", "mask": 24 } ] },
        ] });
        let netifd = crate::tests::says(
            Object::new("network.interface"),
            "dump",
            milkflint_ubus::NO_ARGS,
            dump,
        );
        let mut all = objects(root);
        all.push(netifd);
        let served = milkflint_ubus::testing::Served::new(all).await.unwrap();
        let reply = served
            .call(
                "milkflint.connections",
                "list",
                json!({ "addrs": [ "192.168.1.37" ] }),
            )
            .await
            .unwrap();
        assert_eq!(reply["total"], 12);
        let rows = reply["rows"].as_array().unwrap();
        assert!(
            rows.iter().all(|r| r["owner"] == "192.168.1.37"),
            "{rows:?}"
        );
        assert_eq!(rows.len(), 6);
        assert_eq!(reply["cost_ms"], 0, "its stat file stands still");
    }

    #[test]
    fn a_table_past_the_limit_is_read_in_part() {
        let line = FIXTURE.lines().next().unwrap();
        let (_dir, root) = root_with(&format!("{line}\n").repeat(model::MAX_LINES + 5));
        let v = answer(&root, &place(), &Ask::from(ListArgs::default()));
        assert_eq!(
            (&v["partial"], &v["total"]),
            (&json!(true), &json!(model::MAX_LINES))
        );
    }

    #[test]
    fn no_table() {
        let dir = tempfile::tempdir().unwrap();
        let v = answer(
            &Root::at(dir.path()),
            &place(),
            &Ask::from(ListArgs::default()),
        );
        assert_eq!(
            (v["total"].clone(), v["count"].clone(), v["max"].clone()),
            (json!(0), json!(0), json!(0))
        );
    }
}
