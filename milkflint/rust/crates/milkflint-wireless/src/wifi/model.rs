//! The Wi-Fi page's readers, without input or output.
//!
//! The kernel's regulatory database, hostapd's config, the driver's
//! debugfs files and the radar log.

use std::collections::HashMap;

use milkflint_core::uc;
use serde_json::{Map, Value, json};

use super::radar_log;

const DFS_REGIONS: [&str; 4] = ["unset", "FCC", "ETSI", "JP"];

/// A byte of the database, 0 past its end (ucode's `ord()` gave null,
/// which its arithmetic took as 0).
fn u8_at(db: &[u8], o: usize) -> u64 {
    u64::from(db.get(o).copied().unwrap_or(0))
}

fn u16_at(db: &[u8], o: usize) -> u64 {
    (u8_at(db, o) << 8) | u8_at(db, o.saturating_add(1))
}

fn u32_at(db: &[u8], o: usize) -> u64 {
    (u8_at(db, o) << 24)
        | (u8_at(db, o.saturating_add(1)) << 16)
        | (u8_at(db, o.saturating_add(2)) << 8)
        | u8_at(db, o.saturating_add(3))
}

fn usize_of(v: u64) -> usize {
    usize::try_from(v).unwrap_or(usize::MAX)
}

/// The countries `regulatory.db` has rules for (`00`, the world's, left
/// out), in its order.
pub fn regdb_countries(db: &[u8]) -> Vec<String> {
    let mut out = Vec::new();
    if db.get(..4) != Some(b"RGDB") {
        return out;
    }
    let mut o = 8_usize;
    while o.saturating_add(4) <= db.len() {
        if u16_at(db, o.saturating_add(2)) << 2 == 0 {
            break;
        }
        let c = db.get(o..o.saturating_add(2)).unwrap_or_default();
        if c != b"00" {
            out.push(String::from_utf8_lossy(c).into_owned());
        }
        o = o.saturating_add(4);
    }
    out
}

/// A country's rules, read as the kernel reads them (`net/wireless/reg.c`).
pub fn regdb_rules(db: &[u8], alpha2: &str) -> Option<Value> {
    if db.get(..4) != Some(b"RGDB") {
        return None;
    }
    let mut o = 8_usize;
    while o.saturating_add(4) <= db.len() {
        let coll = usize_of(u16_at(db, o.saturating_add(2)) << 2);
        if coll == 0 {
            break;
        }
        if db.get(o..o.saturating_add(2)) != Some(alpha2.as_bytes()) {
            o = o.saturating_add(4);
            continue;
        }
        let (len, n, region) = (
            u8_at(db, coll),
            u8_at(db, coll.saturating_add(1)),
            u8_at(db, coll.saturating_add(2)),
        );
        let ptrs = coll.saturating_add(usize_of(len.saturating_add(1) & !1));
        let rules: Vec<Value> = (0..usize_of(n))
            .map(|i| {
                let r = usize_of(u16_at(db, ptrs.saturating_add(i.saturating_mul(2))) << 2);
                let (rlen, flags) = (u8_at(db, r), u8_at(db, r.saturating_add(1)));
                json!({
                    "start": u32_at(db, r.saturating_add(4)) / 1000,
                    "end": u32_at(db, r.saturating_add(8)) / 1000,
                    "max_bw": u32_at(db, r.saturating_add(12)) / 1000,
                    "eirp": u16_at(db, r.saturating_add(2)) / 100,
                    "no_ofdm": flags & 1 != 0,
                    "indoor_only": flags & 2 != 0,
                    "dfs": flags & 4 != 0,
                    "no_ir": flags & 8 != 0,
                    "auto_bw": flags & 16 != 0,
                    "cac": (rlen >= 18).then(|| u16_at(db, r.saturating_add(16))),
                })
            })
            .collect();
        let region = DFS_REGIONS
            .get(usize_of(region))
            .copied()
            .unwrap_or("unset");
        return Some(json!({ "country": alpha2, "dfs_region": region, "rules": rules }));
    }
    None
}

/// `/^(ofdma_dl|ofdma_ul|mimo_dl|mimo_ul) ([01])$/` lines of mt76's `muru`.
pub fn muru_flags(text: &str) -> Map<String, Value> {
    let mut flags = Map::new();
    for k in ["ofdma_dl", "ofdma_ul", "mimo_dl", "mimo_ul"] {
        let _: Option<Value> = flags.insert(k.to_owned(), Value::Null);
    }
    for line in text.split('\n') {
        if let Some((k, v)) = line.split_once(' ')
            && flags.contains_key(k)
            && (v == "0" || v == "1")
        {
            let _: Option<Value> = flags.insert(k.to_owned(), json!(v == "1"));
        }
    }
    flags
}

fn lower_word(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
}

/// `/^([a-z_]+) ([a-z0-9]+)$/` lines of mt76's `twt_policy`: `trigger`
/// as text, the rest as numbers.
pub fn twt_policy(text: &str) -> Map<String, Value> {
    let mut policy = Map::new();
    for line in text.split('\n') {
        let Some((k, v)) = line.split_once(' ') else {
            continue;
        };
        if lower_word(k)
            && !v.is_empty()
            && v.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        {
            let value = if k == "trigger" {
                json!(v)
            } else {
                uc::to_number(v).to_json().unwrap_or(Value::Null)
            };
            let _: Option<Value> = policy.insert(k.to_owned(), value);
        }
    }
    policy
}

/// mt76's `twt_status`: the `counters` line and each `flow` line, as
/// `key=value` fields (`sta` as text, the rest as numbers).
pub fn twt_status(text: &str) -> (Option<Value>, Vec<Value>) {
    let mut counters = None;
    let mut flows = Vec::new();
    for line in text.split('\n') {
        let mut fields = Map::new();
        for kv in line.split(' ') {
            // /^([a-z_]+)=(.+)$/: the longest key that's all [a-z_] before an '='
            if let Some((k, v)) = kv.split_once('=')
                && lower_word(k)
                && !v.is_empty()
            {
                let value = if k == "sta" {
                    json!(v)
                } else {
                    uc::to_number(v).to_json().unwrap_or(Value::Null)
                };
                let _: Option<Value> = fields.insert(k.to_owned(), value);
            }
        }
        if line.starts_with("counters ") {
            counters = Some(Value::Object(fields));
        } else if line.starts_with("flow ") {
            flows.push(Value::Object(fields));
        }
    }
    (counters, flows)
}

/// hostapd's config, `key=value` lines: the last of a key counts.
pub fn conf_options(conf: &str) -> HashMap<&str, &str> {
    conf.lines().filter_map(|l| l.split_once('=')).collect()
}

/// The number in a VHT capability, `[SOUNDING-DIMENSION-4]`; `None` for 0.
pub fn vht_dim(vhtcap: &str, name: &str) -> Option<i64> {
    let dim = |cap: &str| cap.strip_prefix(name)?.strip_prefix('-')?.parse().ok();
    vhtcap.split(['[', ']']).find_map(dim).filter(|n| *n != 0)
}

/// One line of the radar log, `<ctime> [<s>.<ms>] <iface>: <event>`.
pub fn radar_event(line: &str) -> Option<Value> {
    let (s, ms, rest) = radar_log::stamp(line)?;
    let (iface, what) = rest.split_once(": ")?;
    let int = |digits: &str| digits.parse().unwrap_or(0_i64);
    let mut fields = Map::new();
    let event = if let Some(state) = what.strip_prefix("interface state DFS->") {
        let _: Option<Value> = fields.insert("state".to_owned(), json!(state));
        "LEFT"
    } else {
        let mut words = what.split(' ');
        let event = words.next().unwrap_or_default();
        for (k, v) in words.filter_map(|w| w.trim_end_matches(',').split_once('=')) {
            let _: Option<Value> = fields.insert(k.to_owned(), json!(v));
        }
        event.strip_prefix("DFS-").unwrap_or(event)
    };
    Some(json!({
        "ms": int(s).saturating_mul(1000).saturating_add(int(ms)),
        "iface": iface,
        "fields": fields,
        "event": event,
    }))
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
    use proptest::prelude::*;

    #[test]
    fn hostapd_conf() {
        let conf = "ieee80211ax=1\nhe_spr_sr_control=3\nvht_capab=[SU-BEAMFORMER][SOUNDING-DIMENSION-4][BF-ANTENNA-0]\nx=1\n";
        let options = conf_options(conf);
        assert_eq!(options.get("he_spr_sr_control"), Some(&"3"));
        assert_eq!(options.get("nope"), None);
        let vht = options["vht_capab"];
        assert_eq!(vht_dim(vht, "SOUNDING-DIMENSION"), Some(4));
        assert_eq!(vht_dim(vht, "BF-ANTENNA"), None, "0 is null");
        assert_eq!(vht_dim(vht, "SU"), None);
    }

    #[test]
    fn driver_files() {
        let m = muru_flags("ofdma_dl 1\nofdma_ul 0\nmimo_dl 2\nother 1\n");
        assert_eq!(
            Value::Object(m),
            json!({ "ofdma_dl": true, "ofdma_ul": false, "mimo_dl": null, "mimo_ul": null })
        );
        assert_eq!(
            Value::Object(twt_policy("trigger on\nmax_flows 8\nBad 1\n")),
            json!({ "trigger": "on", "max_flows": 8 })
        );
        let (c, f) = twt_status(
            "counters setup=3 fail=0\nflow sta=02:00:00:00:00:01 id=1 wake=1024\nnoise\n",
        );
        assert_eq!(c, Some(json!({ "setup": 3, "fail": 0 })));
        assert_eq!(
            f,
            [json!({ "sta": "02:00:00:00:00:01", "id": 1, "wake": 1024 })]
        );
    }

    #[test]
    fn radar_log_lines() {
        let e = radar_event("Sun Nov 29 20:00:00 2026 [1792851635.123] phy1-ap0: DFS-CAC-START freq=5260 chan=52 sec_chan=1, width=2,").unwrap();
        assert_eq!(
            e,
            json!({ "ms": 1_792_851_635_123_i64, "iface": "phy1-ap0", "fields": { "freq": "5260", "chan": "52", "sec_chan": "1", "width": "2" }, "event": "CAC-START" })
        );
        // logread writes the milliseconds with all three digits (`%03u`)
        for (time, ms) in [("1.500", 1500), ("1.005", 1005), ("1.000", 1000)] {
            let line = format!(
                "Sun Nov 29 20:00:00 2026 [{time}] phy1-ap0: interface state DFS->DISABLED"
            );
            assert_eq!(
                radar_event(&line).unwrap(),
                json!({ "ms": ms, "iface": "phy1-ap0", "fields": { "state": "DISABLED" }, "event": "LEFT" })
            );
        }
        assert_eq!(radar_event("short"), None);
        assert_eq!(
            radar_event("Sun Nov 29 20:00:00 2026 [1.500] phy1-ap0 DFS-X"),
            None
        );
    }

    #[test]
    fn regulatory_database() {
        // header, two countries, a collection with one rule, the rule
        let mut db = b"RGDB\x00\x00\x00\x14".to_vec();
        db.extend_from_slice(b"00\x00\x05GB\x00\x05\x00\x00\x00\x00");
        db.resize(20, 0);
        db.extend_from_slice(&[4, 1, 2, 0]);
        db.extend_from_slice(&[0, 7, 0, 0]);
        // the rule at 28 (pointer 7): len 18, flags dfs, eirp 2000 mBm, 5250-5350 MHz, 80 MHz, cac 60
        db.extend_from_slice(&[18, 4, 0x07, 0xd0]);
        for k in [5_250_000_u32, 5_350_000, 80_000] {
            db.extend_from_slice(&k.to_be_bytes());
        }
        db.extend_from_slice(&[0, 60]);
        assert_eq!(regdb_countries(&db), ["GB"]);
        assert_eq!(
            regdb_rules(&db, "GB"),
            Some(json!({ "country": "GB", "dfs_region": "ETSI", "rules": [{
                "start": 5250, "end": 5350, "max_bw": 80, "eirp": 20, "no_ofdm": false, "indoor_only": false,
                "dfs": true, "no_ir": false, "auto_bw": false, "cac": 60 }] }))
        );
        assert_eq!(regdb_rules(&db, "US"), None);
        assert_eq!(regdb_rules(b"nope", "GB"), None);
    }

    proptest! {
        #[test]
        fn any_input_never_panics(bytes in prop::collection::vec(any::<u8>(), 0..300), text in "[ -~\t\n]{0,200}") {
            let _ = regdb_countries(&bytes);
            let _ = regdb_rules(&bytes, "GB");
            let _ = radar_event(&text);
            let _ = twt_status(&text);
        }
    }
}
