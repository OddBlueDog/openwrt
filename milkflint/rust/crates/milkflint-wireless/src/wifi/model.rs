//! The Wi-Fi page's readers, without input or output.
//!
//! The kernel's regulatory database, hostapd's config, the driver's
//! debugfs files, the radar log and `iw`'s channel lists. Each pattern is
//! the plugin's regex, written out (POSIX, leftmost-longest).

use milkflint_core::uc;
use serde_json::{Map, Value, json};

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

/// A safe device name (no path traversal or leading `-`).
pub fn device_name(s: &str) -> bool {
    milkflint_core::names::is_device_name(s)
}

/// `/(^|\n)NAME=([0-9]+)/`: the number after the first line starting
/// `NAME=` with a digit.
pub fn conf_number(conf: &str, name: &str) -> Option<Value> {
    let key = format!("{name}=");
    conf.split('\n').find_map(|line| {
        let rest = line.strip_prefix(&key)?;
        let n = rest.bytes().take_while(u8::is_ascii_digit).count();
        (n > 0)
            .then(|| uc::to_number(rest.get(..n).unwrap_or_default()).to_json())
            .flatten()
    })
}

/// `/(^|\n)TEXT/`: a line starts so.
pub fn conf_line_starts(conf: &str, text: &str) -> bool {
    conf.split('\n').any(|l| l.starts_with(text))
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

/// hostapd's config as `key=value` lines (`/^([a-z0-9_]+)=(.*)$/`), the
/// last of a key counting.
pub fn conf_options(conf: &str) -> Map<String, Value> {
    let mut opt = Map::new();
    for line in conf.split('\n') {
        if let Some((k, v)) = line.split_once('=')
            && !k.is_empty()
            && k.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        {
            let _: Option<Value> = opt.insert(k.to_owned(), json!(v));
        }
    }
    opt
}

/// `+(match(vhtcap, /\[NAME-([0-9]+)\]/)?.[1] ?? 0) || null`.
pub fn vht_dim(vhtcap: &str, name: &str) -> Option<i64> {
    let key = format!("[{name}-");
    let mut from = 0;
    while let Some(at) = vhtcap.get(from..).and_then(|v| v.find(&key)) {
        let rest = vhtcap
            .get(from.saturating_add(at).saturating_add(key.len())..)
            .unwrap_or_default();
        let n = rest.bytes().take_while(u8::is_ascii_digit).count();
        if n > 0 && rest.as_bytes().get(n) == Some(&b']') {
            return uc::to_number(rest.get(..n).unwrap_or_default())
                .as_i64()
                .filter(|v| *v != 0);
        }
        from = from.saturating_add(at).saturating_add(1);
    }
    None
}

/// One line of the radar log: `"<ctime> [<s>.<ms>] <iface>: <event>"`
/// (`/^.{24} \[([0-9]+)\.([0-9]+)\] ([^:]+): (.*)$/`).
pub fn radar_event(line: &str) -> Option<Value> {
    let b = line.as_bytes();
    let rest = b.get(24..)?.strip_prefix(b" [")?;
    let s = rest.iter().take_while(|c| c.is_ascii_digit()).count();
    let rest2 = rest.get(s..)?.strip_prefix(b".")?;
    let ms = rest2.iter().take_while(|c| c.is_ascii_digit()).count();
    let after = rest2.get(ms..)?.strip_prefix(b"] ")?;
    if s == 0 || ms == 0 {
        return None;
    }
    let iface_len = after.iter().take_while(|c| **c != b':').count();
    let tail = after.get(iface_len..)?.strip_prefix(b": ")?;
    if iface_len == 0 {
        return None;
    }
    let text = |x: &[u8]| String::from_utf8_lossy(x).into_owned();
    let secs = uc::int_text(&text(rest.get(..s)?)).unwrap_or(0);
    let frac = uc::int_text(&text(rest2.get(..ms)?)).unwrap_or(0);
    let what = text(tail);
    let mut fields = Map::new();
    let event = if let Some(state) = what.strip_prefix("interface state DFS->") {
        let _: Option<Value> = fields.insert("state".to_owned(), json!(state));
        "LEFT".to_owned()
    } else {
        let mut words = what.split(' ');
        let first = words.next().unwrap_or_default();
        for w in words {
            let w = w.trim_end_matches(',');
            if let Some((k, v)) = w.split_once('=')
                && !k.is_empty()
                && k.bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
            {
                let _: Option<Value> = fields.insert(k.to_owned(), json!(v));
            }
        }
        uc::substr(first, 4, None)
    };
    Some(json!({
        "ms": secs.saturating_mul(1000).saturating_add(frac),
        "iface": text(after.get(..iface_len)?),
        "fields": fields,
        "event": event,
    }))
}

/// `/\* ([0-9]+) MHz \[([0-9]+)\]/`: a channel line's MHz and number.
fn channel(line: &str) -> Option<(i64, i64)> {
    let mut from = 0;
    while let Some(at) = line.get(from..).and_then(|l| l.find("* ")) {
        let rest = line
            .get(from.saturating_add(at).saturating_add(2)..)
            .unwrap_or_default();
        let mhz = rest.bytes().take_while(u8::is_ascii_digit).count();
        if mhz > 0
            && let Some(after) = rest.get(mhz..).and_then(|r| r.strip_prefix(" MHz ["))
        {
            let n = after.bytes().take_while(u8::is_ascii_digit).count();
            if n > 0 && after.as_bytes().get(n) == Some(&b']') {
                let num = |d: &str| uc::to_number(d).as_i64();
                return num(rest.get(..mhz)?).zip(num(after.get(..n)?));
            }
        }
        from = from.saturating_add(at).saturating_add(1);
    }
    None
}

/// The radar channels in `iw phy … channels`: `{ mhz, channel, state,
/// for_s, cac_ms }` each.
pub fn dfs_channels(text: &str) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    // the channel being read, and where it went in `out` once its state came
    let mut cur: Option<(i64, i64)> = None;
    let mut placed: Option<usize> = None;
    for line in text.split('\n') {
        if let Some(c) = channel(line) {
            cur = Some(c);
            placed = None;
            continue;
        }
        let Some((mhz, ch)) = cur else { continue };
        if let Some(at) = line.find("DFS state: ") {
            let rest = line.get(at.saturating_add(11)..).unwrap_or_default();
            let n = rest.bytes().take_while(u8::is_ascii_lowercase).count();
            if n > 0 {
                // (.*\(for ([0-9]+) sec\))?: the last "(for N sec)" on the line
                let tail = rest.get(n..).unwrap_or_default();
                let for_s = tail.rmatch_indices("(for ").find_map(|(i, _)| {
                    let t = tail.get(i.saturating_add(5)..)?;
                    let d = t.bytes().take_while(u8::is_ascii_digit).count();
                    (d > 0 && t.get(d..)?.starts_with(" sec)"))
                        .then(|| uc::to_number(t.get(..d)?).as_i64())
                        .flatten()
                });
                out.push(
                    json!({ "mhz": mhz, "channel": ch, "state": rest.get(..n), "for_s": for_s }),
                );
                placed = Some(out.len().saturating_sub(1));
            }
        }
        if let Some(at) = line.find("DFS CAC time: ") {
            let rest = line.get(at.saturating_add(14)..).unwrap_or_default();
            let n = rest.bytes().take_while(u8::is_ascii_digit).count();
            if n > 0
                && rest.get(n..).is_some_and(|r| r.starts_with(" ms"))
                && let Some(entry) = placed
                    .and_then(|i| out.get_mut(i))
                    .and_then(Value::as_object_mut)
            {
                let ms = uc::to_number(rest.get(..n).unwrap_or_default())
                    .to_json()
                    .unwrap_or(Value::Null);
                let _: Option<Value> = entry.insert("cac_ms".to_owned(), ms);
            }
        }
    }
    out
}

/// The radar channels' MHz in `iw phy … info`
/// (`/\* ([0-9]+)(\.[0-9]+)? MHz \[[0-9]+\].*\(radar detection\)/`).
pub fn radar_mhz(text: &str) -> Vec<i64> {
    text.split('\n')
        .filter_map(|line| {
            let mut from = 0;
            while let Some(at) = line.get(from..).and_then(|l| l.find("* ")) {
                let start = from.saturating_add(at).saturating_add(2);
                let rest = line.get(start..).unwrap_or_default();
                let n = rest.bytes().take_while(u8::is_ascii_digit).count();
                let mut after = rest.get(n..).unwrap_or_default();
                if let Some(frac) = after.strip_prefix('.') {
                    let f = frac.bytes().take_while(u8::is_ascii_digit).count();
                    if f > 0 {
                        after = frac.get(f..).unwrap_or_default();
                    }
                }
                if n > 0
                    && let Some(rest2) = after.strip_prefix(" MHz [")
                {
                    let c = rest2.bytes().take_while(u8::is_ascii_digit).count();
                    if c > 0
                        && rest2
                            .get(c..)
                            .is_some_and(|r| r.starts_with(']') && r.contains("(radar detection)"))
                    {
                        return uc::to_number(rest.get(..n)?).as_i64();
                    }
                }
                from = from.saturating_add(at).saturating_add(1);
            }
            None
        })
        .collect()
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
        let conf = "ieee80211ax=1\nhe_spr_sr_control=3\nhe_spr_non_srg_obss_pd_max_offset=10x\nvht_capab=[SU-BEAMFORMER][SOUNDING-DIMENSION-4][BF-ANTENNA-0]\nx=1\n";
        assert_eq!(conf_number(conf, "he_spr_sr_control"), Some(json!(3)));
        assert_eq!(
            conf_number(conf, "he_spr_non_srg_obss_pd_max_offset"),
            Some(json!(10))
        );
        assert_eq!(conf_number(conf, "nope"), None);
        assert!(conf_line_starts(conf, "ieee80211ax=1"));
        let vht = conf_options(conf)["vht_capab"].as_str().unwrap().to_owned();
        assert_eq!(vht_dim(&vht, "SOUNDING-DIMENSION"), Some(4));
        assert_eq!(vht_dim(&vht, "BF-ANTENNA"), None, "0 is null");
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
        let l =
            radar_event("Sun Nov 29 20:00:00 2026 [1.5] phy1-ap0: interface state DFS->DISABLED")
                .unwrap();
        assert_eq!(
            (l["event"].clone(), l["fields"]["state"].clone()),
            (json!("LEFT"), json!("DISABLED"))
        );
        assert_eq!(radar_event("short"), None);
        assert_eq!(
            radar_event("Sun Nov 29 20:00:00 2026 [1.5] phy1-ap0 DFS-X"),
            None
        );
    }

    #[test]
    fn iw_lists() {
        let iw = "\t* 5260 MHz [52] \n\t  DFS state: usable (for 2794 sec)\n\t  DFS CAC time: 60000 ms\n\t* 5280 MHz [56]\n\t  DFS state: available\n\t* 5180 MHz [36]\n";
        assert_eq!(
            Value::Array(dfs_channels(iw)),
            json!([
                { "mhz": 5260, "channel": 52, "state": "usable", "for_s": 2794, "cac_ms": 60000 },
                { "mhz": 5280, "channel": 56, "state": "available", "for_s": null }
            ])
        );
        let info = "\t\t\t* 5180.0 MHz [36] (23.0 dBm)\n\t\t\t* 5260.0 MHz [52] (20.0 dBm) (radar detection)\n\t\t\t* 5500 MHz [100] (radar detection)\n";
        assert_eq!(radar_mhz(info), [5260, 5500]);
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
            let _ = dfs_channels(&text);
            let _ = radar_mhz(&text);
            let _ = radar_event(&text);
            let _ = twt_status(&text);
        }
    }
}
