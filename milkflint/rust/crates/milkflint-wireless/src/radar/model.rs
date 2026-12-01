//! The radar scan's readers and checks, without input or output: `iw phy
//! … channels`, the chip's radar reports (mt76's debugfs `rdd_reports`),
//! and the blocks a scan may listen on.

use std::collections::HashMap;

use milkflint_core::uc;
use serde_json::{Map, Value, json};

/// The shortest and longest listen per block, s.
pub const MIN_S: i64 = 10;
/// See [`MIN_S`].
pub const MAX_S: i64 = 3600;
/// The 5 GHz network stays down for the whole scan: at most two hours.
pub const MAX_TOTAL_S: i64 = 7200;

/// `\* [0-9]+ MHz \[([0-9]+)\]`: a channel line's number.
fn channel_line(line: &str) -> Option<i64> {
    let b = line.as_bytes();
    let mut from = 0;
    while let Some(at) = line.get(from..).and_then(|l| l.find("* ")) {
        let start = from.saturating_add(at).saturating_add(2);
        let rest = b.get(start..).unwrap_or_default();
        let mhz = rest.iter().take_while(|c| c.is_ascii_digit()).count();
        if mhz > 0
            && let Some(after) = rest.get(mhz..).and_then(|r| r.strip_prefix(b" MHz ["))
        {
            let n = after.iter().take_while(|c| c.is_ascii_digit()).count();
            if n > 0 && after.get(n) == Some(&b']') {
                let digits =
                    String::from_utf8_lossy(after.get(..n).unwrap_or_default()).into_owned();
                return uc::to_number(&digits).as_i64();
            }
        }
        from = from.saturating_add(at).saturating_add(1);
    }
    None
}

/// `DFS state: ([a-z]+)( \(for ([0-9]+) sec\))?`: the state and for how
/// long (0 when not said).
fn dfs_line(line: &str) -> Option<(String, i64)> {
    let at = line.find("DFS state: ")?;
    let rest = line.get(at.saturating_add(11)..)?;
    let n = rest.bytes().take_while(u8::is_ascii_lowercase).count();
    if n == 0 {
        return None;
    }
    let state = rest.get(..n)?.to_owned();
    let tail = rest.get(n..).unwrap_or_default();
    let secs = tail
        .strip_prefix(" (for ")
        .and_then(|t| {
            let d = t.bytes().take_while(u8::is_ascii_digit).count();
            (d > 0 && t.get(d..).is_some_and(|r| r.starts_with(" sec)")))
                .then(|| t.get(..d))
                .flatten()
        })
        .map_or(0, |d| uc::to_number(d).as_i64().unwrap_or(0));
    Some((state, secs))
}

/// The radar channels in `iw phy … channels` and their DFS state
/// (`usable`, `available`, `unavailable`), with when it began (`now` less
/// the seconds the kernel says).
pub fn dfs_states(text: &str, now: i64) -> HashMap<i64, (String, i64)> {
    let mut out = HashMap::new();
    let mut ch = None;
    for line in text.split('\n') {
        if let Some(c) = channel_line(line) {
            ch = Some(c);
            continue;
        }
        if let (Some((state, secs)), Some(c)) = (dfs_line(line), ch) {
            let _: Option<(String, i64)> = out.insert(c, (state, now.saturating_sub(secs)));
        }
    }
    out
}

/// Radar put channel `ch` off limits since `before`: it became
/// unavailable, or (heard again) its 30 minutes started over.
pub fn newly_off<S: std::hash::BuildHasher>(
    now: &HashMap<i64, (String, i64), S>,
    before: &HashMap<i64, (String, i64), S>,
    ch: i64,
) -> bool {
    let Some((state, since)) = now.get(&ch) else {
        return false;
    };
    state == "unavailable"
        && match before.get(&ch) {
            Some((was, then)) => was != "unavailable" || *since > then.saturating_add(1),
            None => true,
        }
}

fn num(w: Option<&&str>) -> Value {
    uc::to_number(w.copied().unwrap_or_default())
        .to_json()
        .unwrap_or(Value::Null)
}

/// The chip's radar reports (MilkFlint's mt7915 driver), oldest first.
pub fn parse_reports(text: &str) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    for line in text.split('\n') {
        let words: Vec<&str> = uc::trim(line).split(' ').collect();
        match words.first().copied() {
            Some("report") => {
                let mut report = Map::new();
                let _: Option<Value> = report.insert("seq".to_owned(), num(words.get(1)));
                let _: Option<Value> = report.insert("pulses".to_owned(), json!([]));
                let mut at: usize = 2;
                while at.saturating_add(1) < words.len() {
                    let (Some(key), value) = (words.get(at), words.get(at.saturating_add(1)))
                    else {
                        break;
                    };
                    let value = if *key == "pri_stg" {
                        Value::Array(
                            value
                                .copied()
                                .unwrap_or_default()
                                .split(',')
                                .map(|x| num(Some(&x)))
                                .collect(),
                        )
                    } else {
                        num(value)
                    };
                    let _: Option<Value> = report.insert((*key).to_owned(), value);
                    at = at.saturating_add(2);
                }
                out.push(Value::Object(report));
            }
            Some("pulse") => {
                let pulse = json!({
                    "kind": words.get(1),
                    "start": num(words.get(3)),
                    "width": num(words.get(5)),
                    "power": num(words.get(7)),
                });
                if let Some(list) = out
                    .last_mut()
                    .and_then(|r| r.get_mut("pulses"))
                    .and_then(Value::as_array_mut)
                {
                    list.push(pulse);
                }
            }
            _ => {}
        }
    }
    out
}

/// `nl80211_chan_width` by MHz (20 with HT).
pub const fn nl_width(mhz: i64) -> Option<i64> {
    match mhz {
        20 => Some(1),
        40 => Some(2),
        80 => Some(3),
        160 => Some(5),
        _ => None,
    }
}

/// A block's part of a log line.
pub fn fields(b: &Value) -> String {
    let width = b.get("width").and_then(Value::as_i64).and_then(nl_width);
    format!(
        "freq={} chan_width={} cf1={}",
        uc::template(b.get("freq")),
        width.map_or_else(|| "null".to_owned(), |w| w.to_string()),
        uc::template(b.get("center")),
    )
}

/// The 20 MHz channels a block (width, centre MHz) spans.
pub fn channels(width: i64, center: i64) -> Vec<i64> {
    let n = width.wrapping_div(20);
    let centre = center.saturating_sub(5000).wrapping_div(5);
    (0..n.max(0))
        .map(|i| {
            centre
                .saturating_sub(n.saturating_sub(1).saturating_mul(2))
                .saturating_add(i.saturating_mul(4))
        })
        .collect()
}

/// The blocks asked for, checked against the radar channels `dfs`: each
/// `{ freq, width, center, channels }`.
///
/// # Errors
/// `invalid block` for one that isn't 20/40/80/160 MHz of radar channels
/// with its control channel among them.
pub fn blocks<S: std::hash::BuildHasher>(
    asked: &[Value],
    dfs: &HashMap<i64, String, S>,
) -> Result<Vec<Value>, &'static str> {
    let mut out = Vec::with_capacity(asked.len());
    for b in asked {
        let int = |k: &str| {
            b.get(k)
                .filter(|v| v.is_i64() || v.is_u64())
                .and_then(Value::as_i64)
        };
        let (Some(width), Some(freq), Some(center)) = (int("width"), int("freq"), int("center"))
        else {
            return Err("invalid block");
        };
        if !b.is_object()
            || ![20, 40, 80, 160].contains(&width)
            || freq <= 5000
            || center <= 5000
            || freq.saturating_sub(5000).rem_euclid(5) != 0
            || center.saturating_sub(5000).rem_euclid(5) != 0
        {
            return Err("invalid block");
        }
        let chans = channels(width, center);
        let control = freq.saturating_sub(5000).wrapping_div(5);
        if chans.iter().any(|c| !dfs.contains_key(c)) || !chans.contains(&control) {
            return Err("invalid block");
        }
        out.push(json!({ "freq": freq, "width": width, "center": center, "channels": chans }));
    }
    Ok(out)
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

    const IW: &str = "Band 2:\n\tFrequencies:\n\t* 5180 MHz [36] \n\t  Maximum TX power: 23.0 dBm\n\t  Channel widths: 20MHz\n\t* 5260 MHz [52] \n\t  Maximum TX power: 23.0 dBm\n\t  Radar detection\n\t  DFS state: usable (for 2794 sec)\n\t  DFS CAC time: 60000 ms\n\t* 5280 MHz [56] \n\t  Radar detection\n\t  DFS state: unavailable (for 12 sec)\n\t* 5300 MHz [60] \n\t  DFS state: available\n";

    #[test]
    fn channel_states() {
        let s = dfs_states(IW, 10_000);
        assert_eq!(s.get(&52), Some(&("usable".to_owned(), 7206)));
        assert_eq!(s.get(&56), Some(&("unavailable".to_owned(), 9988)));
        assert_eq!(s.get(&60), Some(&("available".to_owned(), 10_000)));
        assert_eq!(s.get(&36), None);
        let mut later = s.clone();
        assert!(!newly_off(&later, &s, 56));
        let _ = later.insert(56, ("unavailable".to_owned(), 9999));
        assert!(
            newly_off(&later, &s, 56),
            "heard again: its 30 minutes started over"
        );
        let _ = later.insert(52, ("unavailable".to_owned(), 10_000));
        assert!(newly_off(&later, &s, 52));
    }

    #[test]
    fn reports() {
        let r = parse_reports(
            "report 7 type 3 periodic_pulses 10 long_pulses 0 pri_stg 1,2,x\npulse periodic start 100 width 2 power -50\npulse long\njunk\n",
        );
        assert_eq!(
            Value::Array(r),
            json!([{ "seq": 7, "pulses": [
                { "kind": "periodic", "start": 100, "width": 2, "power": -50 },
                { "kind": "long", "start": 0, "width": 0, "power": 0 }
            ], "type": 3, "periodic_pulses": 10, "long_pulses": 0, "pri_stg": [1, 2, null] }])
        );
        assert_eq!(
            parse_reports("pulse before any report\n"),
            Vec::<Value>::new()
        );
    }

    #[test]
    fn blocks_checked() {
        let dfs: HashMap<i64, String> = [52, 56, 60, 64]
            .into_iter()
            .map(|c| (c, "usable".to_owned()))
            .collect();
        assert_eq!(channels(80, 5290), [52, 56, 60, 64]);
        assert_eq!(channels(20, 5260), [52]);
        let ok = blocks(
            &[json!({ "freq": 5260, "width": 80, "center": 5290 })],
            &dfs,
        )
        .unwrap();
        assert_eq!(ok[0]["channels"], json!([52, 56, 60, 64]));
        for bad in [
            json!({ "freq": 5180, "width": 20, "center": 5180 }),
            json!({ "freq": 5260, "width": 30, "center": 5260 }),
            json!({ "freq": 5260.0, "width": 20, "center": 5260 }),
            json!({ "freq": 5300, "width": 40, "center": 5270 }),
            json!([1]),
        ] {
            assert_eq!(
                blocks(std::slice::from_ref(&bad), &dfs),
                Err("invalid block"),
                "{bad}"
            );
        }
        assert_eq!(
            fields(&json!({ "freq": 5260, "width": 80, "center": 5290 })),
            "freq=5260 chan_width=3 cf1=5290"
        );
    }

    proptest! {
        #[test]
        fn any_text_never_panics(lines in prop::collection::vec("[ -~\t]{0,60}", 0..12)) {
            let t = lines.join("\n");
            let _ = dfs_states(&t, 0);
            let _ = parse_reports(&t);
        }
    }
}
