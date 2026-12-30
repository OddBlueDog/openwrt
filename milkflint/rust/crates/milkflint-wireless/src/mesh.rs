//! Feature "mesh": `milkflint.mesh`, live 802.11s status from mesh11sd (v7
//! JSON) with each peer's signal from `iw dev <iface> station dump`.
//!
//! `/etc/init.d/mesh11sd` is kept stopped and disabled whenever mesh is
//! off.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use milkflint_core::{names, uc};
use milkflint_sys::uci::Package;
use milkflint_sys::{Cmd, Host, Root, Runner};
use milkflint_ubus::{Bus, Call, HandlerError, NO_ARGS, Object, procd};
use serde::Serialize;
use serde_json::{Map, Number, Value, json};

use crate::roaming::on;
use crate::{phy, pkgdb};

const MESH_BIN: &str = "/usr/sbin/mesh11sd";
const MESH_INIT: &str = "/etc/init.d/mesh11sd";

/// A number, or text that is one (mesh11sd writes both).
fn to_num(v: Option<&Value>) -> Option<Number> {
    match v? {
        Value::Number(n) => Some(n.clone()),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

/// `Station 02:00:00:00:01:00 (on mesh0)`: the station's address, lower
/// case.
fn station_line(line: &str) -> Option<String> {
    let mut words = line.strip_prefix("Station ")?.split_whitespace();
    let mac = words.next().filter(|m| names::is_mac(m))?;
    Some(mac.to_ascii_lowercase())
}

/// `signal: -42 [-42] dBm` (or `signal avg:`): the signal in dBm.
fn signal_line(line: &str) -> Option<i64> {
    let rest = line.trim_start().strip_prefix("signal")?;
    let rest = rest.strip_prefix(" avg").unwrap_or(rest);
    let mut words = rest.strip_prefix(':')?.split_whitespace();
    words.next()?.parse().ok()
}

/// The live signal per peer address from `iw … station dump`: the first
/// `signal` (or `signal avg`) line under each `Station` line.
pub fn station_signals(dump: &str) -> HashMap<String, i64> {
    let mut out = HashMap::new();
    let mut mac: Option<String> = None;
    for line in dump.lines() {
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
fn interfaces(st: Option<&Value>) -> Option<&Map<String, Value>> {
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

/// The peers in mesh11sd's status, each with its signal (mesh11sd's, else
/// the station dump's of its interface, from `signals`).
fn peers(st: Option<&Value>, signals: &HashMap<String, HashMap<String, i64>>) -> Vec<MeshPeer> {
    let mut out = Vec::new();
    for (ifname, info) in interfaces(st).into_iter().flatten() {
        if !info.is_object() {
            continue;
        }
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
            // mesh11sd uses UINT_MAX when it can't calculate airtime.
            // The kernel can still have a usable path metric.
            let metric = ["airtime_metric", "mpath_metric", "metric"]
                .iter()
                .filter_map(|k| to_num(p.get(*k)))
                .find(|n| {
                    n.as_f64()
                        .is_some_and(|v| (0.0..f64::from(u32::MAX)).contains(&v))
                });
            let signal = to_num(p.get("signal")).or_else(|| {
                let heard = signals.get(ifname)?.get(&norm)?;
                Some(Number::from(*heard))
            });
            out.push(MeshPeer {
                mac: norm,
                iface: ifname.clone(),
                next_hop: p
                    .get("next_hop")
                    .and_then(Value::as_str)
                    .filter(|h| !h.is_empty())
                    .map(str::to_ascii_lowercase),
                hop_count: to_num(p.get("hop_count")),
                metric,
                signal,
            });
        }
    }
    out
}

/// This node: mesh11sd's version and node type, the first interface's
/// channel and portal, and the setup from uci.
fn local(st: Option<&Value>, mesh11sd: Option<&Package>, wireless: Option<&Package>) -> MeshLocal {
    let setup = st.and_then(|s| s.get("setup")).filter(|s| s.is_object());
    let text = |k: &str| {
        setup
            .and_then(|s| s.get(k))
            .and_then(Value::as_str)
            .filter(|v| !v.is_empty())
            .map(str::to_owned)
    };
    let first = interfaces(st).and_then(|i| i.iter().find(|(_, info)| info.is_object()));
    let live = |key| {
        first
            .and_then(|(_, info)| info.get(key))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
    };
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
        mesh_id: live("mesh_id")
            .map(str::to_owned)
            .or_else(|| opt("auto_mesh_id")),
        band: live("device")
            .and_then(|radio| wireless?.get_str(radio, "band"))
            .map(str::to_owned)
            .or_else(|| opt("auto_mesh_band")),
        iface: first.map(|(name, _)| name.clone()),
        channel,
        active_portal: portal,
    }
}

fn installed(root: &Root) -> bool {
    root.is_executable(MESH_BIN) && root.is_executable(MESH_INIT)
}

/// mesh11sd's status: its ubus object if a build has one, else its
/// command's JSON.
async fn mesh_status(host: &Host<impl Runner>, bus: &Bus) -> Option<Value> {
    let st: Option<Value> = bus.call("mesh11sd", "status", &json!({})).await.ok();
    if st.as_ref().is_some_and(Value::is_object) {
        return st;
    }
    let cmd = Cmd::new(MESH_BIN)
        .arg("status")
        .timeout(Duration::from_secs(25));
    let text = host.run(cmd).await?.stdout_text();
    serde_json::from_str(&text).ok().filter(Value::is_object)
}

async fn status(host: &Host<impl Runner>, bus: &Bus) -> MeshStatus {
    let installed = installed(&host.root);
    let running = installed && procd::running(bus, "mesh11sd").await;
    // mesh11sd's status is a heavy shell probe: not while it's off
    let st = if running {
        mesh_status(host, bus).await
    } else {
        None
    };
    let mut signals = HashMap::new();
    for ifname in interfaces(st.as_ref()).into_iter().flat_map(Map::keys) {
        if names::is_device_name(ifname) {
            let dump = phy::iw(host, &["dev", ifname, "station", "dump"]).await;
            let _: Option<_> = signals.insert(ifname.clone(), station_signals(&dump));
        }
    }
    MeshStatus {
        installed,
        running,
        wpad_mesh: pkgdb::full_wpad(&host.root, false),
        local: local(
            st.as_ref(),
            host.uci("mesh11sd").as_ref(),
            host.uci("wireless").as_ref(),
        ),
        peers: peers(st.as_ref(), &signals),
    }
}

async fn init(host: &Host<impl Runner>, action: &str) -> bool {
    let cmd = Cmd::new(MESH_INIT)
        .arg(action)
        .timeout(Duration::from_secs(50));
    host.succeeds(cmd).await
}

/// Keeps mesh11sd enabled and running only when it is on, stopped and
/// disabled when off.
async fn sync(host: &Host<impl Runner>, bus: &Bus) -> MeshSync {
    let config = host.uci("mesh11sd");
    let enabled = on(config.as_ref().and_then(|p| p.get_str("setup", "enabled")));
    let synced = if !installed(&host.root) || config.is_none() {
        false
    } else if enabled {
        init(host, "enable").await && init(host, "restart").await
    } else {
        // Stopping also reverts staged wireless, network and DHCP edits.
        // Only stop a running instance. Still disable boot on stop failure.
        let stopped = !procd::running(bus, "mesh11sd").await || init(host, "stop").await;
        init(host, "disable").await && stopped
    };
    MeshSync { synced, enabled }
}

/// `milkflint.mesh`.
pub fn objects_with(host: Host<impl Runner + 'static>) -> Vec<Object> {
    let host = Arc::new(host);
    vec![
        Object::new("milkflint.mesh")
            .method_on_with_timeout(
                &host,
                "status",
                NO_ARGS,
                Duration::from_secs(60),
                |h, call: Call, ()| async move {
                    Ok::<_, HandlerError>(status(&h, call.bus()).await)
                },
            )
            .method_on_with_timeout(
                &host,
                "sync",
                NO_ARGS,
                Duration::from_secs(120),
                |h, call: Call, ()| async move {
                    Ok::<_, HandlerError>(sync(&h, call.bus()).await)
                },
            ),
    ]
}

/// The feature's objects, on the router.
pub fn objects() -> Vec<Object> {
    objects_with(Host::system())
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
    use milkflint_sys::{FakeClock, FakeRunner, Output};
    use milkflint_ubus::testing::Served;
    use proptest::prelude::*;

    use super::*;
    use crate::testing::{executable, says, write};

    const DUMP: &str = "Station 02:00:00:00:01:00 (on mesh0)\n\tinactive time:\t10 ms\n\tsignal:  \t-40 [-40] dBm\n\tsignal avg:\t-42 [-42] dBm\nStation 02:00:00:00:02:00 (on mesh0)\n\tsignal avg:\t-55 dBm\n\tsignal:\t-50 dBm\nStation 02:00:00:00:03:0X\n\tsignal: -1 dBm\n";

    fn heard() -> HashMap<String, HashMap<String, i64>> {
        HashMap::from([("mesh0".to_owned(), station_signals(DUMP))])
    }

    #[test]
    fn numbers() {
        assert_eq!(to_num(Some(&json!(" -12.5 "))), Number::from_f64(-12.5));
        assert_eq!(to_num(Some(&json!("7"))), Some(7.into()));
        assert_eq!(to_num(Some(&json!(3))), Some(3.into()));
        for bad in [json!("7."), json!("x"), json!(""), json!(true), json!(null)] {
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
        let p = peers(Some(&st), &heard());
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
            serde_json::to_value(local(Some(&st), Some(&uci), None)).ok(),
            Some(
                json!({ "version": "7.1.0", "node_type": null, "portal_detect": "1", "auto_config": "0", "mesh_id": null,
                    "band": "5g", "iface": "mesh0", "channel": "36", "active_portal": "02:00:00:00:0a:00" })
            )
        );
        assert_eq!(local(None, None, None).iface, None);
        assert_eq!(peers(None, &heard()), Vec::new());
    }

    #[test]
    fn manual_mesh_reports_the_live_radio_and_falls_back_to_the_kernel_metric() {
        let st = json!({"mesh_interfaces":{"mesh0":{
            "device":"radio0", "mesh_id":"actual", "channel":"6",
            "peers":{
                "02:00:00:00:01:00":{"airtime_metric":"4294967295","mpath_metric":"820"},
                "02:00:00:00:02:00":{"airtime_metric":u32::MAX},
                "02:00:00:00:03:00":{"airtime_metric":"?","mpath_metric":123}
            }
        }}});
        let mesh = Package::parse(
            "mesh11sd",
            "config mesh11sd 'setup'\n option auto_mesh_band '5g'\n option auto_mesh_id 'draft'\n",
        )
        .unwrap();
        let wifi = Package::parse(
            "wireless",
            "config wifi-device 'radio0'\n option band '2g'\n",
        )
        .unwrap();
        let info = local(Some(&st), Some(&mesh), Some(&wifi));
        assert_eq!(info.band.as_deref(), Some("2g"));
        assert_eq!(info.mesh_id.as_deref(), Some("actual"));
        let paths = peers(Some(&st), &heard());
        assert_eq!(
            paths
                .iter()
                .map(|p| p.metric.as_ref().and_then(Number::as_u64))
                .collect::<Vec<_>>(),
            [Some(820), None, Some(123)]
        );
    }

    /// The mesh page's object, on a router with mesh11sd (running or not).
    async fn serve(root: &Root, runner: &FakeRunner, running: bool, others: Vec<Object>) -> Served {
        for program in [MESH_BIN, MESH_INIT] {
            executable(root, program);
        }
        let host = Host::new(root.clone(), runner.clone(), FakeClock::new(0));
        let mut objects = objects_with(host);
        objects.push(says(
            "service",
            "list",
            move || json!({ "mesh11sd": { "instances": { "instance1": { "running": running } } } }),
        ));
        objects.extend(others);
        Served::new(objects).await.unwrap()
    }

    async fn call(bus: &Served, method: &str) -> Value {
        bus.call("milkflint.mesh", method, json!({})).await.unwrap()
    }

    #[tokio::test]
    async fn status_from_mesh11sd_and_the_radio() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        let st = json!({ "interfaces": {
            "mesh0": { "mesh_paths": { "02:00:00:00:01:00": { "metric": 5 } } },
            "../x": { "peers": { "02:00:00:00:01:00": {} } }
        }});
        let runner = FakeRunner::new()
            .answer(&format!("{MESH_BIN} status"), Output::ok(st.to_string()))
            .answer("/usr/sbin/iw dev mesh0 station dump", Output::ok(DUMP));
        let bus = serve(&root, &runner, true, Vec::new()).await;
        let status = call(&bus, "status").await;
        assert_eq!(
            (&status["installed"], &status["running"]),
            (&json!(true), &json!(true))
        );
        assert_eq!(status["peers"][0]["signal"], -40);
        assert_eq!(status["peers"][1]["signal"], Value::Null);
        assert_eq!(runner.seen().len(), 2, "no iw for a name that isn't one");
        // mesh11sd says nothing now
        assert_eq!(call(&bus, "status").await["peers"], json!([]));

        // a build with an object of its own is asked there
        let own = says("mesh11sd", "status", move || st.clone());
        let bus = serve(&root, &FakeRunner::new(), true, vec![own]).await;
        assert_eq!(call(&bus, "status").await["peers"][0]["metric"], 5);

        // off: not asked at all
        let runner = FakeRunner::new();
        let bus = serve(&root, &runner, false, Vec::new()).await;
        assert_eq!(call(&bus, "status").await["running"], false);
        assert_eq!(runner.seen().len(), 0);
    }

    #[test]
    fn half_of_mesh11sd_isnt_installed() {
        for [one, other] in [[MESH_BIN, MESH_INIT], [MESH_INIT, MESH_BIN]] {
            let dir = tempfile::tempdir().unwrap();
            let root = Root::at(dir.path());
            executable(&root, one);
            assert!(!installed(&root), "{one} alone");
            executable(&root, other);
            assert!(installed(&root));
        }
    }

    #[tokio::test]
    async fn mesh11sd_runs_only_while_mesh_is_on() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        let init = |action: &str| format!("{MESH_INIT} {action}");
        let config = |on: u8| format!("config mesh11sd 'setup'\n\toption enabled '{on}'\n");
        let sync = async |on: u8, running: bool, answers: &[(&str, i32)]| {
            write(&root, "/etc/config/mesh11sd", config(on));
            let mut runner = FakeRunner::new();
            for (action, code) in answers {
                runner = runner.answer(&init(action), Output::failed(*code, ""));
            }
            let bus = serve(&root, &runner, running, Vec::new()).await;
            let reply = call(&bus, "sync").await;
            let ran: Vec<String> = runner.seen().iter().map(Cmd::display).collect();
            let want: Vec<String> = answers.iter().map(|(action, _)| init(action)).collect();
            assert_eq!(ran, want);
            (reply["enabled"] == true, reply["synced"] == true)
        };
        assert_eq!(
            sync(1, false, &[("enable", 0), ("restart", 0)]).await,
            (true, true)
        );
        assert_eq!(
            sync(1, false, &[("enable", 0), ("restart", 1)]).await,
            (true, false)
        );
        assert_eq!(
            sync(0, true, &[("stop", 0), ("disable", 0)]).await,
            (false, true)
        );
        // a stop that fails still leaves it off at the next boot
        assert_eq!(
            sync(0, true, &[("stop", 1), ("disable", 0)]).await,
            (false, false)
        );
        assert_eq!(sync(0, false, &[("disable", 0)]).await, (false, true));
        // no settings: nothing to go by
        root.remove("/etc/config/mesh11sd");
        let bus = serve(&root, &FakeRunner::new(), false, Vec::new()).await;
        assert_eq!(
            call(&bus, "sync").await,
            json!({ "synced": false, "enabled": false })
        );
    }

    proptest! {
        #[test]
        fn any_dump_never_panics(lines in prop::collection::vec("[ -~\t]{0,60}", 0..12)) {
            let _ = station_signals(&lines.join("\n"));
        }
    }
}
