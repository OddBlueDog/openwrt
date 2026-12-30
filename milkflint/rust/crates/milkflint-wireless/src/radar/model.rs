//! The radar scan's readers and checks, without input or output: the
//! channels' states, the chip's radar reports (mt76's debugfs
//! `rdd_reports`), and the blocks a scan may listen on.

use std::collections::HashMap;

use milkflint_core::uc;
use serde_json::{Map, Value, json};

use crate::phy;

/// The shortest and longest listen per block, s.
pub const MIN_S: i64 = 10;
/// See [`MIN_S`].
pub const MAX_S: i64 = 3600;
/// The 5 GHz network stays down for the whole scan: at most two hours.
pub const MAX_TOTAL_S: i64 = 7200;

/// Each radar channel's state, and when it began, by its number.
pub type States = HashMap<i64, (String, i64)>;

/// The radar channels' states in `iw phy … channels`, `now` less the seconds
/// it gives for each.
pub fn dfs_states(channels: &str, now: i64) -> States {
    phy::radar_channels(channels)
        .into_iter()
        .map(|c| {
            let began = now.saturating_sub(c.for_s.unwrap_or(0));
            (c.channel, (c.state, began))
        })
        .collect()
}

/// Radar put channel `ch` off limits since `before`: it became
/// unavailable, or (heard again) its 30 minutes started over.
pub fn newly_off(now: &States, before: &States, ch: i64) -> bool {
    now.get(&ch).is_some_and(|(state, since)| {
        state == "unavailable"
            && before
                .get(&ch)
                .is_none_or(|(was, then)| was != "unavailable" || *since > then.saturating_add(1))
    })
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
                for [key, value] in words.get(2..).unwrap_or_default().as_chunks().0 {
                    let value = if *key == "pri_stg" {
                        value.split(',').map(|x| num(Some(&x))).collect()
                    } else {
                        num(Some(value))
                    };
                    let _: Option<Value> = report.insert((*key).to_owned(), value);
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
pub const fn nl_width(mhz: i64) -> Option<u32> {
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

/// The blocks asked for, checked against the radio's `radar` channels: each
/// `{ freq, width, center, channels }`.
///
/// # Errors
/// `invalid block` for one that isn't 20/40/80/160 MHz of radar channels
/// with its control channel among them.
pub fn blocks(asked: &[Value], radar: &[i64]) -> Result<Vec<Value>, &'static str> {
    let mut out = Vec::with_capacity(asked.len());
    for b in asked {
        let int = |k: &str| b.get(k).and_then(Value::as_i64);
        let (Some(width), Some(freq), Some(center)) = (int("width"), int("freq"), int("center"))
        else {
            return Err("invalid block");
        };
        if nl_width(width).is_none()
            || freq <= 5000
            || center <= 5000
            || freq.saturating_sub(5000).rem_euclid(5) != 0
            || center.saturating_sub(5000).rem_euclid(5) != 0
        {
            return Err("invalid block");
        }
        let chans = channels(width, center);
        let control = freq.saturating_sub(5000).wrapping_div(5);
        if chans.iter().any(|c| !radar.contains(c)) || !chans.contains(&control) {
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
        let radar = [52, 56, 60, 64];
        assert_eq!(channels(80, 5290), [52, 56, 60, 64]);
        assert_eq!(channels(20, 5260), [52]);
        let wide = json!({ "freq": 5180, "width": 160, "center": 5250 });
        let all: Vec<i64> = (36..=64).step_by(4).collect();
        assert_eq!(blocks(&[wide], &all).unwrap()[0]["channels"], json!(all));
        let ok = blocks(
            &[json!({ "freq": 5260, "width": 80, "center": 5290 })],
            &radar,
        )
        .unwrap();
        assert_eq!(ok[0]["channels"], json!([52, 56, 60, 64]));
        for bad in [
            json!({ "freq": 5180, "width": 20, "center": 5180 }),
            json!({ "freq": 5260, "width": 30, "center": 5260 }),
            json!({ "freq": 5262, "width": 20, "center": 5260 }),
            json!({ "freq": 5260.0, "width": 20, "center": 5260 }),
            json!({ "freq": 5300, "width": 40, "center": 5270 }),
            json!([1]),
        ] {
            assert_eq!(
                blocks(std::slice::from_ref(&bad), &radar),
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
