//! The feature's call and the state file it reads: `milkflint.airtime
//! status`'s reply, and `/tmp/milkflint/airtime.json` as the service writes
//! it (ucode's `%J`, or `%.J` for `airtime once`), written as it's built.

use std::collections::VecDeque;

use milkflint_core::ucjson;
use serde::Serialize;
use serde_json::Value;

use super::num::Num;
use super::policy::{Band, Class};
use super::read::Phy;

/// `status`'s reply.
#[derive(Debug, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Status {
    /// Whether the service wrote a state in the last few seconds (and isn't
    /// idle with every band off).
    pub running: bool,
    /// The router's time, epoch seconds.
    pub now: u64,
    /// The radios as the service last saw them (none unless running).
    pub radios: Value,
}

/// JSON written as ucode writes it: `{ "a": 1 }` and `[ ]` (`%J`), or with
/// a line and a tab a level (`%.J`).
#[derive(Debug, Default)]
pub struct Json {
    out: String,
    pretty: bool,
    /// For each open object or array: whether nothing is in it yet.
    first: Vec<bool>,
}

impl Json {
    /// An empty writer.
    pub const fn new(pretty: bool) -> Self {
        Self {
            out: String::new(),
            pretty,
            first: Vec::new(),
        }
    }

    /// Starts again (keeping the room).
    pub fn clear(&mut self) {
        self.out.clear();
        self.first.clear();
    }

    /// What was written.
    pub fn as_str(&self) -> &str {
        &self.out
    }

    /// Whether it writes `%.J`.
    pub const fn pretty(&self) -> bool {
        self.pretty
    }

    /// Text written as it is (JSON this writer wrote before).
    pub fn raw(&mut self, text: &str) {
        self.out.push_str(text);
    }

    fn pad(&mut self, depth: usize) {
        if self.pretty {
            self.out.push('\n');
            for _ in 0..depth {
                self.out.push('\t');
            }
        } else {
            self.out.push(' ');
        }
    }

    fn sep(&mut self) {
        if let Some(first) = self.first.last_mut() {
            if *first {
                *first = false;
            } else {
                self.out.push(',');
            }
        }
        self.pad(self.first.len());
    }

    fn open(&mut self, c: char) {
        self.out.push(c);
        self.first.push(true);
    }

    fn close(&mut self, c: char) {
        self.first.truncate(self.first.len().saturating_sub(1));
        self.pad(self.first.len());
        self.out.push(c);
    }

    /// `{`.
    pub fn obj(&mut self) {
        self.open('{');
    }

    /// `}`.
    pub fn end_obj(&mut self) {
        self.close('}');
    }

    /// `[`.
    pub fn arr(&mut self) {
        self.open('[');
    }

    /// `]`.
    pub fn end_arr(&mut self) {
        self.close(']');
    }

    /// A key of the object open (`"k": `), for its value to follow.
    pub fn key(&mut self, k: &str) -> &mut Self {
        self.sep();
        ucjson::write_str(&mut self.out, k);
        self.out.push_str(": ");
        self
    }

    /// The next item of the array open, to follow.
    pub fn item(&mut self) {
        self.sep();
    }

    /// A number.
    pub fn num(&mut self, n: Num) {
        n.write_json(&mut self.out);
    }

    /// An integer.
    pub fn int(&mut self, i: i64) {
        self.num(Num::Int(i));
    }

    /// An integer, or `null`.
    pub fn opt_int(&mut self, i: Option<i64>) {
        self.num(i.map_or(Num::Null, Num::Int));
    }

    /// A double.
    pub fn dbl(&mut self, d: f64) {
        self.num(Num::Dbl(d));
    }

    /// A double, or `null`.
    pub fn opt_dbl(&mut self, d: Option<f64>) {
        self.num(d.map_or(Num::Null, Num::Dbl));
    }

    /// `true` or `false`.
    pub fn bool(&mut self, b: bool) {
        self.out.push_str(if b { "true" } else { "false" });
    }

    /// `null`.
    pub fn null(&mut self) {
        self.out.push_str("null");
    }

    /// A string.
    pub fn str(&mut self, s: &str) {
        ucjson::write_str(&mut self.out, s);
    }

    /// A string, or `null`.
    pub fn opt_str(&mut self, s: Option<&str>) {
        match s {
            Some(s) => self.str(s),
            None => self.null(),
        }
    }

    /// A JSON value.
    pub fn value(&mut self, v: &Value) {
        match v {
            Value::Null => self.null(),
            Value::Bool(b) => self.bool(*b),
            Value::Number(_) => self.num(Num::of(v)),
            Value::String(s) => self.str(s),
            Value::Array(items) => {
                self.arr();
                for i in items {
                    self.item();
                    self.value(i);
                }
                self.end_arr();
            }
            Value::Object(map) => {
                self.obj();
                for (k, i) in map {
                    self.key(k).value(i);
                }
                self.end_obj();
            }
        }
    }
}

/// A second of a radio's history: the air each class's devices took, and
/// what other networks and noise took (where the channel was read).
#[derive(Debug, Clone, PartialEq)]
pub struct Sec {
    /// Epoch seconds.
    pub t: Num,
    /// Each class's air, 0..1.
    pub full: Num,
    /// See `full`.
    pub slow: Num,
    /// See `full`.
    pub weak: Num,
    /// See `full`.
    pub lost: Num,
    /// Other networks and noise, 0..1.
    pub other: Option<f64>,
    /// As `%J` writes it, kept: each second is written every second for a
    /// minute.
    pub compact: String,
}

impl Sec {
    /// A second, with its text.
    pub fn new(t: Num, by_class: [Num; 4], other: Option<f64>) -> Self {
        let [full, slow, weak, lost] = by_class;
        let mut sec = Self {
            t,
            full,
            slow,
            weak,
            lost,
            other,
            compact: String::new(),
        };
        let mut j = Json::new(false);
        sec.write(&mut j);
        sec.compact = j.out;
        sec
    }

    fn write(&self, j: &mut Json) {
        j.obj();
        j.key("t").num(self.t);
        j.key("full").num(self.full);
        j.key("slow").num(self.slow);
        j.key("weak").num(self.weak);
        j.key("lost").num(self.lost);
        j.key("other").opt_dbl(self.other);
        j.end_obj();
    }
}

/// A device as the page reads it.
#[derive(Debug, Clone, PartialEq)]
pub struct Device {
    /// Its address.
    pub mac: Value,
    /// From its lease or reservation.
    pub name: Value,
    /// The access point's interface.
    pub dev: String,
    /// That network's name.
    pub ssid: Value,
    /// dBm.
    pub signal: Value,
    /// The rate its link is judged by, Mbit/s.
    pub rate: Num,
    /// The rate it sends at.
    pub rx_rate: Value,
    /// Share of its frames through.
    pub delivery: f64,
    /// `rate * delivery`.
    pub useful: f64,
    /// Its class.
    pub class: Class,
    /// Why it's held back.
    pub reason: Option<&'static str>,
    /// The kernel's weight for it.
    pub weight: Num,
    /// Its queue allowance narrowed.
    pub narrowed: bool,
    /// Tries per frame (0: the driver's own).
    pub tries: Num,
    /// The policy would pace it.
    pub paced: bool,
    /// Its part of the time, thousandths (0: not paced).
    pub pace: Num,
    /// The part of the last second it was held back.
    pub held: Num,
    /// Auto: its share of the air, thousandths.
    pub aim: i64,
    /// Auto: its trim.
    pub trim: f64,
    /// The part of the last second the router sent to it.
    pub air_tx: Num,
    /// ... and it sent.
    pub air_rx: Num,
    /// Mbit/s to it in the last second.
    pub tx_mbit: Num,
    /// ... and from it.
    pub rx_mbit: Num,
    /// The part of the last second it dozed.
    pub asleep: Num,
    /// How the router sends to it.
    pub tx_phy: Option<Phy>,
    /// How it sends to the router.
    pub rx_phy: Option<Phy>,
    /// Each antenna's signal.
    pub chains: Value,
    /// Seconds connected.
    pub connected: Value,
}

fn write_phy(j: &mut Json, p: Option<&Phy>) {
    let Some(p) = p else {
        j.null();
        return;
    };
    j.obj();
    j.key("rate").num(p.rate);
    j.key("mhz").int(p.mhz);
    if let Some((kind, mcs, nss)) = &p.kind {
        j.key(kind).bool(true);
        j.key("mcs").value(mcs);
        j.key("nss").value(nss);
    }
    j.end_obj();
}

impl Device {
    fn write(&self, j: &mut Json) {
        j.obj();
        j.key("mac").value(&self.mac);
        j.key("name").value(&self.name);
        j.key("dev").str(&self.dev);
        j.key("ssid").value(&self.ssid);
        j.key("signal").value(&self.signal);
        j.key("rate").num(self.rate);
        j.key("rx_rate").value(&self.rx_rate);
        j.key("delivery").dbl(self.delivery);
        j.key("useful").dbl(self.useful);
        j.key("class").str(self.class.name());
        j.key("reason").opt_str(self.reason);
        j.key("weight").num(self.weight);
        j.key("narrowed").bool(self.narrowed);
        j.key("tries").num(self.tries);
        j.key("paced").bool(self.paced);
        j.key("pace").num(self.pace);
        j.key("held").num(self.held);
        j.key("aim").int(self.aim);
        j.key("trim").dbl(self.trim);
        j.key("air_tx").num(self.air_tx);
        j.key("air_rx").num(self.air_rx);
        j.key("tx_mbit").num(self.tx_mbit);
        j.key("rx_mbit").num(self.rx_mbit);
        j.key("asleep").num(self.asleep);
        write_phy(j.key("tx_phy"), self.tx_phy.as_ref());
        write_phy(j.key("rx_phy"), self.rx_phy.as_ref());
        j.key("chains").value(&self.chains);
        j.key("connected").value(&self.connected);
        j.end_obj();
    }
}

/// A radio as the page reads it (its history is the radio's own, written
/// beside it).
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    /// Its phy.
    pub phy: String,
    /// Its wifi-device section.
    pub radio: Value,
    /// Its band.
    pub band: Band,
    /// Its channel, as hostapd says.
    pub channel: Value,
    /// The policy is applied on its band.
    pub on: bool,
    /// The driver shares the air by weight.
    pub weights: bool,
    /// The driver can pace a device.
    pub pacing: bool,
    /// The band's rates: full, pace, weak.
    pub rates: [Num; 3],
    /// The band's goals: slow, weak, lost.
    pub goals: [Num; 3],
    /// Its devices.
    pub devices: Vec<Device>,
    /// Its channel's width, MHz.
    pub width: Option<i64>,
    /// The 20 MHz channels it takes up.
    pub channels: Vec<Num>,
    /// How busy the channel was.
    pub busy: Option<Num>,
    /// The noise there, dBm.
    pub noise: Value,
    /// The auto shares' strength.
    pub auto: Option<&'static str>,
    /// With auto: devices not paced that wanted the air.
    pub competing: Option<i64>,
    /// The part of `busy` other networks and noise took.
    pub other: Option<f64>,
}

impl Row {
    /// Writes the row, with `history`.
    pub fn write(&self, j: &mut Json, history: &VecDeque<Sec>) {
        j.obj();
        j.key("phy").str(&self.phy);
        j.key("radio").value(&self.radio);
        j.key("band").str(self.band.name());
        j.key("channel").value(&self.channel);
        j.key("on").bool(self.on);
        j.key("weights").bool(self.weights);
        j.key("pacing").bool(self.pacing);
        let [full, pace, weak] = self.rates;
        j.key("rates").obj();
        j.key("full").num(full);
        j.key("pace").num(pace);
        j.key("weak").num(weak);
        j.end_obj();
        let [slow, weak_goal, lost] = self.goals;
        j.key("goals").obj();
        j.key("slow").num(slow);
        j.key("weak").num(weak_goal);
        j.key("lost").num(lost);
        j.end_obj();
        j.key("devices").arr();
        for d in &self.devices {
            j.item();
            d.write(j);
        }
        j.end_arr();
        j.key("width").opt_int(self.width);
        j.key("channels").arr();
        for c in &self.channels {
            j.item();
            j.num(*c);
        }
        j.end_arr();
        j.key("busy").num(self.busy.unwrap_or(Num::Null));
        j.key("noise").value(&self.noise);
        j.key("auto").opt_str(self.auto);
        j.key("competing").opt_int(self.competing);
        j.key("other").opt_dbl(self.other);
        j.key("history").arr();
        for s in history {
            j.item();
            if j.pretty() {
                s.write(j);
            } else {
                j.raw(&s.compact);
            }
        }
        j.end_arr();
        j.end_obj();
    }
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
    use serde_json::json;

    #[test]
    fn json_as_ucode_writes_it() {
        let v = json!({ "a": [], "b": {}, "c": [1, { "d": 2, "e": [3.5, null] }], "f": "x \"q\"\n", "g": true, "h": 45.0 });
        // %.J, as ucode 2026.01.16 printed this in the VM
        let mut j = Json::new(true);
        j.value(&v);
        assert_eq!(
            j.as_str(),
            "{\n\t\"a\": [\n\t],\n\t\"b\": {\n\t},\n\t\"c\": [\n\t\t1,\n\t\t{\n\t\t\t\"d\": 2,\n\t\t\t\"e\": [\n\t\t\t\t3.5,\n\t\t\t\tnull\n\t\t\t]\n\t\t}\n\t],\n\t\"f\": \"x \\\"q\\\"\\n\",\n\t\"g\": true,\n\t\"h\": 45.0\n}"
        );
        let mut j = Json::new(true);
        j.arr();
        j.end_arr();
        assert_eq!(j.as_str(), "[\n]");
        // %J
        let mut j = Json::new(false);
        j.value(&v);
        assert_eq!(j.as_str(), ucjson::to_string(&v));
        j.clear();
        j.obj();
        j.key("t").opt_int(None);
        j.key("o").opt_dbl(Some(0.5));
        j.end_obj();
        assert_eq!(j.as_str(), "{ \"t\": null, \"o\": 0.5 }");
    }

    #[test]
    fn a_second_of_history_written_once() {
        let s = Sec::new(
            Num::Int(1000),
            [Num::ZERO, Num::Dbl(0.2), Num::Dbl(0.35), Num::ZERO],
            Some(0.07),
        );
        assert_eq!(
            s.compact,
            "{ \"t\": 1000, \"full\": 0, \"slow\": 0.2, \"weak\": 0.35, \"lost\": 0, \"other\": 0.07 }"
        );
        let mut j = Json::new(true);
        s.write(&mut j);
        assert!(
            j.as_str()
                .starts_with("{\n\t\"t\": 1000,\n\t\"full\": 0,\n")
        );
    }
}
