//! Feature "mesh": `milkflint.mesh`, live 802.11s status from mesh11sd (v7
//! JSON) with each peer's signal from `iw dev <iface> station dump`.
//!
//! `/etc/init.d/mesh11sd` is kept stopped and disabled whenever mesh is
//! off. Replaces `features/mesh/rpcd.uc`.
//!
//! One difference on purpose: the plugin's number and signal patterns used
//! `(?:…)`, which musl's regex doesn't have, so its `status` threw whenever
//! a peer's value came as text or `iw` listed a station (the Mesh page then
//! showed nothing). Here they read as the plugin meant: an optional
//! fraction, and an optional ` avg`.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use milkflint_core::uc;
use milkflint_sys::uci::Uci;
use milkflint_sys::{Cmd, Root, Runner, SystemRunner};
use milkflint_ubus::{Bus, Call, HandlerError, NO_ARGS, Object};
use serde::Serialize;
use serde_json::{Number, Value, json};

use crate::pkgdb;
use crate::roaming::{on, service_running};

const MESH_BIN: &str = "/usr/sbin/mesh11sd";
const MESH_INIT: &str = "/etc/init.d/mesh11sd";

/// A safe network interface name (no path traversal or leading `-`).
pub fn valid_iface(name: &str) -> bool {
    milkflint_core::names::is_device_name(name)
}

/// A regex `\s`: C's `isspace`.
const fn space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r')
}

/// A regex word character, for `\b`.
const fn word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// A number, or text that is one (`-?\d+(\.\d+)?`, trimmed); `None` for
/// anything else.
pub fn to_num(v: Option<&Value>) -> Option<Value> {
    match v? {
        n @ Value::Number(_) => Some(n.clone()),
        Value::String(s) => {
            let t = uc::trim(s);
            let body = t.strip_prefix('-').unwrap_or(t);
            let (whole, frac) = body
                .split_once('.')
                .map_or((body, None), |(w, f)| (w, Some(f)));
            let digits = |d: &str| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit());
            (digits(whole) && frac.is_none_or(digits))
                .then(|| uc::to_number(t).to_json())
                .flatten()
        }
        _ => None,
    }
}

/// `^Station\s+([0-9a-fA-F:]{17})\b`: the station's address, lower case.
fn station_line(line: &str) -> Option<String> {
    let rest = line.strip_prefix("Station")?.as_bytes();
    let gap = rest.iter().take_while(|b| space(**b)).count();
    if gap == 0 {
        return None;
    }
    let mac = rest.get(gap..gap.saturating_add(17))?;
    let mac_str = std::str::from_utf8(mac).ok()?;
    if !milkflint_core::names::is_mac(mac_str) {
        return None;
    }
    let last = mac.last().copied().is_some_and(word);
    let next = rest.get(gap.saturating_add(17)).copied().is_some_and(word);
    (last != next).then(|| mac_str.to_ascii_lowercase())
}

/// `^\s+signal(\s+avg)?:\s*(-?\d+)\b`: the signal in dBm.
fn signal_line(line: &str) -> Option<i64> {
    let b = line.as_bytes();
    let lead = b.iter().take_while(|c| space(**c)).count();
    if lead == 0 {
        return None;
    }
    let mut rest = b.get(lead..)?.strip_prefix(b"signal")?;
    let gap = rest.iter().take_while(|c| space(**c)).count();
    if gap > 0 && rest.get(gap..).is_some_and(|r| r.starts_with(b"avg")) {
        rest = rest.get(gap.saturating_add(3)..)?;
    }
    let rest = rest.strip_prefix(b":")?;
    let rest = rest.get(rest.iter().take_while(|c| space(**c)).count()..)?;
    let (neg, digits) = rest.strip_prefix(b"-").map_or((false, rest), |d| (true, d));
    let n = digits.iter().take_while(|c| c.is_ascii_digit()).count();
    if n == 0 || digits.get(n).copied().is_some_and(word) {
        return None;
    }
    let text = String::from_utf8_lossy(digits.get(..n)?).into_owned();
    let v = uc::to_number(&text).as_i64()?;
    Some(if neg { v.saturating_neg() } else { v })
}

/// The live signal per peer address from `iw … station dump`: the first
/// `signal` (or `signal avg`) line under each `Station` line.
pub fn station_signals(dump: &str) -> HashMap<String, i64> {
    let mut out = HashMap::new();
    let mut mac: Option<String> = None;
    for line in dump.split('\n') {
        if let Some(m) = station_line(line) {
            mac = Some(m);
            continue;
        }
        if let (Some(m), Some(sig)) = (&mac, signal_line(line)) {
            let _: &mut i64 = out.entry(m.clone()).or_insert(sig);
        }
    }
    out
}

/// mesh11sd's interfaces: `mesh_interfaces`, else `interfaces`.
fn interfaces(st: Option<&Value>) -> Option<&serde_json::Map<String, Value>> {
    let st = st?;
    st.get("mesh_interfaces")
        .filter(|v| !v.is_null())
        .or_else(|| st.get("interfaces"))
        .and_then(Value::as_object)
}

/// A peer node in `milkflint.mesh status`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MeshPeer {
    pub mac: String,
    pub iface: String,
    pub next_hop: Option<String>,
    pub hop_count: Option<Number>,
    pub metric: Option<Number>,
    pub signal: Option<Number>,
}

/// The local node summary in `milkflint.mesh status`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MeshLocal {
    pub version: Option<String>,
    pub node_type: Option<String>,
    pub portal_detect: String,
    pub auto_config: String,
    pub mesh_id: Option<String>,
    pub band: Option<String>,
    pub iface: Option<String>,
    pub channel: Option<String>,
    pub active_portal: Option<String>,
}

/// Reply of `milkflint.mesh status`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MeshStatus {
    pub installed: bool,
    pub running: bool,
    pub wpad_mesh: Option<bool>,
    pub local: MeshLocal,
    pub peers: Vec<MeshPeer>,
}

/// Reply of `milkflint.mesh sync`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MeshSync {
    pub synced: bool,
    pub enabled: bool,
}

fn to_json_num(v: Option<&Value>) -> Option<Number> {
    match to_num(v)? {
        Value::Number(n) => Some(n),
        _ => None,
    }
}

/// The peers in mesh11sd's status, each with its signal (mesh11sd's, else
/// the station dump's of its interface, from `signals`).
pub fn peers<S: std::hash::BuildHasher>(
    st: Option<&Value>,
    signals: &dyn Fn(&str) -> HashMap<String, i64, S>,
) -> Vec<MeshPeer> {
    let mut out = Vec::new();
    for (ifname, info) in interfaces(st).into_iter().flatten() {
        if !info.is_object() {
            continue;
        }
        let sigs = signals(ifname);
        let list = info
            .get("peers")
            .filter(|v| !v.is_null())
            .or_else(|| info.get("mesh_paths"))
            .and_then(Value::as_object);
        for (mac, p) in list.into_iter().flatten() {
            if !p.is_object() {
                continue;
            }
            let norm = mac.to_ascii_lowercase();
            let first =
                |keys: &[&str]| keys.iter().find_map(|k| p.get(*k).filter(|v| !v.is_null()));
            let signal =
                to_json_num(p.get("signal")).or_else(|| sigs.get(&norm).map(|s| Number::from(*s)));
            out.push(MeshPeer {
                mac: norm,
                iface: ifname.clone(),
                next_hop: p
                    .get("next_hop")
                    .and_then(Value::as_str)
                    .filter(|h| !h.is_empty())
                    .map(str::to_ascii_lowercase),
                hop_count: to_json_num(p.get("hop_count")),
                metric: to_json_num(first(&["airtime_metric", "mpath_metric", "metric"])),
                signal,
            });
        }
    }
    out
}

/// This node: mesh11sd's version and node type, the first interface's
/// channel and portal, and the setup from uci.
pub fn local(st: Option<&Value>, mesh11sd: Option<&milkflint_sys::uci::Package>) -> MeshLocal {
    let setup = st.and_then(|s| s.get("setup")).filter(|s| s.is_object());
    let text = |k: &str| {
        setup
            .and_then(|s| s.get(k))
            .and_then(Value::as_str)
            .filter(|v| !v.is_empty())
            .map(str::to_owned)
    };
    let first = interfaces(st).and_then(|i| i.iter().find(|(_, info)| info.is_object()));
    let channel = first.and_then(|(_, info)| {
        info.get("channel")
            .filter(|c| !c.is_null())
            .map(|c| uc::template(Some(c)))
            .filter(|c| !c.is_empty())
    });
    let portal = first.and_then(|(_, info)| {
        info.get("active_portal")
            .and_then(Value::as_str)
            .filter(|p| !p.is_empty())
            .map(str::to_ascii_lowercase)
    });
    let opt = |o: &str| {
        mesh11sd
            .and_then(|p| p.get_str("setup", o))
            .map(str::to_owned)
    };
    MeshLocal {
        version: text("version"),
        node_type: text("node_type"),
        portal_detect: opt("portal_detect").unwrap_or_else(|| "1".to_owned()),
        auto_config: opt("auto_config").unwrap_or_else(|| "0".to_owned()),
        mesh_id: opt("auto_mesh_id"),
        band: opt("auto_mesh_band"),
        iface: first.map(|(name, _)| name.clone()),
        channel,
        active_portal: portal,
    }
}

#[derive(Debug)]
struct Mesh<R> {
    root: Root,
    runner: R,
}

impl<R: Runner> Mesh<R> {
    fn installed(&self) -> bool {
        self.root.is_executable(MESH_BIN) && self.root.is_executable(MESH_INIT)
    }

    fn config(&self) -> Option<milkflint_sys::uci::Package> {
        Uci::new(self.root.clone()).load("mesh11sd").ok().flatten()
    }

    /// mesh11sd's status: its ubus object if a build has one, else its
    /// command's JSON.
    async fn status_json(&self, bus: &Bus) -> Option<Value> {
        let st: Option<Value> = bus.call("mesh11sd", "status", &json!({})).await.ok();
        if st.as_ref().is_some_and(Value::is_object) {
            return st;
        }
        let out = self
            .runner
            .run(
                Cmd::new(MESH_BIN)
                    .arg("status")
                    .timeout(Duration::from_secs(25)),
            )
            .await
            .ok()?;
        let text = out.stdout_text();
        let text = uc::trim(&text);
        if text.is_empty() {
            return None;
        }
        serde_json::from_str::<Value>(text)
            .ok()
            .filter(Value::is_object)
    }

    async fn station_dump(&self, ifname: &str) -> String {
        if !valid_iface(ifname) {
            return String::new();
        }
        let cmd = Cmd::new("/usr/sbin/iw")
            .args(["dev", ifname, "station", "dump"])
            .timeout(Duration::from_secs(10));
        self.runner
            .run(cmd)
            .await
            .map_or_else(|_| String::new(), |o| o.stdout_text())
    }

    async fn status(&self, bus: &Bus) -> MeshStatus {
        let installed = self.installed();
        let running = installed && service_running(bus, "mesh11sd").await;
        // mesh11sd's status is a heavy shell probe: not while it's off
        let st = if running {
            self.status_json(bus).await
        } else {
            None
        };
        let mut dumps = HashMap::new();
        for ifname in interfaces(st.as_ref()).into_iter().flat_map(|i| i.keys()) {
            let _: Option<String> = dumps.insert(ifname.clone(), self.station_dump(ifname).await);
        }
        let signals = |ifname: &str| {
            dumps
                .get(ifname)
                .map_or_else(HashMap::new, |d| station_signals(d))
        };
        let config = self.config();
        MeshStatus {
            installed,
            running,
            wpad_mesh: pkgdb::full_wpad(&self.root, false),
            local: local(st.as_ref(), config.as_ref()),
            peers: peers(st.as_ref(), &signals),
        }
    }

    async fn init(&self, action: &str) {
        let cmd = Cmd::new(MESH_INIT)
            .arg(action)
            .timeout(Duration::from_secs(50));
        let _: Option<_> = self.runner.run(cmd).await.ok();
    }

    /// Keeps mesh11sd enabled and running only when it is on, stopped and
    /// disabled when off.
    async fn sync(&self, bus: &Bus) -> MeshSync {
        let enabled = on(self
            .config()
            .as_ref()
            .and_then(|p| p.get_str("setup", "enabled")));
        if self.installed() {
            if enabled {
                self.init("enable").await;
                self.init("restart").await;
            } else {
                // its stop runs `uci revert` on wireless, network and dhcp
                // even when it isn't running: only a running one is stopped
                if service_running(bus, "mesh11sd").await {
                    self.init("stop").await;
                }
                self.init("disable").await;
            }
        }
        MeshSync {
            synced: true,
            enabled,
        }
    }
}

/// `milkflint.mesh`.
pub fn objects_with<R: Runner + 'static>(root: Root, runner: R) -> Vec<Object> {
    let mesh = Arc::new(Mesh { root, runner });
    vec![
        Object::new("milkflint.mesh")
            .method_on_with_timeout(&mesh, "status", NO_ARGS, Duration::from_secs(60), |m, call: Call, ()| async move {
                Ok::<_, HandlerError>(m.status(call.bus()).await)
            })
            .method_on_with_timeout(&mesh, "sync", NO_ARGS, Duration::from_secs(120), |m, call: Call, ()| async move {
                Ok::<_, HandlerError>(m.sync(call.bus()).await)
            }),
    ]
}

/// The feature's objects, on the router.
pub fn objects() -> Vec<Object> {
    objects_with(Root::system(), SystemRunner)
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
    use milkflint_sys::uci::Package;
    use proptest::prelude::*;

    const DUMP: &str = "Station 02:00:00:00:01:00 (on mesh0)\n\tinactive time:\t10 ms\n\tsignal:  \t-40 [-40] dBm\n\tsignal avg:\t-42 [-42] dBm\nStation 02:00:00:00:02:00 (on mesh0)\n\tsignal avg:\t-55 dBm\n\tsignal:\t-50 dBm\nStation 02:00:00:00:03:0X\n\tsignal: -1 dBm\n";

    #[test]
    fn numbers() {
        assert_eq!(to_num(Some(&json!(" -12.5 "))), Some(json!(-12.5)));
        assert_eq!(to_num(Some(&json!("7"))), Some(json!(7)));
        assert_eq!(to_num(Some(&json!(3))), Some(json!(3)));
        for bad in [
            json!("7."),
            json!("x"),
            json!("1e3"),
            json!(""),
            json!(true),
            json!(null),
        ] {
            assert_eq!(to_num(Some(&bad)), None, "{bad}");
        }
    }

    #[test]
    fn signals() {
        let s = station_signals(DUMP);
        assert_eq!(s.get("02:00:00:00:01:00"), Some(&-40));
        assert_eq!(
            s.get("02:00:00:00:02:00"),
            Some(&-55),
            "the first signal line counts"
        );
        assert_eq!(
            s.len(),
            2,
            "a bad address line is no station, its lines go to the one before"
        );
        assert_eq!(signal_line("\tsignal: -42dBm"), None);
        assert_eq!(signal_line("signal: -42"), None);
        assert_eq!(station_line("Station 02:00:00:00:01:00x"), None);
    }

    #[test]
    fn peers_and_local() {
        let st = json!({
            "setup": { "version": "7.1.0", "node_type": "" },
            "mesh_interfaces": {
                "mesh0": { "channel": 36.0, "active_portal": "02:00:00:00:0A:00",
                           "peers": { "02:00:00:00:01:00": { "next_hop": "02:00:00:00:01:00", "hop_count": "1", "airtime_metric": 120 },
                                      "02:00:00:00:02:00": { "signal": "-61", "metric": "x" },
                                      "junk": 5 } },
                "mesh1": 7
            }
        });
        let p = peers(Some(&st), &|_| station_signals(DUMP));
        assert_eq!(
            serde_json::to_value(&p).ok(),
            Some(json!([
                { "mac": "02:00:00:00:01:00", "iface": "mesh0", "next_hop": "02:00:00:00:01:00", "hop_count": 1, "metric": 120, "signal": -40 },
                { "mac": "02:00:00:00:02:00", "iface": "mesh0", "next_hop": null, "hop_count": null, "metric": null, "signal": -61 }
            ]))
        );
        let uci = Package::parse(
            "mesh11sd",
            "config mesh11sd 'setup'\n\toption auto_mesh_band '5g'\n",
        )
        .unwrap();
        assert_eq!(
            serde_json::to_value(local(Some(&st), Some(&uci))).ok(),
            Some(
                json!({ "version": "7.1.0", "node_type": null, "portal_detect": "1", "auto_config": "0", "mesh_id": null,
                    "band": "5g", "iface": "mesh0", "channel": "36", "active_portal": "02:00:00:00:0a:00" })
            )
        );
        assert_eq!(local(None, None).iface, None);
        assert_eq!(peers(None, &|_| HashMap::<String, i64>::new()), Vec::new());
    }

    proptest! {
        #[test]
        fn any_dump_never_panics(lines in prop::collection::vec("[ -~\t]{0,60}", 0..12)) {
            let _ = station_signals(&lines.join("\n"));
        }
    }
}
