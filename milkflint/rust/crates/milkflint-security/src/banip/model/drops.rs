//! The drops and events the monitor keeps (tab-separated files in RAM), as
//! the page asks for them, and an address's registry record (RDAP).

use indexmap::IndexMap;
use milkflint_core::uc_sort;
use serde_json::{Map, Value, json};

use super::uc::{get, num, plus, template};

/// A drop's fields, in the file's order.
pub const FIELDS: [&str; 13] = [
    "t", "dir", "kind", "policy", "set", "in", "out", "src", "dst", "proto", "sport", "dport",
    "mac",
];

/// `drops`'s filter, each field when given.
#[derive(Debug, Clone, Default)]
pub struct Filter {
    /// `in`, `out`, `pre`.
    pub dir: Option<String>,
    /// A set's name.
    pub set: Option<String>,
    /// An address's start (source or destination).
    pub address: Option<String>,
    /// A port (source or destination).
    pub port: Option<String>,
    /// A protocol.
    pub proto: Option<String>,
}

/// Counts in the order first seen (ties in a ucode sort come out in it).
#[derive(Debug, Default)]
struct Tally(IndexMap<String, i64>);

impl Tally {
    fn add(&mut self, key: &str) {
        let n = self.0.entry(key.to_owned()).or_default();
        *n = n.saturating_add(1);
    }

    /// The `n` biggest, as the plugin's `top()` sorts them.
    fn top(&self, n: usize) -> Value {
        let mut list: Vec<(&String, &i64)> = self.0.iter().collect();
        uc_sort::sort_by(&mut list, |a, b| b.1.cmp(a.1));
        list.into_iter()
            .take(n)
            .map(|(k, c)| json!({ "key": k, "count": c }))
            .collect()
    }
}

fn truthy(s: Option<&str>) -> bool {
    s.is_some_and(|x| !x.is_empty())
}

fn matches_filter(f: &Filter, cols: &[&str]) -> bool {
    let field = |j: usize| cols.get(j).copied().unwrap_or_default();
    let r_dir = field(1);
    let r_set = field(4);
    let (r_src, r_dst) = (field(7), field(8));
    let r_proto = field(9);
    let (src_port, dst_port) = (field(10), field(11));
    if truthy(f.dir.as_deref()) && f.dir.as_deref() != Some(r_dir) {
        return false;
    }
    if truthy(f.set.as_deref()) && f.set.as_deref() != Some(r_set) {
        return false;
    }
    if truthy(f.proto.as_deref()) && f.proto.as_deref() != Some(r_proto) {
        return false;
    }
    if let Some(p) = f.port.as_deref().filter(|p| !p.is_empty())
        && dst_port != p
        && src_port != p
    {
        return false;
    }
    if let Some(a) = f.address.as_deref().filter(|a| !a.is_empty())
        && !r_src.starts_with(a)
        && !r_dst.starts_with(a)
    {
        return false;
    }
    true
}

/// The last 100 events, the newest first.
fn parse_events(events: &str) -> Vec<Value> {
    events
        .split('\n')
        .rev()
        .map(|l| l.split('\t').collect::<Vec<&str>>())
        .filter(|x| x.len() >= 3)
        .take(100)
        .map(|x| {
            let g = |j: usize| x.get(j).copied().unwrap_or_default();
            json!({
                "t": num(milkflint_core::uc::to_number(g(0))),
                "kind": g(1),
                "address": g(2),
                "set": g(3),
                "detail": g(4),
            })
        })
        .collect()
}

/// `drops`' reply (`ok` added): the newest first, filtered, paged, the top
/// sources, devices, ports, sets and directions, and the last 100 events.
pub fn drops(old: &str, now: &str, events: &str, f: &Filter, offset: usize, limit: usize) -> Value {
    let lines: Vec<&str> = old.split('\n').chain(now.split('\n')).collect();
    let mut rows: Vec<Value> = Vec::new();
    let (mut src, mut dst, mut port, mut set, mut dir) = (
        Tally::default(),
        Tally::default(),
        Tally::default(),
        Tally::default(),
        Tally::default(),
    );
    for l in lines.iter().rev() {
        let x: Vec<&str> = l.split('\t').collect();
        if x.len() < 12 || !matches_filter(f, &x) {
            continue;
        }
        let field = |j: usize| x.get(j).copied().unwrap_or_default();
        let (r_dir, r_set, r_src, r_dst, r_proto, dst_port) =
            (field(1), field(4), field(7), field(8), field(9), field(11));
        let mut r = Map::new();
        for (j, name) in FIELDS.iter().enumerate() {
            let v = field(j);
            let value = if j == 0 {
                num(milkflint_core::uc::to_number(v))
            } else {
                json!(v)
            };
            drop(r.insert((*name).to_owned(), value));
        }
        rows.push(Value::Object(r));
        let who = if r_dir == "out" { r_dst } else { r_src };
        src.add(who);
        if r_dir == "out" {
            dst.add(r_src);
        }
        // ICMP's "ports" are its type and code: by protocol only
        let pk = if r_proto.starts_with("icmp") {
            Some(r_proto.to_owned())
        } else if dst_port.is_empty() {
            None
        } else {
            Some(format!("{r_proto}/{dst_port}"))
        };
        if let Some(k) = pk {
            port.add(&k);
        }
        if !r_set.is_empty() {
            set.add(r_set);
        }
        dir.add(r_dir);
    }
    let ev = parse_events(events);
    let first = rows
        .last()
        .and_then(|r| r.get("t"))
        .cloned()
        .unwrap_or(Value::Null);
    let total = rows.len();
    let page: Vec<Value> = rows.into_iter().skip(offset).take(limit).collect();
    json!({
        "ok": true,
        "total": total,
        "offset": offset,
        "rows": page,
        "top": {
            "sources": src.top(10),
            "devices": dst.top(10),
            "ports": port.top(10),
            "sets": set.top(10),
            "directions": Map::from_iter(dir.0.into_iter().map(|(k, n)| (k, json!(n)))),
        },
        "first": first,
        "events": ev,
    })
}

/// An RDAP answer as the page shows it: `{ at, address, network, name,
/// country, org, registry, handle }`.
pub fn lookup_record(j: &Value, address: &str, at: i64) -> Value {
    let country = get(Some(j), "country");
    let mut org: Option<Value> = None;
    for e in get(Some(j), "entities")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let vc = get(Some(e), "vcardArray")
            .and_then(Value::as_array)
            .and_then(|a| a.get(1));
        for f in vc.and_then(Value::as_array).into_iter().flatten() {
            let is_fn = f.as_array().and_then(|a| a.first()).and_then(Value::as_str) == Some("fn");
            let registrant = get(Some(e), "roles")
                .and_then(Value::as_array)
                .is_some_and(|r| r.iter().any(|x| x.as_str() == Some("registrant")));
            if is_fn && !super::uc::truthy(org.as_ref()) && registrant {
                org = Some(
                    f.as_array()
                        .and_then(|a| a.get(3))
                        .cloned()
                        .unwrap_or(Value::Null),
                );
            }
        }
    }
    let c0 = get(Some(j), "cidr0_cidrs")
        .and_then(Value::as_array)
        .and_then(|a| a.first());
    let network = if super::uc::truthy(c0) {
        let prefix = get(c0, "v4prefix")
            .filter(|p| !p.is_null())
            .or_else(|| get(c0, "v6prefix"));
        json!(format!(
            "{}/{}",
            template(prefix),
            template(get(c0, "length"))
        ))
    } else if super::uc::truthy(get(Some(j), "startAddress"))
        && super::uc::truthy(get(Some(j), "endAddress"))
    {
        json!(format!(
            "{}-{}",
            template(get(Some(j), "startAddress")),
            template(get(Some(j), "endAddress"))
        ))
    } else {
        Value::Null
    };
    let country = match country {
        Some(Value::String(c)) if c.len() == 2 && c.bytes().all(|b| b.is_ascii_uppercase()) => {
            json!(c)
        }
        _ => Value::Null,
    };
    let org = match org {
        Some(Value::String(o)) => json!(milkflint_core::uc::substr(&o, 0, Some(120))),
        _ => Value::Null,
    };
    let port43 = get(Some(j), "port43")
        .filter(|v| !v.is_null())
        .map_or_else(String::new, |v| template(Some(v)));
    let registry = port43.strip_prefix("whois.").unwrap_or(&port43);
    json!({
        "at": at,
        "address": address,
        "network": network,
        "name": super::uc::field(Some(j), "name"),
        "country": country,
        "org": org,
        "registry": if registry.is_empty() { Value::Null } else { json!(registry) },
        "handle": super::uc::field(Some(j), "handle"),
    })
}

/// The lookups kept: the newest 500 (`cache[y].at - cache[x].at`).
pub fn keep_newest(cache: &Map<String, Value>) -> Map<String, Value> {
    let mut keys: Vec<&String> = cache.keys().collect();
    let at = |k: &String| plus(get(cache.get(k), "at")).as_f64();
    uc_sort::sort_by(&mut keys, |x, y| {
        at(y)
            .partial_cmp(&at(x))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    keys.into_iter()
        .take(500)
        .filter_map(|k| cache.get(k).map(|v| (k.clone(), v.clone())))
        .collect()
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

    const ROWS: &str = "100\tin\t\tdrop\tdebl.v4\teth1\t\t1.2.3.4\t203.0.113.1\ttcp\t5555\t22\t\n\
        200\tout\t\treject\tdebl.v4\tbr-lan\teth1\t192.168.1.20\t1.2.3.4\ttcp\t40000\t443\taa:bb:cc:dd:ee:ff\n\
        300\tpre\ticmp\tdrop\t\teth1\t\t5.6.7.8\t203.0.113.1\ticmp\t8\t0\t\n\
        short\tline\n";

    #[test]
    fn the_drops_page() {
        let v = drops(
            "",
            ROWS,
            "1\tmonitor\t9.9.9.9\tblocklist.v4\tx\n2\tremote\t8.8.8.8\n",
            &Filter::default(),
            0,
            50,
        );
        assert_eq!(v["total"], 3);
        assert_eq!(v["rows"][0]["t"], 300);
        assert_eq!(v["first"], 100);
        assert_eq!(
            v["top"]["sources"][0],
            json!({ "key": "1.2.3.4", "count": 2 })
        );
        assert_eq!(
            v["top"]["devices"],
            json!([{ "key": "192.168.1.20", "count": 1 }])
        );
        assert_eq!(v["top"]["ports"][0]["key"], "icmp");
        assert_eq!(
            v["top"]["directions"],
            json!({ "pre": 1, "out": 1, "in": 1 })
        );
        assert_eq!(
            v["events"][0],
            json!({ "t": 2, "kind": "remote", "address": "8.8.8.8", "set": "", "detail": "" })
        );
        let only_out = Filter {
            dir: Some("out".into()),
            ..Filter::default()
        };
        assert_eq!(drops("", ROWS, "", &only_out, 0, 50)["total"], 1);
        let port = Filter {
            port: Some("5555".into()),
            ..Filter::default()
        };
        assert_eq!(drops("", ROWS, "", &port, 0, 50)["total"], 1);
        let addr = Filter {
            address: Some("192.168.".into()),
            ..Filter::default()
        };
        assert_eq!(drops("", ROWS, "", &addr, 0, 50)["total"], 1);
        let paged = drops(ROWS, ROWS, "", &Filter::default(), 4, 1);
        assert_eq!(
            (
                paged["total"].clone(),
                paged["rows"].as_array().unwrap().len()
            ),
            (json!(6), 1)
        );
        assert_eq!(
            drops("", "", "", &Filter::default(), 0, 50)["first"],
            Value::Null
        );
    }

    #[test]
    fn rdap_records() {
        let j = json!({
            "handle": "NET-1", "name": "EXAMPLE", "country": "NL", "port43": "whois.ripe.net",
            "startAddress": "1.2.3.0", "endAddress": "1.2.3.255",
            "entities": [{ "roles": ["registrant"], "vcardArray": ["vcard", [["version", {}, "text", "4.0"], ["fn", {}, "text", "Example BV"]]] }]
        });
        assert_eq!(
            lookup_record(&j, "1.2.3.4", 5),
            json!({ "at": 5, "address": "1.2.3.4", "network": "1.2.3.0-1.2.3.255", "name": "EXAMPLE", "country": "NL", "org": "Example BV", "registry": "ripe.net", "handle": "NET-1" })
        );
        let c =
            json!({ "cidr0_cidrs": [{ "v4prefix": "1.2.0.0", "length": 16 }], "country": "nl" });
        let r = lookup_record(&c, "1.2.3.4", 5);
        assert_eq!(
            (
                r["network"].clone(),
                r["country"].clone(),
                r["registry"].clone()
            ),
            (json!("1.2.0.0/16"), Value::Null, Value::Null)
        );
        let mut cache = Map::new();
        for i in 0..600 {
            drop(cache.insert(format!("a{i}"), json!({ "at": i })));
        }
        let kept = keep_newest(&cache);
        assert_eq!(kept.len(), 500);
        assert_eq!(kept.keys().next().map(String::as_str), Some("a599"));
    }

    /// An outgoing drop's device is its source; one with no port (a protocol
    /// without any) counts under none.
    #[test]
    fn what_each_drop_counts_under() {
        let rows = "1\tin\t\tdrop\t\teth1\t\t1.1.1.1\t2.2.2.2\tgre\t\t\t\n\
                    2\tin\t\tdrop\tdebl.v4\teth1\t\t1.1.1.1\t2.2.2.2\tudp\t5\t53\t\n";
        let events = (0..150)
            .map(|n| format!("{n}\tmonitor\t1.1.1.1\n"))
            .collect::<Vec<_>>()
            .concat();
        let got = drops("", rows, &events, &Filter::default(), 0, 50);
        assert_eq!(
            got["top"]["ports"],
            json!([{ "key": "udp/53", "count": 1 }])
        );
        assert_eq!(
            got["top"]["sets"],
            json!([{ "key": "debl.v4", "count": 1 }])
        );
        let kept = got["events"].as_array().unwrap();
        assert_eq!(
            (kept.len(), &kept[0]["t"], &kept[99]["t"]),
            (100, &json!(149), &json!(50))
        );
        for (field, wanted, other) in [("set", "debl.v4", "x"), ("proto", "gre", "tcp")] {
            let total = |v: &str| {
                let mut f = Filter::default();
                let slot = if field == "set" {
                    &mut f.set
                } else {
                    &mut f.proto
                };
                *slot = Some(v.to_owned());
                drops("", rows, "", &f, 0, 50)["total"].clone()
            };
            assert_eq!(
                (total(wanted), total(other), total("")),
                (json!(1), json!(0), json!(2))
            );
        }
    }

    #[test]
    fn rdap_records_that_leave_things_out() {
        let record = |j: Value| lookup_record(&j, "2001:db8::1", 5);
        let r = record(json!({
            "cidr0_cidrs": [{ "v6prefix": "2001:db8::", "length": 32 }],
            "port43": null,
            "entities": [
                { "roles": ["abuse"], "vcardArray": ["vcard", [["fn", {}, "text", "Abuse"]]] },
                { "roles": ["registrant"], "vcardArray": "x" },
                { "roles": ["registrant"], "vcardArray": ["vcard", [["fn"]]] },
                { "roles": ["registrant"], "vcardArray": ["vcard", [["fn", {}, "text", "Org"]]] },
            ],
        }));
        assert_eq!(r["network"], "2001:db8::/32");
        assert_eq!((&r["org"], &r["registry"]), (&json!("Org"), &Value::Null));
        let none = record(json!({ "startAddress": "x" }));
        assert_eq!(
            (&none["network"], &none["org"]),
            (&Value::Null, &Value::Null)
        );
    }
}
