//! The recorder's rules, without input or output: which MACs count, what
//! the sources say, and how the record moves on.

use milkflint_core::uc::{self, truthy};
use milkflint_sys::tz::Tz;
use milkflint_sys::uci::{Package, as_list};
use serde_json::{Map, Value, json};

use crate::ucode::{self, Throw};

/// A device unseen for this long is dropped.
pub const DROP_AFTER: i64 = 30 * 86_400;
/// Seconds between sweeps of who is present.
pub const SWEEP_EVERY: i64 = 3600;
/// 2026-01-01: a clock before it isn't set yet.
pub const CLOCK_FLOOR: i64 = 1_767_225_600;
/// `NUD_REACHABLE`, `NUD_DELAY`, `NUD_PROBE`: a neighbour that answered
/// lately.
pub const PRESENT_STATES: u16 = 0x02 | 0x08 | 0x10;

/// A device's own MAC, lower case; `None` for anything else: not a MAC, a
/// multicast group (first byte odd) or all zeros.
pub fn clean(mac: &str) -> Option<String> {
    let mac = mac.to_ascii_lowercase();
    if mac.len() != 17 {
        return None;
    }
    let ok = mac.bytes().enumerate().all(|(i, c)| {
        if i % 3 == 2 {
            c == b':'
        } else {
            c.is_ascii_digit() || (b'a'..=b'f').contains(&c)
        }
    });
    let first = u8::from_str_radix(mac.get(..2)?, 16).ok()?;
    (ok && first & 1 == 0 && mac != "00:00:00:00:00:00").then_some(mac)
}

/// [`clean`] of a value as ucode's `lc()` sees it (text of anything).
pub fn clean_value(v: Option<&Value>) -> Option<String> {
    match v {
        None | Some(Value::Null) => None,
        Some(other) => clean(&uc::template(Some(other))),
    }
}

/// The record if it is one: `{ since: <whole number>, devices: {} }`.
pub fn record(text: Option<&str>) -> Option<Value> {
    let d: Value = serde_json::from_str(text?).ok()?;
    (d.get("devices").is_some_and(Value::is_object) && d.get("since").and_then(uc::whole).is_some())
        .then_some(d)
}

/// When the clocks are: the recorder's (`SEEN_NOW` in tests), the real one
/// (ucode's `localtime(null)` reads it), and the zone of local days.
#[derive(Debug, Clone, Copy)]
pub struct Clocks {
    /// The recorder's time.
    pub now: i64,
    /// The system's (for a `null` time in the record).
    pub wall: i64,
    /// Local time's zone.
    pub zone: Tz,
}

impl Clocks {
    /// A number for the local day of a time (`year * 1000 + yday`); ucode's
    /// `localtime()` of a value: `null` is now, anything else its number.
    pub fn day(&self, t: Option<&Value>) -> i64 {
        let t = match t {
            None | Some(Value::Null) => self.wall,
            Some(v) => ucode::int_of(Some(v)).unwrap_or(0),
        };
        let d = self.zone.local(t);
        d.year
            .saturating_mul(1000)
            .saturating_add(i64::from(d.yday))
    }

    fn today(&self) -> i64 {
        self.day(Some(&json!(self.now)))
    }
}

/// `e[1]`: an entry's last day.
fn last(e: &Value) -> Result<Value, Throw> {
    ucode::index(e, 1)
}

/// Whether the sweep is due: no record yet, the event's device unknown or
/// not yet marked today, or an hour since the last one (the stamp).
///
/// # Errors
/// An entry that isn't a list throws, as in ucode.
pub fn sweep_due(
    st: Option<&Value>,
    ev: Option<&str>,
    stamp: Option<&str>,
    c: &Clocks,
) -> Result<bool, Throw> {
    let Some(st) = st else {
        return Ok(true);
    };
    if let Some(ev) = ev {
        let e = st.get("devices").and_then(|d| d.get(ev));
        if !truthy(e) {
            return Ok(true);
        }
        if let Some(entry) = e
            && c.day(Some(&last(entry)?)) != c.today()
        {
            return Ok(true);
        }
    }
    let stamp = uc::number(Some(&json!(stamp.unwrap_or("0"))));
    #[allow(clippy::cast_precision_loss, reason = "epoch seconds fit a double")]
    let now = c.now as f64;
    Ok(now - stamp >= 3600.0 || now < stamp)
}

/// Marks the devices `here` as seen now (a new one `[now, now]`, a known
/// one's last day moved on once a local day), then drops those unseen for
/// 30 days; whether anything changed.
///
/// # Errors
/// An entry that isn't a list or an object throws, as in ucode.
pub fn update(st: &mut Value, here: &[String], c: &Clocks) -> Result<bool, Throw> {
    let today = c.today();
    let now = json!(c.now);
    let mut changed = false;
    let Some(devices) = st.get_mut("devices").and_then(Value::as_object_mut) else {
        return Ok(false);
    };
    for m in here {
        let Some(e) = devices.get_mut(m).filter(|e| truthy(&**e)) else {
            drop(devices.insert(m.clone(), json!([c.now, c.now])));
            changed = true;
            continue;
        };
        let l = last(e)?;
        // (a later one is from before the clock was set back)
        let differs = ucode::greater(&now, &l) || ucode::greater(&l, &now);
        if differs && c.day(Some(&l)) != today {
            if let Value::Array(a) = e {
                a.resize(a.len().max(2), Value::Null);
                if let Some(first) = a.first_mut().filter(|f| ucode::greater(f, &now)) {
                    *first = now.clone();
                }
                drop(a.splice(1..2, [now.clone()]));
            } else if let Value::Object(o) = e {
                drop(o.insert("1".to_owned(), now.clone()));
            }
            changed = true;
        }
    }
    let oldest = json!(c.now.saturating_sub(DROP_AFTER));
    let mut gone = Vec::new();
    for (m, e) in devices.iter() {
        if ucode::greater(&oldest, &last(e)?) {
            gone.push(m.clone());
        }
    }
    for m in gone {
        drop(devices.shift_remove(&m));
        changed = true;
    }
    Ok(changed)
}

/// A new record: `{ since: now, devices: { <here>: [now, now] } }`.
pub fn fresh(here: &[String], now: i64) -> Value {
    let devices: Map<String, Value> = here
        .iter()
        .map(|m| (m.clone(), json!([now, now])))
        .collect();
    json!({ "since": now, "devices": devices })
}

/// Unexpired leases' MACs (`<expiry> <mac> <ip> <name> <clientid>`; an
/// expiry of 0 means none, so no evidence).
pub fn leases(text: &str, now: i64) -> Vec<String> {
    #[allow(clippy::cast_precision_loss, reason = "epoch seconds fit a double")]
    let now = now as f64;
    text.split('\n')
        .filter_map(|line| {
            let mut f = line.split(' ');
            let expiry = uc::number(Some(&json!(f.next().unwrap_or_default())));
            let mac = clean(f.next()?)?;
            (expiry > now).then_some(mac)
        })
        .collect()
}

/// The MACs of `nlbw -c json -g mac`'s rows.
///
/// # Errors
/// A row that isn't a list or an object throws, as in ucode.
pub fn counted(text: &str) -> Result<Vec<String>, Throw> {
    let Ok(d) = serde_json::from_str::<Value>(text) else {
        return Ok(Vec::new());
    };
    let Some(col) = d
        .get("columns")
        .and_then(Value::as_array)
        .and_then(|c| c.iter().position(|x| x == "mac"))
    else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for row in d
        .get("data")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if let Some(mac) = clean_value(Some(&ucode::index(row, col)?)) {
            out.push(mac);
        }
    }
    Ok(out)
}

/// DHCP host reservations' MACs (`dhcp` `host` sections; `mac` a list, or
/// several in one value split by spaces).
pub fn reserved(dhcp: Option<&Package>) -> Vec<String> {
    let Some(p) = dhcp else {
        return Vec::new();
    };
    p.of_type("host")
        .flat_map(|(_, h)| as_list(h.get("mac")))
        .filter_map(|m| clean(&m))
        .collect()
}

/// The devices of the inside networks (`milkflint_sys::zones`), from
/// `network.interface dump`.
pub fn inside_devices(dump: &Value, nets: &[String]) -> Vec<String> {
    dump.get("interface")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|i| {
            i.get("interface")
                .and_then(Value::as_str)
                .is_some_and(|n| nets.iter().any(|x| x == n))
        })
        .filter_map(|i| {
            i.get("l3_device")
                .and_then(Value::as_str)
                .filter(|d| !d.is_empty())
                .map(str::to_owned)
        })
        .collect()
}

/// Adds a MAC to a set kept in the order MACs came.
pub fn add(set: &mut Vec<String>, mac: String) {
    if !set.contains(&mac) {
        set.push(mac);
    }
}

/// Two records as one, for a record moved between the router's storage and
/// RAM onto one already there: the earlier `since`, every device, and for
/// one in both the earlier first sighting and the later last.
pub fn merge(mine: Value, theirs: &Value) -> Value {
    let mut out = mine;
    let num = |v: Option<&Value>| v.and_then(Value::as_f64);
    if let (Some(a), Some(b)) = (num(out.get("since")), num(theirs.get("since")))
        && b < a
        && let Some(since) = theirs.get("since")
        && let Some(slot) = out.get_mut("since")
    {
        *slot = since.clone();
    }
    let (Some(devices), Some(others)) = (
        out.get_mut("devices").and_then(Value::as_object_mut),
        theirs.get("devices").and_then(Value::as_object),
    ) else {
        return out;
    };
    for (m, e) in others {
        let Some(have) = devices.get_mut(m) else {
            drop(devices.insert(m.clone(), e.clone()));
            continue;
        };
        let (Some(h), Some(t)) = (have.as_array_mut(), e.as_array()) else {
            continue;
        };
        for (i, earlier) in [(0, true), (1, false)] {
            if let (Some(x), Some(y)) = (num(h.get(i)), num(t.get(i)))
                && (if earlier { y < x } else { y > x })
                && let (Some(slot), Some(v)) = (h.get_mut(i), t.get(i))
            {
                *slot = v.clone();
            }
        }
    }
    out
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

    const NOW: i64 = 1_800_000_000;

    #[test]
    fn two_records_merge() {
        let mine = json!({ "since": 200, "devices": {
            "aa:aa:aa:aa:aa:01": [300, 900],
            "aa:aa:aa:aa:aa:02": [250, 260],
        } });
        let theirs = json!({ "since": 100, "devices": {
            "aa:aa:aa:aa:aa:01": [150, 400],
            "aa:aa:aa:aa:aa:03": [120, 130],
        } });
        assert_eq!(
            merge(mine, &theirs),
            json!({ "since": 100, "devices": {
                "aa:aa:aa:aa:aa:01": [150, 900],
                "aa:aa:aa:aa:aa:02": [250, 260],
                "aa:aa:aa:aa:aa:03": [120, 130],
            } })
        );
        // what can't be told apart stays as it was
        let mine = json!({ "since": 5, "devices": { "x": { "1": 5 } } });
        let theirs = json!({ "since": 9, "devices": { "x": [1, 2] } });
        assert_eq!(merge(mine.clone(), &theirs), mine);
        assert_eq!(merge(mine.clone(), &json!({})), mine);
    }

    fn clocks(now: i64) -> Clocks {
        Clocks {
            now,
            wall: now,
            zone: Tz::parse("GMT0BST,M3.5.0/1,M10.5.0"),
        }
    }

    #[test]
    fn macs() {
        assert_eq!(
            clean("02:AA:00:00:00:0A").as_deref(),
            Some("02:aa:00:00:00:0a")
        );
        assert_eq!(clean("01:00:5e:00:00:fb"), None);
        assert_eq!(clean("00:00:00:00:00:00"), None);
        assert_eq!(clean("zz:aa:00:00:00:09"), None);
        assert_eq!(clean("02:aa:00:00:00:0"), None);
        assert_eq!(clean("02-aa-00-00-00-01"), None);
        assert_eq!(clean_value(Some(&json!(5))), None);
        assert_eq!(clean_value(None), None);
    }

    #[test]
    fn records() {
        assert!(record(Some(r#"{"since": 5, "devices": {}}"#)).is_some());
        assert!(record(Some(r#"{"since": 5.0, "devices": {}}"#)).is_none());
        assert!(record(Some(r#"{"since": 5, "devices": []}"#)).is_none());
        assert!(record(Some("not json {")).is_none());
        assert!(record(Some("")).is_none());
        assert!(record(None).is_none());
    }

    #[test]
    fn the_sweep_is_due_when() {
        let c = clocks(NOW);
        let st = json!({"since": NOW, "devices": {"02:aa:00:00:00:01": [NOW, NOW]}});
        assert_eq!(sweep_due(None, None, None, &c), Ok(true));
        assert_eq!(
            sweep_due(Some(&st), Some("02:aa:00:00:00:02"), Some("0"), &c),
            Ok(true)
        );
        let stamp = NOW.to_string();
        assert_eq!(
            sweep_due(Some(&st), Some("02:aa:00:00:00:01"), Some(&stamp), &c),
            Ok(false)
        );
        assert_eq!(
            sweep_due(Some(&st), None, Some(&(NOW - 3600).to_string()), &c),
            Ok(true)
        );
        // a stamp in the future: the clock went back
        assert_eq!(
            sweep_due(Some(&st), None, Some(&(NOW + 5).to_string()), &c),
            Ok(true)
        );
        // the device's last day was yesterday
        let old = json!({"since": NOW, "devices": {"02:aa:00:00:00:01": [NOW, NOW - 86_400]}});
        assert_eq!(
            sweep_due(Some(&old), Some("02:aa:00:00:00:01"), Some(&stamp), &c),
            Ok(true)
        );
        // an entry that's text: ucode throws
        let bad = json!({"since": NOW, "devices": {"02:aa:00:00:00:01": "x"}});
        assert_eq!(
            sweep_due(Some(&bad), Some("02:aa:00:00:00:01"), Some(&stamp), &c),
            Err(Throw)
        );
        // a garbled stamp: never due (NaN)
        assert_eq!(sweep_due(Some(&st), None, Some("x"), &c), Ok(false));
    }

    #[test]
    fn updates_once_a_day_and_drops_after_30() {
        let a = "02:aa:00:00:00:01".to_owned();
        let b = "02:aa:00:00:00:02".to_owned();
        let mut st = fresh(std::slice::from_ref(&a), NOW);
        assert_eq!(
            update(&mut st, std::slice::from_ref(&a), &clocks(NOW + 60)),
            Ok(false)
        );
        assert_eq!(
            update(&mut st, std::slice::from_ref(&a), &clocks(NOW + 86_400)),
            Ok(true)
        );
        assert_eq!(st["devices"][&a], json!([NOW, NOW + 86_400]));
        let late = NOW + 86_400 + 31 * 86_400;
        assert_eq!(
            update(&mut st, std::slice::from_ref(&b), &clocks(late)),
            Ok(true)
        );
        assert_eq!(st["devices"], json!({ b: [late, late] }));
        // order kept when one goes from the middle
        let mut st =
            json!({"since": 1, "devices": {"x1": [1, 1], "x2": [NOW, NOW], "x3": [1, NOW]}});
        assert_eq!(update(&mut st, &[], &clocks(NOW)), Ok(true));
        assert_eq!(
            milkflint_core::ucjson::to_string(&st),
            format!(
                "{{ \"since\": 1, \"devices\": {{ \"x2\": [ {NOW}, {NOW} ], \"x3\": [ 1, {NOW} ] }} }}"
            )
        );
        // a falsy entry is started again; one without a last day (`null`:
        // older than 30 days, to ucode) goes
        let mut st = json!({"since": 1, "devices": {"x1": 0, "x2": [NOW - 86_400, NOW - 86_400], "x3": [NOW]}});
        assert_eq!(
            update(
                &mut st,
                &["x1".into(), "x2".into(), "x3".into()],
                &clocks(NOW)
            ),
            Ok(true)
        );
        assert_eq!(
            st["devices"],
            json!({"x1": [NOW, NOW], "x2": [NOW - 86_400, NOW]})
        );
        // nothing to update
        assert_eq!(
            update(&mut json!({}), &["x1".into()], &clocks(NOW)),
            Ok(false)
        );
        // an object for an entry: its key "1"
        let mut st = json!({"since": 1, "devices": {"x1": {"1": NOW - 86_400}}});
        assert_eq!(update(&mut st, &["x1".into()], &clocks(NOW)), Ok(true));
        assert_eq!(st["devices"], json!({"x1": {"1": NOW}}));
        let mut bad = json!({"since": 1, "devices": {"x1": null}});
        assert_eq!(update(&mut bad, &[], &clocks(NOW)), Err(Throw));
    }

    /// Seen while the clock was a month ahead, and here now that it's right.
    #[test]
    fn a_device_last_seen_in_the_future() {
        let (a, b) = ("02:aa:00:00:00:01", "02:aa:00:00:00:02");
        let ahead = NOW + 30 * 86_400;
        let mut st = json!({"since": 1, "devices": {a: [NOW - 5, ahead], b: [ahead, ahead]}});
        let c = clocks(NOW);
        let stamp = NOW.to_string();
        let here = [a.to_owned(), b.to_owned()];
        assert_eq!(update(&mut st, &here, &c), Ok(true));
        assert_eq!(st["devices"], json!({a: [NOW - 5, NOW], b: [NOW, NOW]}));
        // so its next event asks for nothing
        assert_eq!(sweep_due(Some(&st), Some(a), Some(&stamp), &c), Ok(false));
    }

    #[test]
    fn local_days() {
        // 23:30 UTC on 2026-07-25 is the next day in London (BST)
        let c = clocks(1_785_020_400);
        let utc = Clocks {
            zone: Tz::utc(),
            ..c
        };
        assert_ne!(
            c.day(Some(&json!(1_785_020_400))),
            utc.day(Some(&json!(1_785_020_400)))
        );
        assert_eq!(
            c.day(Some(&json!("1785020400"))),
            c.day(Some(&json!(1_785_020_400)))
        );
        assert_eq!(c.day(Some(&json!("abc"))), c.day(Some(&json!(0))));
    }

    #[test]
    fn sources() {
        let l = format!(
            "{} 02:aa:00:00:00:04 192.168.1.250 quiet 01:x\n0 02:aa:00:00:00:05 x y z\n{} 02:aa:00:00:00:06 a b c\nbad\n",
            NOW + 3600,
            NOW - 1
        );
        assert_eq!(leases(&l, NOW), vec!["02:aa:00:00:00:04".to_owned()]);
        assert_eq!(
            counted(
                r#"{"columns":["mac","conns","rx_bytes"],"data":[["02:dd:00:00:00:21",1,5],["bad",1,1],{"0":"02:dd:00:00:00:22"}]}"#
            ),
            Ok(vec![
                "02:dd:00:00:00:21".to_owned(),
                "02:dd:00:00:00:22".to_owned()
            ])
        );
        assert_eq!(counted(r#"{"columns":["mac"],"data":["x"]}"#), Err(Throw));
        assert_eq!(counted("nope"), Ok(Vec::new()));
        assert_eq!(
            counted(r#"{"columns":["ip"],"data":[["x"]]}"#),
            Ok(Vec::new())
        );
        let dhcp = Package::parse(
            "dhcp",
            "config host\n\toption mac '02:dd:00:00:00:22 02:DD:00:00:00:23'\n\nconfig host\n\tlist mac '02:dd:00:00:00:24'\n\tlist mac 'bad'\n\nconfig dnsmasq\n\toption mac '02:dd:00:00:00:99'\n",
        )
        .unwrap();
        assert_eq!(
            reserved(Some(&dhcp)),
            [
                "02:dd:00:00:00:22",
                "02:dd:00:00:00:23",
                "02:dd:00:00:00:24"
            ]
        );
        let fw = Package::parse(
            "firewall",
            "config zone\n\toption name 'lan'\n\toption network 'lan'\n\nconfig zone\n\toption name 'wan'\n\tlist network 'wan'\n\tlist network 'wan6'\n\toption masq '1'\n\nconfig zone\n\toption name 'guest'\n\toption network 'guest  vpn'\n\nconfig zone\n\toption network 'off'\n\toption enabled '0'\n",
        )
        .unwrap();
        let nets = milkflint_sys::zones::inside_networks(Some(&fw));
        assert_eq!(nets, ["lan", "guest", "vpn"]);
        let dump = json!({"interface": [
            {"interface": "lan", "l3_device": "br-lan"},
            {"interface": "wan", "l3_device": "eth1"},
            {"interface": "guest"},
            {"interface": "vpn", "l3_device": "wg0"}
        ]});
        assert_eq!(inside_devices(&dump, &nets), ["br-lan", "wg0"]);
    }

    proptest! {
        #[test]
        fn untrusted_text_never_panics(s in ".{0,120}", n in any::<i64>()) {
            let _ = clean(&s);
            let _ = leases(&s, n);
            let _ = counted(&s);
            if let Some(mut r) = record(Some(&s)) {
                let c = clocks(n);
                let _ = sweep_due(Some(&r), Some("02:aa:00:00:00:01"), Some(&s), &c);
                let _ = update(&mut r, &["02:aa:00:00:00:01".to_owned()], &c);
            }
        }
    }
}
