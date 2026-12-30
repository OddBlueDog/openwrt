//! `milkflint.mode`: the mode and the switch, as `features/mode/rpcd.uc`
//! answered.

use std::ops::Deref;

use super::switch::lan_pools;
use milkflint_core::fs::FileLock;
use milkflint_sys::uci::{Cursor, Section, UciValue};
use milkflint_sys::{Cmd, Host, Runner, SystemRunner};
use milkflint_ubus::{ArgType, Bus, Call, HandlerError, NO_ARGS, Object, Policy};
use serde_json::{Map, Value, json};

use super::model::{
    self, DIR, LOCK, REQUEST, SAVED, STATE, SWITCHER, first, loosely_true, value_of,
};

fn serving(pool: &Section) -> bool {
    !matches!(pool.get_str("ignore"), Some("1" | "true" | "on" | "yes"))
        && pool.get_str("dhcpv4") != Some("disabled")
}

const SWITCH_POLICY: &Policy = &[
    ("mode", ArgType::String),
    ("proto", ArgType::String),
    ("ipaddr", ArgType::String),
    ("netmask", ArgType::String),
    ("gateway", ArgType::String),
    ("dns", ArgType::Array),
    ("bridge_offload", ArgType::Bool),
];

/// What the handlers work on: the router, or a test's.
#[derive(Debug)]
pub struct Env<R = SystemRunner>(pub Host<R>);

impl Env<SystemRunner> {
    pub fn system() -> Self {
        Self(Host::system())
    }
}

impl<R> Clone for Env<R> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<R> Deref for Env<R> {
    type Target = Host<R>;

    fn deref(&self) -> &Host<R> {
        &self.0
    }
}

impl<R: Runner> Env<R> {
    /// The switch's progress (`null` when there's none).
    pub fn state(&self) -> Value {
        self.root.read_json(STATE).unwrap_or(Value::Null)
    }

    /// `alive(pid)`: a whole-number pid whose command line has mode-switch.
    pub fn alive(&self, pid: Option<&Value>) -> bool {
        let Some(pid) = pid.and_then(Value::as_i64).filter(|&p| p > 0) else {
            return false;
        };
        self.root
            .read_bytes(format!("/proc/{pid}/cmdline"))
            .ok()
            .flatten()
            .is_some_and(|b| b.windows(11).any(|w| w == b"mode-switch"))
    }

    pub fn switching(&self, s: &Value) -> bool {
        // The worker records the outcome before removing its backup.
        // The watchdog can still be restoring it after the worker dies.
        // Neither interval is safe for a new request, whatever STATE says.
        if FileLock::held(&self.root.path(format!("{}/.complete", model::COPY))) {
            return true;
        }
        if s.get("state").and_then(Value::as_str) != Some("switching") {
            return false;
        }
        if self.alive(s.get("pid")) {
            return true;
        }
        // Grace window between writing initial state and mode-switch recording its PID.
        s.get("pid").is_none()
            && s.get("started").and_then(Value::as_i64).is_some_and(|at| {
                let age = self.now().saturating_sub(at);
                (0..=15).contains(&age)
            })
    }

    /// `glob('/etc/rc.d/S*<svc>')` found something.
    fn enabled(&self, svc: &str) -> bool {
        self.root
            .list("/etc/rc.d")
            .iter()
            .any(|n| n.len() > svc.len() && n.starts_with('S') && n.ends_with(svc))
    }

    /// An access point set up by hand: the LAN takes its address from
    /// another router and hands out none.
    fn handmade_ap(&self, c: &mut Cursor) -> bool {
        let proto = c.get("network", "lan", "proto");
        let proto = proto.as_ref().and_then(UciValue::as_str);
        let upstream = proto == Some("dhcp")
            || (proto == Some("static") && c.get("network", "lan", "gateway").is_some());
        upstream
            && (!self.enabled("dnsmasq")
                || lan_pools(c)
                    .iter()
                    .all(|p| !serving(p) || p.get_str("mf_ap_server") == Some("1")))
    }

    pub fn mode(&self, c: &mut Cursor) -> &'static str {
        let set = c.get("milkflint", "mode", "mode");
        if set.as_ref().and_then(UciValue::as_str) == Some("ap") || self.handmade_ap(c) {
            "ap"
        } else {
            "router"
        }
    }

    pub fn wan_port(&self, c: &mut Cursor) -> Option<String> {
        let board = self.root.read_json("/etc/board.json");
        // a board.json that doesn't read is `{}`: the config's device then
        let empty = Value::Object(Map::new());
        let dev = c.get("network", "wan", "device");
        model::wan_port(Some(board.as_ref().unwrap_or(&empty)), dev.as_ref())
    }

    /// `glob('/lib/modules/*/nf_flow_table_bridge.ko')` found something.
    fn bridge_offload_available(&self) -> bool {
        self.root.list("/lib/modules").iter().any(|d| {
            !d.starts_with('.')
                && self
                    .root
                    .exists(format!("/lib/modules/{d}/nf_flow_table_bridge.ko"))
        })
    }

    pub async fn status(&self, bus: &Bus) -> Value {
        let mut c = Cursor::new(self.root.clone());
        let m = self.mode(&mut c);
        let s = self.state();
        let defaults = c.of_type("firewall", "defaults").into_iter().next();
        let dns = match c.get("network", "lan", "dns") {
            Some(UciValue::List(l)) => json!(l),
            Some(UciValue::Single(v)) => json!(model::split_ws(&v)),
            None => json!([]),
        };
        let lan = json!({
            "proto": c.get("network", "lan", "proto").map_or_else(|| json!("static"), |v| v.to_ucode()),
            "ipaddr": first(c.get("network", "lan", "ipaddr").as_ref()),
            "netmask": value_of(c.get("network", "lan", "netmask").as_ref()),
            "gateway": value_of(c.get("network", "lan", "gateway").as_ref()),
            "dns": dns,
        });
        let lan_now = addressing(bus, "lan", true).await;
        let uplink = if m == "router" {
            addressing(bus, "wan", true).await
        } else {
            Value::Null
        };
        let router_address = if m == "ap" {
            let ip = first(c.get(SAVED, "network_lan", "ipaddr").as_ref());
            let ip = ip.as_str().unwrap_or("192.168.1.1");
            json!(ip.split('/').next().unwrap_or_default())
        } else {
            Value::Null
        };
        let set_mode = c.get("milkflint", "mode", "mode");
        let handmade = m == "ap" && set_mode.as_ref().and_then(UciValue::as_str) != Some("ap");
        json!({
            "now": self.now(),
            "mode": m,
            "handmade": handmade,
            "switching": self.switching(&s),
            "last": s,
            "wan_port": self.wan_port(&mut c),
            "lan": lan,
            "lan_now": lan_now,
            "uplink": uplink,
            "router_address": router_address,
            "firewall_defaults": defaults.as_ref().map(|d| d.name.clone()),
            "bridge_offload": defaults.as_ref().and_then(|d| d.get_str("flow_offloading_bridge")) == Some("1"),
            "bridge_offload_available": self.bridge_offload_available(),
            "vlan_networks": super::switch::blocking_networks(&mut c)
                .into_iter()
                .map(|(id, name)| json!({ "id": id, "name": name }))
                .collect::<Vec<_>>(),
        })
    }

    pub fn switch(&self, a: &Value) -> Value {
        let error = |e: &str| json!({ "error": e });
        let mut c = Cursor::new(self.root.clone());
        let target = a.get("mode").and_then(Value::as_str);
        // A separate action so a stale switch request can never become an edit.
        let editing = target == Some("address");
        let target = if editing { Some("ap") } else { target };
        let Some(target) = target.filter(|t| matches!(*t, "ap" | "router")) else {
            return error("invalid mode");
        };
        // Read the current mode and validate the settings only after
        // excluding another launch and any recovery still in progress.
        self.root.mkdir_all(DIR);
        let _lock = match FileLock::try_acquire(&self.root.path(LOCK)) {
            Ok(Some(lock)) => lock,
            Ok(None) => return error("busy"),
            Err(_) => return error("start"),
        };
        if self.switching(&self.state()) {
            return error("busy");
        }
        let current = self.mode(&mut c);
        if editing && current != "ap" {
            return error("not in access point mode");
        }
        if !editing && target == current {
            return error("already in that mode");
        }
        let pools = lan_pools(&mut c);
        if pools.len() > 1 || (pools.is_empty() && c.section_type("dhcp", "lan").is_some()) {
            return error(
                "Review the custom LAN DHCP sections in LuCI before changing mode or address.",
            );
        }
        let ips = model::as_list(c.get("network", "lan", "ipaddr").as_ref());
        if c.of_type("dhcp", "relay").iter().any(|s| {
            s.name != "mf_lan_relay"
                && ips
                    .iter()
                    .any(|ip| s.get_str("local_addr") == ip.split('/').next())
        }) {
            return error("Remove the custom LAN relay in LuCI before changing mode or address.");
        }
        let mut request = Map::new();
        drop(request.insert("mode".into(), json!(target)));
        if target == "ap" {
            let proto = a.get("proto").and_then(Value::as_str);
            let Some(proto) = proto.filter(|p| matches!(*p, "dhcp" | "static")) else {
                return error("invalid proto");
            };
            if editing {
                if ips.len() > 1 {
                    return error(
                        "This access point has multiple LAN addresses. Edit them in LuCI to preserve them.",
                    );
                }
                // without dnsmasq the default pool hands out nothing
                let server = self.enabled("dnsmasq") && pools.iter().any(serving);
                if server || c.section_type("dhcp", "mf_lan_relay").is_some() {
                    return error(
                        "Turn off the LAN DHCP server or relay before changing the access point address.",
                    );
                }
                drop(request.insert("address_only".into(), json!(true)));
            } else if self.enabled("mwan3")
                || c.get("mwan3", "globals", "enabled")
                    .as_ref()
                    .and_then(UciValue::as_str)
                    == Some("1")
            {
                return error("Turn off Multi-WAN before switching to access point mode.");
            } else if self.wan_port(&mut c).is_none() {
                return error("no WAN port");
            }
            if !editing && !super::switch::blocking_networks(&mut c).is_empty() {
                return error("VLAN networks are for router mode");
            }
            drop(request.insert("proto".into(), json!(proto)));
            let offload = a
                .get("bridge_offload")
                .is_some_and(|b| b == &Value::Bool(true));
            drop(request.insert("bridge_offload".into(), json!(offload)));
            if proto == "static" {
                if let Some(e) = model::static_error(a) {
                    return error(e);
                }
                for k in ["ipaddr", "netmask", "gateway", "dns"] {
                    drop(request.insert(k.into(), a.get(k).cloned().unwrap_or(Value::Null)));
                }
            }
        }
        let at = self.now();
        let st = json!({ "state": "switching", "target": target, "started": at });
        // its own process, which outlives this call (and this process)
        let started = self
            .root
            .write_json(REQUEST, &Value::Object(request), 0o644)
            .and_then(|()| self.root.write_json(STATE, &st, 0o644))
            .and_then(|()| self.runner.start(Cmd::new(SWITCHER)));
        if started.is_err() {
            self.root.remove(STATE);
            return error("start");
        }
        json!({ "started": true, "at": at, "seconds": model::wait_s(target) })
    }
}

/// An interface's IPv4 address and prefix, default gateway (and DNS
/// servers, for the page), as netifd has them now; null when netifd has no
/// such interface.
pub async fn addressing(bus: &Bus, iface: &str, with_dns: bool) -> Value {
    let Ok(st) = bus
        .call::<_, Value>(&format!("network.interface.{iface}"), "status", &json!({}))
        .await
    else {
        return Value::Null;
    };
    let a = st
        .get("ipv4-address")
        .and_then(|v| v.get(0))
        .cloned()
        .unwrap_or(Value::Null);
    let mut gateway = Value::Null;
    if let Some(routes) = st.get("route").and_then(Value::as_array) {
        for r in routes {
            let default = r.get("target").and_then(Value::as_str) == Some("0.0.0.0")
                && r.get("mask").and_then(Value::as_f64) == Some(0.0);
            if default {
                gateway = r.get("nexthop").cloned().unwrap_or(Value::Null);
            }
        }
    }
    let up = st.get("up").is_some_and(loosely_true);
    let ipaddr = a.get("address").cloned().unwrap_or(Value::Null);
    let prefix = a.get("mask").cloned().unwrap_or(Value::Null);
    if with_dns {
        let dns = st
            .get("dns-server")
            .cloned()
            .filter(|d| !d.is_null())
            .unwrap_or_else(|| json!([]));
        json!({ "up": up, "ipaddr": ipaddr, "prefix": prefix, "gateway": gateway, "dns": dns })
    } else {
        let proto = st.get("proto").cloned().unwrap_or(Value::Null);
        json!({ "up": up, "proto": proto, "ipaddr": ipaddr, "prefix": prefix, "gateway": gateway })
    }
}

/// `milkflint.mode` with an injectable environment (for tests).
pub fn objects_with<R: Runner + 'static>(env: Env<R>) -> Vec<Object> {
    let e_status = env.clone();
    let e_switch = env;
    vec![
        Object::new("milkflint.mode")
            .method("status", NO_ARGS, move |call: Call, (): ()| {
                let e = e_status.clone();
                async move { Ok::<_, HandlerError>(e.status(call.bus()).await) }
            })
            .method("switch", SWITCH_POLICY, move |_c: Call, args: Value| {
                let e = e_switch.clone();
                async move { Ok::<_, HandlerError>(e.switch(&args)) }
            }),
    ]
}

/// `milkflint.mode` against the router.
pub fn objects() -> Vec<Object> {
    objects_with(Env::system())
}

#[cfg(test)]
#[allow(
    clippy::indexing_slicing,
    clippy::shadow_unrelated,
    clippy::unwrap_used,
    reason = "tests"
)]
mod tests;
