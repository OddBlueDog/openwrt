//! What a run is measured against: Smart Queue, the firewall, the Wi-Fi and
//! the rest, as configured.

use milkflint_core::uc;
use milkflint_sys::Runner;
use milkflint_sys::uci::{Package, Section, UciValue};
use serde_json::{Map, Value, json};

use super::Ctx;
use crate::uv;

fn plus(v: Option<&UciValue>) -> Value {
    match v {
        None => Value::from(0),
        Some(UciValue::Single(s)) => uc::to_number(s).to_json().unwrap_or(Value::Null),
        Some(UciValue::List(_)) => Value::Null,
    }
}

fn opt(s: &Section, k: &str) -> Value {
    s.get(k).map_or(Value::Null, UciValue::to_ucode)
}

impl<R: Runner> Ctx<'_, R> {
    pub(super) fn shaper(&mut self, t: f64) -> Value {
        if t - self.s.shaper_at < 30000.0 {
            return self.s.shaper.clone();
        }
        self.s.shaper_at = t;
        self.s.shaper = Value::Null;
        if let Some(sqm) = self.env.host.uci("sqm") {
            for (_, s) in sqm.of_type("queue") {
                if self.s.shaper.is_null() && s.get_str("enabled") == Some("1") {
                    self.s.shaper = json!({
                        "interface": opt(s, "interface"), "down_kbit": plus(s.get("download")),
                        "up_kbit": plus(s.get("upload")), "qdisc": opt(s, "qdisc"),
                    });
                }
            }
        }
        self.s.shaper.clone()
    }

    /// What a run is measured against, as configured.
    pub(super) fn settings(&self) -> Value {
        let load = |p: &str| self.env.host.uci(p);
        let get = |p: &Option<Package>, s: &str, o: &str| {
            p.as_ref()
                .and_then(|p| p.get(s, o))
                .map_or(Value::Null, UciValue::to_ucode)
        };
        let milkflint = load("milkflint");
        let mut sqm = Vec::new();
        if let Some(p) = load("sqm") {
            for (_, s) in p.of_type("queue") {
                sqm.push(json!({
                    "interface": opt(s, "interface"), "enabled": opt(s, "enabled"),
                    "download": plus(s.get("download")), "upload": plus(s.get("upload")),
                    "qdisc": opt(s, "qdisc"), "script": opt(s, "script"), "use_mq": opt(s, "use_mq"),
                    "linklayer": opt(s, "linklayer"), "overhead": opt(s, "overhead"),
                }));
            }
        }
        let mut firewall = json!({});
        if let Some(p) = load("firewall") {
            for (_, s) in p.of_type("defaults") {
                firewall = json!({
                    "flow_offloading": opt(s, "flow_offloading"),
                    "flow_offloading_hw": opt(s, "flow_offloading_hw"),
                    "flow_offloading_bridge": opt(s, "flow_offloading_bridge"),
                });
            }
        }
        let mut wifi = Vec::new();
        if let Some(p) = load("wireless") {
            for (_, s) in p.of_type("wifi-device") {
                wifi.push(json!({
                    "radio": s.name, "band": opt(s, "band"), "channel": opt(s, "channel"),
                    "htmode": opt(s, "htmode"), "disabled": opt(s, "disabled"),
                }));
            }
        }
        let mut out = Map::new();
        uv::set(&mut out, "sqm", Value::Array(sqm));
        uv::set(&mut out, "firewall", firewall);
        uv::set(&mut out, "wifi", Value::Array(wifi));
        uv::set(&mut out, "dns", get(&milkflint, "dns", "mode"));
        let release = self.root().read_or_empty("/etc/openwrt_release");
        let banip = load("banip");
        let enabled = get(&banip, "global", "ban_enabled");
        if !enabled.is_null() {
            let feeds = get(&banip, "global", "ban_feed");
            let feeds = match feeds {
                Value::Array(_) => feeds,
                Value::String(s) if !s.is_empty() => {
                    Value::Array(s.split(' ').map(Value::from).collect())
                }
                _ => Value::Array(Vec::new()),
            };
            uv::set(
                &mut out,
                "banip",
                json!({ "enabled": enabled, "feeds": feeds }),
            );
        }
        let firmware = release
            .split_once("DISTRIB_DESCRIPTION='")
            .and_then(|(_, rest)| rest.split_once('\''))
            .map_or(Value::Null, |(v, _)| Value::from(v));
        uv::set(&mut out, "firmware", firmware);
        let model_text = self.root().read_or_empty("/tmp/sysinfo/model");
        let model = uv::trim(&model_text);
        uv::set(
            &mut out,
            "model",
            if model.is_empty() {
                Value::Null
            } else {
                Value::from(model)
            },
        );
        Value::Object(out)
    }
}
