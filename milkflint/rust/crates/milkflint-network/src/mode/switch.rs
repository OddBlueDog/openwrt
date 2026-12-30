//! `/usr/libexec/milkflint/mode-switch`: the switch between the modes.
//!
//! As `features/mode/bin/mode-switch` did, from the request the page's
//! `switch` left in [`REQUEST`], writing its progress to [`STATE`].
//!
//! Access point mode adds the WAN port to the LAN bridge, has the LAN take
//! its address from the main router (or a fixed one), stops the LAN's DHCP
//! server and IPv6 router adverts, sets wan and wan6 to proto none, and
//! turns off what only a router needs (Smart Queue on the WAN port, `UPnP`,
//! the Wi-Fi networks that aren't on the LAN). What router mode had there
//! is kept in `/etc/config/milkflint_router`, and switching back puts it
//! back. Before changing anything it copies the configs it touches; if the
//! new mode doesn't work in time, the copies go back. `mode-switch-watchdog`
//! (a shell script) does the same if this dies halfway.

use std::ffi::OsString;
use std::io;
use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _};
use std::time::Duration;

use milkflint_core::fs::FileLock;
use milkflint_core::uc::truthy;
use milkflint_core::ucjson;
use milkflint_sys::uci::{Cursor, SAVEDIR, Section, Uci, UciValue};
use milkflint_sys::{Cmd, Runner, block_on};
use milkflint_ubus::Bus;
use serde_json::{Map, Value, json};

use super::model::{
    self, CONFIGS, COPY, DIR, LAN_ADDRESSING, REQUEST, SAVED, SERVICE_CONFIGS, STATE, WATCHDOG,
    as_list,
};
use super::service::{Env, addressing};

/// What a router needs that OpenWrt's access point recipe turns off.
const ROUTER_SERVICES: [&str; 3] = ["firewall", "dnsmasq", "odhcpd"];

/// The tool's entry point. `mode-switch stopped-halfway` is
/// `mode-switch-watchdog`'s last step: the state file marked failed once
/// the copies are back and what the switch turned on is off.
pub fn main(args: &[OsString]) -> u8 {
    if args.first().is_some_and(|a| a == "stopped-halfway") {
        return block_on(stopped_halfway(&Env::system())).unwrap_or(1);
    }
    let second = Duration::from_secs(1);
    crate::with_bus(async |bus| run(&Env::system(), bus, second).await).unwrap_or(1)
}

/// The services the switch turned on off again (its `services_on`), then
/// [`STATE`] marked failed halfway ([`model::stopped_halfway`]); 1 when
/// it's left alone or can't be written.
pub async fn stopped_halfway<R: Runner>(env: &Env<R>) -> u8 {
    let turned = env.root.read_json(STATE).and_then(|s| {
        let list = s.get("services_on")?.clone();
        serde_json::from_value::<Vec<String>>(list).ok()
    });
    services_off(env, &turned.unwrap_or_default()).await;
    let text = env.root.read(STATE).ok().flatten();
    let Some(out) = model::stopped_halfway(text.as_deref(), env.now()) else {
        return 1;
    };
    u8::from(env.root.write_atomic(STATE, out.as_bytes(), 0o644).is_err())
}

async fn system<R: Runner>(env: &Env<R>, program: &str, args: &[&str]) -> Option<i32> {
    let cmd = Cmd::new(program)
        .args(args)
        .timeout(Duration::from_secs(120));
    env.runner.run(cmd).await.ok().and_then(|o| o.code)
}

/// Those a switch turned on, off again.
async fn services_off<R: Runner>(env: &Env<R>, turned: &[String]) {
    for svc in ROUTER_SERVICES {
        if turned.iter().any(|t| t == svc) {
            let init = format!("/etc/init.d/{svc}");
            let _ = system(env, &init, &["stop"]).await;
            let _ = system(env, &init, &["disable"]).await;
        }
    }
}

struct Switch<'a, R: Runner> {
    env: &'a Env<R>,
    bus: &'a Bus,
    st: Map<String, Value>,
    /// The services switched on for router mode, off again if it fails.
    turned: Vec<String>,
}

impl<R: Runner> Switch<'_, R> {
    fn save(&self) -> io::Result<()> {
        let text = ucjson::to_string(&Value::Object(self.st.clone()));
        self.env.root.write_atomic(STATE, text.as_bytes(), 0o644)
    }

    fn put(&mut self, k: &str, v: Value) {
        drop(self.st.insert(k.to_owned(), v));
    }

    async fn system(&self, program: &str, args: &[&str]) -> Option<i32> {
        system(self.env, program, args).await
    }

    async fn log(&self, msg: &str) {
        let _ = self
            .system("/usr/bin/logger", &["-t", "mode-switch", msg])
            .await;
    }

    fn copy_configs(&self) -> io::Result<()> {
        let root = &self.env.root;
        drop(std::fs::remove_dir_all(root.path(COPY)));
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(root.path(COPY))?;
        for cfg in CONFIGS {
            if let Some(text) = root.read_bytes(format!("/etc/config/{cfg}"))? {
                root.write_atomic(format!("{COPY}/{cfg}"), &text, 0o600)?;
            }
        }
        root.write_atomic(format!("{COPY}/.complete"), b"", 0o600)
    }

    fn remove_copies(&self) {
        // The locked .complete file may be unlinked before the other
        // files. Keep another launch out until the directory is gone.
        if let Ok(_lock) = FileLock::acquire(&self.env.root.path(model::LOCK)) {
            drop(std::fs::remove_dir_all(self.env.root.path(COPY)));
        }
    }

    /// The switch is safe to start only once its originals can be read
    /// and the watchdog is there to put them back.
    async fn prepare(&self, target: &str, editing: bool, pid: u32) -> Result<(), String> {
        self.copy_configs()
            .map_err(|_| "could not back up configs")?;
        let uci = Uci::new(self.env.root.clone());
        for cfg in CONFIGS {
            // An address edit uses only the LAN settings. On the way into
            // AP mode the previous router snapshot will be replaced.
            if (editing && !matches!(cfg, "network" | "dhcp" | "milkflint"))
                || (target == "ap" && cfg == SAVED)
            {
                continue;
            }
            // A broken file treated as missing could replace the saved
            // internet login with defaults on the way back to router mode.
            if uci.load(cfg).is_err() {
                return Err(format!("could not read /etc/config/{cfg}"));
            }
        }
        let status = self
            .system(
                "/sbin/start-stop-daemon",
                &["-S", "-b", "-x", WATCHDOG, "--", &pid.to_string()],
            )
            .await;
        // BusyBox reports success as soon as it forks, even if exec
        // fails. Only the watchdog can hold this fresh snapshot's lock.
        if status == Some(0) {
            let marker = self.env.root.path(format!("{COPY}/.complete"));
            for _ in 0..100 {
                if FileLock::held(&marker) {
                    return Ok(());
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        }
        Err("could not start the mode switch watchdog".to_owned())
    }

    /// The services apply the configs as they are now: `reload_config`,
    /// then each told anyway (one changed another way since `reload_config`
    /// last ran would look unchanged to it).
    async fn apply(&self) {
        let _ = self.system("/sbin/reload_config", &[]).await;
        for cfg in SERVICE_CONFIGS {
            let event = json!({ "type": "config.change", "data": { "package": cfg } });
            drop(self.bus.call::<_, Value>("service", "event", &event).await);
        }
    }

    /// One config as it was copied; none where there was none.
    fn put_back_config(&self, cfg: &str) -> io::Result<()> {
        let root = &self.env.root;
        let to = format!("/etc/config/{cfg}");
        // a change that didn't get as far as its commit would still count,
        // on top of the copy
        root.remove(format!("{SAVEDIR}/{cfg}"));
        let Some(text) = root.read_bytes(format!("{COPY}/{cfg}"))? else {
            root.remove(to);
            return Ok(());
        };
        // with the storage full, one that never changed is fine as it is
        if root
            .read_bytes(&to)
            .is_ok_and(|now| now.as_ref() == Some(&text))
        {
            return Ok(());
        }
        // with the permissions it has
        let mode = std::fs::metadata(root.path(&to)).map_or(0o600, |m| m.mode() & 0o777);
        root.write_atomic(to, &text, mode)
    }

    /// The state file marked failed: the router is in mode `from`.
    fn failed(&mut self, from: &str, error: &str) {
        self.put("state", json!("failed"));
        self.put("mode", json!(from));
        self.put("error", json!(error));
        self.put("finished", json!(self.env.now()));
        drop(self.save());
    }

    /// The switch over, with the router as it was, in mode `from`.
    async fn give_up(&mut self, from: &str, error: &str) {
        let lost: Vec<&str> = CONFIGS
            .into_iter()
            .filter(|cfg| self.put_back_config(cfg).is_err())
            .collect();
        self.apply().await;
        services_off(self.env, &self.turned).await;
        self.failed(from, error);
        // not before the state says so: until then the watchdog would need
        // them. One that can't go back stays, as nothing else has what was in it
        if lost.is_empty() {
            self.remove_copies();
        } else {
            let lost = lost.join(", ");
            self.log(&format!("couldn't put back {lost}: it is in {COPY}"))
                .await;
        }
    }

    async fn services_on(&mut self, services: &[&str]) -> Result<(), String> {
        for &svc in services {
            let init = format!("/etc/init.d/{svc}");
            if svc != "firewall" && !self.env.root.exists(&init) {
                continue;
            }
            let enabled = self.system(&init, &["enabled"]).await;
            if enabled == Some(1) {
                // on record first: the watchdog turns it off again if this
                // is as far as the switch gets
                self.turned.push(svc.to_owned());
                self.put("services_on", json!(self.turned));
                self.save()
                    .map_err(|_| "could not record the services started")?;
                // rc.common can report success after making just one of
                // the boot links. Check that all the required links exist.
                if self.system(&init, &["enable"]).await != Some(0)
                    || self.system(&init, &["enabled"]).await != Some(0)
                {
                    return Err(format!("could not enable {svc}"));
                }
            } else if enabled != Some(0) {
                return Err(format!("could not check {svc}"));
            }
            if self.system(&init, &["start"]).await != Some(0) {
                return Err(format!("could not start {svc}"));
            }
            // procd's start can succeed even when fw4 couldn't load the
            // rules. Don't bring up the WAN with no firewall.
            if svc == "firewall"
                && self
                    .system("/usr/sbin/nft", &["list", "chain", "inet", "fw4", "input"])
                    .await
                    != Some(0)
            {
                return Err("the firewall did not load".to_owned());
            }
        }
        Ok(())
    }

    async fn apply_mode(&mut self, target: &str) -> Result<(), String> {
        // The firewall before the network changes, DNS and DHCP only
        // after, as until then this LAN is the main router's. Start the
        // firewall again once the internet port has its own network.
        if target == "router" {
            self.services_on(&["firewall"]).await?;
        }
        self.apply().await;
        if target == "router" {
            self.services_on(&ROUTER_SERVICES).await?;
        }
        Ok(())
    }

    /// The gateway answers a ping, or at least ARP.
    async fn answers(&self, gw: &str) -> bool {
        if self.system("/bin/ping", &["-c", "1", "-W", "1", gw]).await == Some(0) {
            return true;
        }
        let cmd = Cmd::new("/sbin/ip")
            .args(["-4", "neigh", "show", gw])
            .timeout(Duration::from_secs(10));
        self.env.run(cmd).await.is_some_and(|o| {
            let out = String::from_utf8_lossy(&o.stdout);
            out.contains("lladdr") && !out.contains("FAILED") && !out.contains("INCOMPLETE")
        })
    }

    /// What the LAN has once the new mode works, or `None`: up as it's
    /// configured now (the same protocol, and its fixed address).
    async fn works(&self, target: &str, req: &Value) -> Option<Value> {
        let mut a = addressing(self.bus, "lan", false).await;
        if !a.get("up").is_some_and(|u| u == &Value::Bool(true))
            || a.get("ipaddr").is_none_or(Value::is_null)
        {
            return None;
        }
        let lan = Cursor::new(self.env.root.clone()).section("network", "lan");
        let lan_proto = lan
            .as_ref()
            .and_then(|s| s.get("proto"))
            .map(UciValue::to_ucode);
        if a.get("proto") != Some(lan_proto.as_ref().unwrap_or(&Value::Null)) {
            return None;
        }
        if lan_proto.as_ref().and_then(Value::as_str) == Some("static") {
            let fixed = as_list(lan.as_ref().and_then(|s| s.get("ipaddr")));
            let fixed = fixed.first().map_or("", String::as_str);
            let fixed = fixed.split('/').next().unwrap_or_default();
            if a.get("ipaddr").and_then(Value::as_str) != Some(fixed) {
                return None;
            }
        }
        if target == "router" {
            return Some(a);
        }
        let gw = a
            .get("gateway")
            .filter(|g| !g.is_null())
            .or_else(|| req.get("gateway"))
            .and_then(Value::as_str)
            .filter(|g| model::dotted_quad(g))?
            .to_owned();
        let _ = a
            .as_object_mut()
            .map(|a| a.insert("gateway".into(), json!(gw)));
        self.answers(&gw).await.then_some(a)
    }
}

/// Runs a switch to the end; the exit status. A test's `second` is shorter.
pub async fn run<R: Runner>(env: &Env<R>, bus: &Bus, second: Duration) -> u8 {
    let req = env.root.read_json(REQUEST).unwrap_or(Value::Null);
    drop(std::fs::create_dir_all(env.root.path(DIR)));
    let pid = std::process::id();
    let mut sw = Switch {
        env,
        bus,
        st: Map::new(),
        turned: Vec::new(),
    };
    let Some(target) = req
        .get("mode")
        .and_then(Value::as_str)
        .filter(|t| matches!(*t, "ap" | "router"))
        .map(str::to_owned)
    else {
        sw.put("state", json!("failed"));
        sw.put("error", json!("no request"));
        sw.put("finished", json!(env.now()));
        drop(sw.save());
        return 1;
    };
    let editing = target == "ap" && req.get("address_only") == Some(&Value::Bool(true));
    let from = if target == "ap" && !editing {
        "router"
    } else {
        "ap"
    };
    let name = |m: &str| if m == "ap" { "access point" } else { "router" };
    sw.put("state", json!("switching"));
    sw.put("target", json!(target));
    sw.put("from", json!(from));
    sw.put("started", json!(env.now()));
    sw.put("pid", json!(pid));
    if sw.save().is_err() {
        // The watchdog needs this switch's pid before it can restore anything.
        return 1;
    }

    if let Err(why) = sw.prepare(&target, editing, pid).await {
        sw.remove_copies();
        sw.failed(from, &why);
        sw.log(&format!("not switched: {why}")).await;
        return 1;
    }
    sw.log(&format!("switching to {} mode", name(&target)))
        .await;

    let err = if editing {
        let mut c = Cursor::new(env.root.clone());
        edit_ap_address(&mut c, &req);
        c.commit(&["network"], env.runner.as_ref())
            .await
            .err()
            .map(|_| "could not save the access point address")
    } else if target == "ap" {
        to_ap(env, &req).await
    } else {
        to_router(env).await
    };
    if let Some(err) = err {
        sw.give_up(from, err).await;
        sw.log(&format!("not switched: {err}")).await;
        return 1;
    }
    if let Err(why) = sw.apply_mode(&target).await {
        sw.give_up(from, &why).await;
        sw.log(&format!("not switched: {why}")).await;
        return 1;
    }
    let limit = u32::try_from(model::wait_s(&target)).unwrap_or(0);
    let started = tokio::time::Instant::now();
    let mut got = None;
    while got.is_none() && started.elapsed() < second.saturating_mul(limit) {
        tokio::time::sleep(second.saturating_mul(2)).await;
        got = sw.works(&target, &req).await;
    }
    settle(&mut sw, &target, from, got).await
}

/// Ends the switch: done with what the LAN has (`got`), or the copies back.
async fn settle<R: Runner>(
    sw: &mut Switch<'_, R>,
    target: &str,
    from: &str,
    got: Option<Value>,
) -> u8 {
    let env = sw.env;
    let name = |m: &str| if m == "ap" { "access point" } else { "router" };

    let Some(got) = got else {
        let error = if target == "ap" {
            format!(
                "no address and gateway from the main router within {} s",
                model::wait_s("ap")
            )
        } else {
            format!(
                "the LAN didn't come up within {} s",
                model::wait_s("router")
            )
        };
        sw.give_up(from, &error).await;
        sw.log(&format!("back in {} mode: {error}", name(from)))
            .await;
        return 1;
    };
    sw.put("state", json!("done"));
    sw.put("mode", json!(target));
    sw.put("finished", json!(env.now()));
    let field = |k: &str| got.get(k).cloned().unwrap_or(Value::Null);
    sw.put("address", field("ipaddr"));
    sw.put("prefix", field("prefix"));
    sw.put("gateway", field("gateway"));
    if sw.save().is_err() {
        sw.give_up(from, "could not record the switch").await;
        return 1;
    }
    sw.remove_copies();
    let at = milkflint_core::uc::template(got.get("ipaddr"));
    sw.log(&format!("in {} mode, at {at}", name(target))).await;
    0
}

fn device_section(c: &mut Cursor, name: &str) -> Option<String> {
    c.of_type("network", "device")
        .into_iter()
        .find(|s| s.get_str("name") == Some(name))
        .map(|s| s.name)
}

/// The LAN's bridge: its device section, and with the LAN on one of the
/// bridge's VLANs (`br-lan.1`, as the VLANs page sets it up) that VLAN's
/// bridge-vlan section, which the WAN port joins in access point mode.
struct LanBridge {
    brsec: String,
    vlan: Option<String>,
    /// the bridge's VLANs (bridge-vlan sections): with any, the LAN must be
    /// on one
    vlans: Vec<String>,
}

fn lan_bridge(c: &mut Cursor) -> Option<LanBridge> {
    let dev = lan_device(c)?;
    let (brsec, bridge, vid) = if let Some(brsec) = device_section(c, &dev) {
        (brsec, dev.as_str(), None)
    } else {
        let (bridge, vid) = model::vlan_device(&dev)?;
        (device_section(c, bridge)?, bridge, Some(vid))
    };
    let mut vlans = c.of_type("network", "bridge-vlan");
    vlans.retain(|s| s.get_str("device") == Some(bridge));
    let vlan = vlans
        .iter()
        .find(|s| vid.is_some() && s.get_str("vlan") == vid)
        .map(|s| s.name.clone());
    Some(LanBridge {
        brsec,
        vlan,
        vlans: vlans.into_iter().map(|s| s.name).collect(),
    })
}

/// The networks access point mode waits for: their ids and names.
///
/// They're what only router mode runs on the LAN's ports and Wi-Fi: the
/// VLANs page's networks, a guest network it gave ports (its bridge has
/// one of the LAN bridge's VLAN devices), and a network LuCI put on one of
/// those VLAN devices itself. They go first.
pub fn blocking_networks(c: &mut Cursor) -> Vec<(String, String)> {
    let mut ids: Vec<String> = c
        .of_type("milkflint", "vlan_network")
        .into_iter()
        .map(|s| s.name)
        .collect();
    if let Some(lan) = lan_device(c) {
        let base = model::vlan_device(&lan)
            .map_or(lan.as_str(), |(b, _)| b)
            .to_owned();
        let on_vlan = |p: &str| p != lan && model::vlan_device(p).is_some_and(|(b, _)| b == base);
        let bridges: Vec<String> = c
            .of_type("network", "device")
            .into_iter()
            .filter(|d| as_list(d.get("ports")).iter().any(|p| on_vlan(p)))
            .filter_map(|d| d.get_str("name").map(str::to_owned))
            .collect();
        for i in c.of_type("network", "interface") {
            let on = i
                .get_str("device")
                .is_some_and(|d| on_vlan(d) || bridges.iter().any(|b| b == d));
            if on && !ids.contains(&i.name) {
                ids.push(i.name);
            }
        }
    }
    ids.into_iter()
        .map(|id| {
            let name = match c.get("milkflint", &id, "label") {
                Some(UciValue::Single(l)) if !l.trim().is_empty() => l.trim().to_owned(),
                _ => default_label(&id),
            };
            (id, name)
        })
        .collect()
}

/// A network's name when it has no label, as the pages call it: Guests,
/// Guest network 2, Network 1 (net1).
fn default_label(id: &str) -> String {
    match id {
        "guest" => "Guests".to_owned(),
        _ => match (id.strip_prefix("guest"), id.strip_prefix("net")) {
            (Some(n), _) if !n.is_empty() => format!("Guest network {n}"),
            (_, Some(n)) if !n.is_empty() => format!("Network {n}"),
            _ => id.to_owned(),
        },
    }
}

/// The LAN's device's name: `lan.device`, or br-lan (a list is no name).
fn lan_device(c: &mut Cursor) -> Option<String> {
    match c.get("network", "lan", "device") {
        None => Some("br-lan".to_owned()),
        Some(UciValue::Single(s)) => Some(s),
        Some(UciValue::List(_)) => None,
    }
}

fn defaults_section(c: &mut Cursor) -> Option<String> {
    c.of_type("firewall", "defaults")
        .into_iter()
        .next()
        .map(|s| s.name)
}

/// A section, its type and options, into another config's section; false
/// (and that section gone) if there's nothing to copy.
fn copy(c: &mut Cursor, from: &str, fsec: &str, to: &str, tsec: &str) -> bool {
    let s = c.section(from, fsec);
    let _ = c.delete(to, tsec, None);
    let Some(s) = s else {
        return false;
    };
    let _ = c.set_type(to, tsec, &s.stype);
    for (k, v) in &s.options {
        let _ = c.set_value(to, tsec, k, v);
    }
    true
}

/// A kept section back where it is: its options as they were, in their
/// order, none of access point mode's; a new one if it went.
fn put_back_section(c: &mut Cursor, fsec: &str, to: &str, tsec: &str) -> bool {
    let Some(saved) = c.section(SAVED, fsec) else {
        return false;
    };
    let cur: Option<Section> = c.section(to, tsec);
    match cur {
        Some(cur) if cur.stype == saved.stype => {
            for (k, _) in &cur.options {
                let _ = c.delete(to, tsec, Some(k));
            }
            for (k, v) in &saved.options {
                let _ = c.set_value(to, tsec, k, v);
            }
            true
        }
        _ => copy(c, SAVED, fsec, to, tsec),
    }
}

fn set_list(c: &mut Cursor, config: &str, sec: &str, option: &str, values: &[String]) {
    let _ = if values.is_empty() {
        c.delete(config, sec, Some(option))
    } else {
        c.set_list(config, sec, option, values)
    };
}

fn set_mode(c: &mut Cursor, m: &str) {
    if c.section_type("milkflint", "mode").is_none() {
        let _ = c.set_type("milkflint", "mode", "mode");
    }
    let _ = c.set("milkflint", "mode", "mode", m);
}

/// The changes made, or why they weren't.
async fn commit<R: Runner>(env: &Env<R>, c: &mut Cursor) -> Option<&'static str> {
    // one that's missing or broken has no change in it, and `uci` would only
    // complain of it
    let there: Vec<&str> = CONFIGS
        .into_iter()
        .filter(|cfg| c.package(cfg).is_some())
        .collect();
    let done = c.commit(&there, env.runner.as_ref()).await;
    done.is_err().then_some("could not save the configs")
}

// LuCI may use an anonymous section or a name other than "lan".
// Resolve it again after commits, when anonymous section IDs can change.
pub(super) fn lan_pools(c: &mut Cursor) -> Vec<Section> {
    c.of_type("dhcp", "dhcp")
        .into_iter()
        .filter(|s| s.get_str("interface").unwrap_or(&s.name) == "lan")
        .collect()
}

/// Access point mode: none when done, or why not.
pub async fn to_ap<R: Runner>(env: &Env<R>, req: &Value) -> Option<&'static str> {
    // what a broken one had counts for nothing in router mode
    if env.uci(SAVED).is_none() {
        drop(
            env.root
                .write_atomic(format!("/etc/config/{SAVED}"), b"", 0o600),
        );
    }
    let mut c = Cursor::new(env.root.clone());
    if c.package(SAVED).is_none() {
        return Some("could not keep router mode's settings");
    }
    let (Some(port), Some(lan)) = (env.wan_port(&mut c), lan_bridge(&mut c)) else {
        return Some("no WAN port or LAN bridge");
    };
    if !blocking_networks(&mut c).is_empty() {
        return Some("VLAN networks are for router mode: remove them first");
    }
    // a bridge with VLANs takes the WAN port on the LAN's VLAN; with none to join, it would carry nothing
    if !lan.vlans.is_empty() && lan.vlan.is_none() {
        return Some("the LAN isn't on one of its bridge's VLANs, so the WAN port can't join it");
    }
    let brsec = lan.brsec;
    let kept = keep_router_mode(&mut c, &brsec, lan.vlan.as_deref(), &port);

    // access point mode. The configs are saved in the order they're first
    // changed: the DHCP server is off before this LAN is the main router's,
    // whatever the power does in between
    if let Some(pool) = lan_pools(&mut c).first() {
        let _ = c.set("dhcp", &pool.name, "ignore", "1");
        let _ = c.set("dhcp", &pool.name, "dhcpv6", "disabled");
        let _ = c.set("dhcp", &pool.name, "ra", "disabled");
        let _ = c.set("dhcp", &pool.name, "ndp", "disabled");
    }
    join_bridge(
        &mut c,
        &brsec,
        lan.vlan.as_deref(),
        &port,
        kept.ports.clone(),
    );
    for o in LAN_ADDRESSING {
        let _ = c.delete("network", "lan", Some(o));
    }
    lan_for_ap(&mut c, req);
    for s in ["wan", "wan6"] {
        if c.section_type("network", s).is_none() {
            continue;
        }
        let _ = c.delete("network", s, Some("device"));
        let _ = c.set("network", s, "proto", "none");
        let _ = c.set("network", s, "auto", "0");
    }
    if let Some(fw) = defaults_section(&mut c) {
        let on = req.get("bridge_offload").is_some_and(truthy);
        let _ = c.set(
            "firewall",
            &fw,
            "flow_offloading_bridge",
            if on { "1" } else { "0" },
        );
    }
    for q in &kept.queues {
        let _ = c.set("sqm", q, "enabled", "0");
    }
    if kept.upnp.is_some() {
        let _ = c.set("upnpd", "config", "enabled", "0");
    }
    for w in &kept.wifi {
        let _ = c.set("wireless", w, "disabled", "1");
    }
    set_mode(&mut c, "ap");
    commit(env, &mut c).await
}

/// Access point mode's bridge: the WAN port is one more of the LAN
/// bridge's `ports`, and on the LAN's VLAN if it has one.
fn join_bridge(
    c: &mut Cursor,
    brsec: &str,
    vlan: Option<&str>,
    port: &str,
    mut ports: Vec<String>,
) {
    if !ports.iter().any(|p| p == port) {
        ports.push(port.to_owned());
    }
    let _ = c.set_list("network", brsec, "ports", &ports);
    if let Some(v) = vlan {
        join_vlan(c, v, port);
    }
}

/// Router mode's bridge back: the LAN's VLAN and the bridge's ports as
/// [`keep_router_mode`] kept them, or, where it kept nothing, without the WAN
/// port.
fn put_back_bridge(c: &mut Cursor, port: Option<&str>) {
    // found by what it is: a section without a name is called after its
    // place, which changes when one before it goes
    let Some(lan) = lan_bridge(c) else {
        return;
    };
    let not_port = |p: &String| p.split(':').next() != port;
    let kept_vlan = lan
        .vlan
        .is_some_and(|v| put_back_section(c, "network_vlan", "network", &v));
    if !kept_vlan {
        // a VLAN's ports are ports of its bridge, whatever `ports` says
        for v in lan.vlans {
            let ports = as_list(c.get("network", &v, "ports").as_ref());
            let ports: Vec<String> = ports.into_iter().filter(not_port).collect();
            set_list(c, "network", &v, "ports", &ports);
        }
    }
    let ports = c.get(SAVED, "mode", "ports").map_or_else(
        || {
            let now = as_list(c.get("network", &lan.brsec, "ports").as_ref());
            now.into_iter().filter(not_port).collect()
        },
        |kept| as_list(Some(&kept)),
    );
    set_list(c, "network", &lan.brsec, "ports", &ports);
}

/// The LAN on a VLAN: the WAN port joins it, untagged and as its primary
/// VLAN, so the main router's network reaches the LAN as before.
fn join_vlan(c: &mut Cursor, vsec: &str, port: &str) {
    let mut members = as_list(c.get("network", vsec, "ports").as_ref());
    members.retain(|m| m.split(':').next() != Some(port));
    members.push(format!("{port}:u*"));
    let _ = c.set_list("network", vsec, "ports", &members);
}

/// What [`keep_router_mode`] found: the bridge's ports, and the Smart
/// Queue queues, `UPnP` setting and Wi-Fi networks access point mode turns
/// off.
struct Kept {
    ports: Vec<String>,
    queues: Vec<String>,
    upnp: Option<UciValue>,
    wifi: Vec<String>,
}

/// What router mode has, kept in `milkflint_router` for switching back.
fn keep_router_mode(c: &mut Cursor, brsec: &str, vlan: Option<&str>, port: &str) -> Kept {
    for s in ["lan", "wan", "wan6"] {
        let _ = copy(c, "network", s, SAVED, &format!("network_{s}"));
    }
    match vlan {
        Some(v) => {
            let _ = copy(c, "network", v, SAVED, "network_vlan");
        }
        None => {
            let _ = c.delete(SAVED, "network_vlan", None);
        }
    }
    let pool = lan_pools(c).into_iter().next();
    if let Some(pool) = &pool {
        let _ = copy(c, "dhcp", &pool.name, SAVED, "dhcp_lan");
    } else {
        let _ = c.delete(SAVED, "dhcp_lan", None);
    }
    if copy(c, "dhcp", "mf_lan_relay", SAVED, "dhcp_relay") {
        let _ = c.delete("dhcp", "mf_lan_relay", None);
    }
    let _ = c.delete(SAVED, "mode", None);
    let _ = c.set_type(SAVED, "mode", "mode");
    let ports = as_list(c.get("network", brsec, "ports").as_ref());
    if pool.is_none() {
        let _ = c.set(SAVED, "mode", "no_pool", "1");
    }
    let _ = c.set(SAVED, "mode", "bridge", brsec);
    set_list(c, SAVED, "mode", "ports", &ports);
    let _ = c.set(SAVED, "mode", "port", port);
    if let Some(v) = vlan {
        let _ = c.set(SAVED, "mode", "vlan", v);
    }
    let dotted = format!("{port}.");
    let queues: Vec<String> = c
        .of_type("sqm", "queue")
        .into_iter()
        .filter(|q| {
            q.get_str("enabled") == Some("1")
                && q.get_str("interface")
                    .is_some_and(|i| i == port || i.starts_with(&dotted))
        })
        .map(|q| q.name)
        .collect();
    set_list(c, SAVED, "mode", "sqm", &queues);
    let upnp = c.get("upnpd", "config", "enabled");
    if let Some(u) = &upnp {
        let _ = c.set_value(SAVED, "mode", "upnpd", u);
    }
    let mut wifi = Vec::new();
    for w in c.of_type("wireless", "wifi-iface") {
        if matches!(
            w.get_str("disabled"),
            Some("1" | "yes" | "true" | "on" | "enabled")
        ) || as_list(w.get("network")).iter().any(|n| n == "lan")
        {
            continue;
        }
        if let Some(previous) = w.get("disabled") {
            let _ = c.set_value(
                SAVED,
                "mode",
                &format!("wifi_disabled_{}", w.name),
                previous,
            );
        }
        wifi.push(w.name);
    }
    set_list(c, SAVED, "mode", "wifi", &wifi);
    Kept {
        ports,
        queues,
        upnp,
        wifi,
    }
}

// Leave the bridge, IPv6 settings and saved router-mode snapshot intact.
fn edit_ap_address(c: &mut Cursor, req: &Value) {
    for option in ["ipaddr", "netmask", "gateway", "dns", "broadcast"] {
        let _ = c.delete("network", "lan", Some(option));
    }
    lan_for_ap(c, req);
}

/// The LAN's addressing in access point mode: the request's protocol, and
/// a fixed address's details.
fn lan_for_ap(c: &mut Cursor, req: &Value) {
    let text = |k: &str| req.get(k).and_then(Value::as_str).unwrap_or_default();
    let _ = c.set("network", "lan", "proto", text("proto"));
    if text("proto") == "static" {
        for k in ["ipaddr", "netmask", "gateway"] {
            let _ = c.set("network", "lan", k, text(k));
        }
        let dns = req.get("dns").and_then(Value::as_array);
        let dns: Vec<String> = dns
            .into_iter()
            .flatten()
            .filter_map(|d| d.as_str().map(str::to_owned))
            .collect();
        set_list(c, "network", "lan", "dns", &dns);
    }
}

/// Router mode as OpenWrt sets it up, where nothing was kept.
fn router_default(c: &mut Cursor, s: &str, port: Option<&str>) {
    if s == "lan" {
        let _ = c.set_type("network", "lan", "interface");
        let _ = c.set("network", "lan", "device", "br-lan");
        let _ = c.set("network", "lan", "proto", "static");
        let _ = c.set_list("network", "lan", "ipaddr", &["192.168.1.1/24".to_owned()]);
        let _ = c.set("network", "lan", "ip6assign", "60");
    } else {
        let _ = c.set_type("network", s, "interface");
        if let Some(p) = port {
            let _ = c.set("network", s, "device", p);
        }
        let proto = if s == "wan" { "dhcp" } else { "dhcpv6" };
        let _ = c.set("network", s, "proto", proto);
    }
}

/// Router mode, what access point mode kept put back: none when done, or
/// why not.
pub async fn to_router<R: Runner>(env: &Env<R>) -> Option<&'static str> {
    let mut c = Cursor::new(env.root.clone());
    let m = c.section(SAVED, "mode");
    let mget = |k: &str| m.as_ref().and_then(|s| s.get(k)).cloned();
    let port = mget("port")
        .and_then(|p| p.as_str().map(str::to_owned))
        .or_else(|| env.wan_port(&mut c));
    for s in ["lan", "wan", "wan6"] {
        if !put_back_section(&mut c, &format!("network_{s}"), "network", s)
            // router mode was kept and had no such network: it gets none
            && (s == "lan" || m.is_none())
        {
            // an access point set up by hand with its LAN on one of the
            // bridge's VLANs: it stays there (on the bridge itself, with
            // the VLANs still filtered, nothing would reach the router)
            let on_vlan = (s == "lan")
                .then(|| lan_device(&mut c))
                .flatten()
                .filter(|d| model::vlan_device(d).is_some());
            let _ = c.delete("network", s, None);
            router_default(&mut c, s, port.as_deref());
            if let Some(d) = on_vlan {
                let _ = c.set("network", "lan", "device", &d);
            }
        }
    }
    let _ = copy(&mut c, SAVED, "dhcp_relay", "dhcp", "mf_lan_relay");
    let pool = lan_pools(&mut c)
        .into_iter()
        .next()
        .map_or_else(|| "lan".to_owned(), |s| s.name);
    if mget("no_pool").is_some() {
        // The AP may have created a pool where the router had none.
        if c.section_type("dhcp", &pool).as_deref() == Some("dhcp") {
            let _ = c.delete("dhcp", &pool, None);
        }
    } else if !put_back_section(&mut c, "dhcp_lan", "dhcp", &pool) {
        // OpenWrt's, in place of the access point's (its ignore '1' would
        // keep the DHCP server off)
        let _ = c.delete("dhcp", &pool, None);
        let _ = c.set_type("dhcp", &pool, "dhcp");
        for (k, v) in [
            ("interface", "lan"),
            ("start", "100"),
            ("limit", "150"),
            ("leasetime", "12h"),
            ("dhcpv4", "server"),
            ("dhcpv6", "server"),
            ("ra", "server"),
            ("ra_slaac", "1"),
        ] {
            let _ = c.set("dhcp", &pool, k, v);
        }
        let flags = ["managed-config".to_owned(), "other-config".to_owned()];
        let _ = c.set_list("dhcp", &pool, "ra_flags", &flags);
    }
    put_back_bridge(&mut c, port.as_deref());
    // the bridge fast path is for access point mode only
    if let Some(fw) = defaults_section(&mut c) {
        let _ = c.delete("firewall", &fw, Some("flow_offloading_bridge"));
    }
    for q in as_list(mget("sqm").as_ref()) {
        if c.section_type("sqm", &q).is_some() {
            let _ = c.set("sqm", &q, "enabled", "1");
        }
    }
    if let Some(u) = mget("upnpd")
        && c.section_type("upnpd", "config").is_some()
    {
        let _ = c.set_value("upnpd", "config", "enabled", &u);
    }
    for w in as_list(mget("wifi").as_ref()) {
        if c.section_type("wireless", &w).as_deref() == Some("wifi-iface") {
            if let Some(previous) = mget(&format!("wifi_disabled_{w}")) {
                let _ = c.set_value("wireless", &w, "disabled", &previous);
            } else {
                let _ = c.delete("wireless", &w, Some("disabled"));
            }
        }
    }
    set_mode(&mut c, "router");
    for s in [
        "network_lan",
        "network_wan",
        "network_wan6",
        "network_vlan",
        "dhcp_lan",
        "dhcp_relay",
        "mode",
    ] {
        let _ = c.delete(SAVED, s, None);
    }
    commit(env, &mut c).await
}

#[cfg(test)]
#[allow(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    clippy::shadow_unrelated,
    clippy::unwrap_used,
    reason = "tests"
)]
mod run_tests;

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "tests")]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use milkflint_sys::{FakeClock, FakeRunner, Host, Root};

    use super::*;

    fn env(dir: &std::path::Path) -> Env<FakeRunner> {
        Env(Host::new(
            Root::at(dir),
            FakeRunner::new(),
            FakeClock::new(1_796_067_142),
        ))
    }

    #[test]
    fn address_edit_preserves_bridge_and_saved_router() {
        let dir = tempfile::tempdir().unwrap();
        let env = env(dir.path());
        std::fs::create_dir_all(env.root.path("/etc/config")).unwrap();
        for cfg in ["network", SAVED] {
            std::fs::write(env.root.path(format!("/etc/config/{cfg}")), "").unwrap();
        }
        let mut c = Cursor::new(env.root.clone());
        let _ = c.set_type("network", "lan", "interface");
        let _ = c.set("network", "lan", "device", "br-lan");
        let _ = c.set_type(SAVED, "network_lan", "interface");
        let _ = c.set(SAVED, "network_lan", "ipaddr", "192.168.1.1");
        edit_ap_address(
            &mut c,
            &json!({"proto":"static","ipaddr":"192.168.8.2","netmask":"255.255.255.0","gateway":"192.168.8.1","dns":["192.168.8.1"]}),
        );
        assert_eq!(
            c.get("network", "lan", "ipaddr")
                .as_ref()
                .and_then(UciValue::as_str),
            Some("192.168.8.2")
        );
        edit_ap_address(&mut c, &json!({"proto":"dhcp"}));
        for k in ["ipaddr", "gateway", "netmask", "dns"] {
            assert!(c.get("network", "lan", k).is_none());
        }
        assert_eq!(
            c.get("network", "lan", "device")
                .as_ref()
                .and_then(UciValue::as_str),
            Some("br-lan")
        );
        assert_eq!(
            c.get(SAVED, "network_lan", "ipaddr")
                .as_ref()
                .and_then(UciValue::as_str),
            Some("192.168.1.1")
        );
    }

    #[tokio::test]
    async fn stopped_halfway_marks_the_state_file() {
        let dir = tempfile::tempdir().unwrap();
        let env = env(dir.path());
        std::fs::create_dir_all(env.root.path(DIR)).unwrap();
        env.root
            .write_atomic(
                STATE,
                br#"{ "state": "switching", "target": "ap", "from": "router", "pid": 1234 }"#,
                0o600,
            )
            .unwrap();
        assert_eq!(stopped_halfway(&env).await, 0);
        assert_eq!(
            env.root.read(STATE).unwrap().as_deref(),
            Some(
                r#"{ "state": "failed", "target": "ap", "from": "router", "pid": 1234, "mode": "router", "error": "the switch stopped halfway", "finished": 1796067142 }"#
            )
        );
        let mode = std::fs::metadata(env.root.path(STATE))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o644, "as ucode's writefile made it");

        env.root.write_atomic(STATE, b"nonsense", 0o644).unwrap();
        assert_eq!(stopped_halfway(&env).await, 1);
        assert_eq!(
            env.root.read(STATE).unwrap().as_deref(),
            Some("nonsense"),
            "left alone"
        );
    }

    /// A Flint 2 after the VLANs page: the LAN on VLAN 1, a cameras network
    /// and, if asked, the guest network on ports through VLAN 9.
    fn vlan_root(guest_on_ports: bool, cameras: bool) -> (tempfile::TempDir, Cursor) {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("etc/config")).unwrap();
        let guest_ports = if guest_on_ports {
            "\tlist ports 'br-lan.9'\n"
        } else {
            ""
        };
        let network = format!(
            "config device 'cfg030f15'\n\toption name 'br-lan'\n\toption type 'bridge'\n\tlist ports 'lan1'\n\tlist ports 'lan2'\n\toption vlan_filtering '1'\n\n\
             config bridge-vlan 'vlan1'\n\toption device 'br-lan'\n\toption vlan '1'\n\tlist ports 'lan1:u*'\n\n\
             config bridge-vlan 'vlan9'\n\toption device 'br-lan'\n\toption vlan '9'\n\tlist ports 'lan2:u*'\n\n\
             config interface 'lan'\n\toption device 'br-lan.1'\n\toption proto 'static'\n\n\
             config device 'guest_dev'\n\toption name 'br-guest'\n\toption type 'bridge'\n{guest_ports}\n\
             config interface 'guest'\n\toption device 'br-guest'\n\toption proto 'static'\n\n\
             config interface 'wan'\n\toption device 'eth1'\n\toption proto 'dhcp'\n"
        );
        std::fs::write(dir.path().join("etc/config/network"), network).unwrap();
        let mut milkflint =
            String::from("config guest_network 'guest'\n\toption label 'Visitors'\n\n");
        if cameras {
            milkflint.push_str(
                "config vlan_network 'net1'\n\toption label 'Cameras'\n\toption vid '30'\n",
            );
        }
        std::fs::write(dir.path().join("etc/config/milkflint"), milkflint).unwrap();
        std::fs::write(dir.path().join(format!("etc/config/{SAVED}")), "").unwrap();
        let c = Cursor::new(Root::at(dir.path()));
        (dir, c)
    }

    fn request_env(lan: &str, dhcp: &str) -> (tempfile::TempDir, Env<FakeRunner>) {
        let dir = tempfile::tempdir().unwrap();
        let env = env(dir.path());
        std::fs::create_dir_all(env.root.path("/etc/config")).unwrap();
        std::fs::create_dir_all(env.root.path("/etc/rc.d")).unwrap();
        std::fs::write(env.root.path("/etc/rc.d/S19dnsmasq"), "").unwrap();
        let network = format!(
            "config interface lan\n option proto static\n list ipaddr 192.168.1.2/24\n{lan}\nconfig interface wan\n option device eth1\n"
        );
        std::fs::write(env.root.path("/etc/config/network"), network).unwrap();
        std::fs::write(env.root.path("/etc/config/dhcp"), dhcp).unwrap();
        (dir, env)
    }

    fn refused(env: &Env<FakeRunner>, mode: &str, reason: &str) {
        let reply = env.switch(&json!({"mode":mode,"proto":"dhcp"}));
        assert!(
            reply["error"].as_str().is_some_and(|s| s.contains(reason)),
            "{reply}"
        );
        assert_eq!(env.runner.seen(), Vec::<Cmd>::new());
        assert!(!env.root.exists(REQUEST));
        assert!(!env.root.exists(STATE));
    }

    #[test]
    fn address_action_cannot_switch_a_router_or_overwrite_an_active_request() {
        let (_dir, env) = request_env("", "");
        refused(&env, "address", "not in access point mode");
        std::fs::write(
            env.root.path("/etc/config/milkflint"),
            "config mode mode\n option mode ap\n",
        )
        .unwrap();
        let edit = json!({"mode":"address","proto":"static","ipaddr":"192.168.1.3","netmask":"255.255.255.0","gateway":"192.168.1.1","dns":["192.168.1.1"]});
        let result = env.switch(&edit);
        assert_eq!(result["started"], true);
        assert_eq!(result["seconds"], 120);
        let req = env.root.read_json(REQUEST).unwrap();
        assert_eq!(req["address_only"], true);
        assert_eq!(req["mode"], "ap");
        assert_eq!(req["ipaddr"], "192.168.1.3");
        assert_eq!(
            env.switch(&json!({"mode":"address","proto":"dhcp"}))["error"],
            "busy"
        );
        assert_eq!(env.root.read_json(REQUEST).unwrap(), req);
        assert_eq!(env.runner.seen().len(), 1);
    }

    #[test]
    fn a_switch_that_cannot_start_leaves_none_going_on() {
        let ask = json!({ "mode": "ap", "proto": "dhcp" });
        let (_dir, mut env) = request_env("", "");
        env.0.runner = std::sync::Arc::new(FakeRunner::new().fail_start(io::ErrorKind::NotFound));
        assert_eq!(env.switch(&ask), json!({ "error": "start" }));
        assert_eq!(env.state(), Value::Null, "nothing is switching");

        // an old request where the new one can't be written: mode-switch
        // would do what was asked for then
        let (_dir2, full) = request_env("", "");
        full.root.mkdir_all(format!("{REQUEST}/in-the-way"));
        assert_eq!(full.switch(&ask), json!({ "error": "start" }));
        assert_eq!(full.runner.seen(), Vec::<Cmd>::new());
        assert_eq!(full.state(), Value::Null);
    }

    #[test]
    fn address_edits_leave_servers_relays_and_custom_lan_settings_untouched() {
        for (lan, dhcp, reason) in [
            (
                "",
                "config dhcp custom\n option interface lan\n option mf_ap_server 1\n",
                "Turn off",
            ),
            (
                "",
                "config dhcp lan\n option dhcpv4 disabled\nconfig relay mf_lan_relay\n option local_addr 192.168.1.2\n",
                "Turn off",
            ),
            (
                "",
                "config relay\n option local_addr 192.168.1.2\n",
                "custom LAN relay",
            ),
            (
                "",
                "config dhcp lan\n option ignore 1\nconfig dhcp\n option interface lan\n option ignore 1\n",
                "custom LAN DHCP",
            ),
            (" list ipaddr 10.0.0.1/24", "", "multiple LAN addresses"),
        ] {
            let (_dir, env) = request_env(&format!(" option gateway 192.168.1.1\n{lan}"), dhcp);
            refused(&env, "address", reason);
        }
    }

    #[test]
    fn disabled_lan_pool_with_an_unrelated_relay_allows_an_address_edit() {
        let (_dir, env) = request_env(
            " option gateway 192.168.1.1",
            "config dhcp\n option interface lan\n option dhcpv4 disabled\nconfig relay guest\n option local_addr 10.0.0.1\n",
        );
        let result = env.switch(&json!({"mode":"address","proto":"dhcp"}));
        assert_eq!(result["started"], true);
        let req = env.root.read_json(REQUEST).unwrap();
        assert_eq!(req["proto"], "dhcp");
        assert_eq!(req["address_only"], true);
        assert!(req.get("ipaddr").is_none());
    }

    /// OpenWrt's guide to an access point turns dnsmasq off and may leave
    /// the pool it came with as it was.
    #[test]
    fn a_pool_no_dhcp_server_reads_allows_an_address_edit() {
        let pool = "config dhcp lan\n option interface lan\n option start 100\n option limit 150\n";
        let (_dir, env) = request_env(" option gateway 192.168.1.1", pool);
        let marked = "config mode mode\n option mode ap\n";
        std::fs::write(env.root.path("/etc/config/milkflint"), marked).unwrap();
        refused(&env, "address", "Turn off the LAN DHCP server");
        std::fs::remove_file(env.root.path("/etc/rc.d/S19dnsmasq")).unwrap();
        // the same, set up by hand
        std::fs::remove_file(env.root.path("/etc/config/milkflint")).unwrap();
        let result = env.switch(&json!({"mode":"address","proto":"dhcp"}));
        assert_eq!(result["started"], true, "{result}");
        assert_eq!(env.root.read_json(REQUEST).unwrap()["address_only"], true);

        // a relay has the address it's to leave
        let relay = "config relay mf_lan_relay\n option local_addr 192.168.1.2\n";
        let (_dir2, relayed) = request_env(" option gateway 192.168.1.1", relay);
        std::fs::remove_file(relayed.root.path("/etc/rc.d/S19dnsmasq")).unwrap();
        refused(&relayed, "address", "Turn off the LAN DHCP server or relay");
    }

    #[test]
    fn multi_wan_blocks_bridging_the_uplink_by_config_or_boot_state() {
        let (_dir, env) = request_env("", "");
        let config = env.root.path("/etc/config/mwan3");
        std::fs::write(&config, "config globals globals\n option enabled 1\n").unwrap();
        refused(&env, "ap", "Multi-WAN");
        std::fs::write(&config, "config globals globals\n option enabled 0\n").unwrap();
        std::fs::write(env.root.path("/etc/rc.d/S19mwan3"), "").unwrap();
        refused(&env, "ap", "Multi-WAN");
    }

    #[test]
    fn preserve_luci_pool_and_router_relay_across_ap_mode() {
        let (dir, mut c) = vlan_root(false, false);
        std::fs::write(dir.path().join("etc/config/dhcp"), "config dhcp\n option interface lan\n option ignore 0\n option dhcpv4 disabled\n list dhcp_option '6,192.168.1.5'\nconfig relay 'mf_lan_relay'\n option local_addr 192.168.1.1\n option server_addr 10.0.0.1\n").unwrap();
        let pool = lan_pools(&mut c).remove(0);
        let _ = keep_router_mode(&mut c, "cfg030f15", Some("vlan1"), "eth1");
        assert!(c.section("dhcp", "mf_lan_relay").is_none());
        let _ = c.set("dhcp", &pool.name, "ignore", "1");
        assert!(put_back_section(&mut c, "dhcp_lan", "dhcp", &pool.name));
        assert_eq!(lan_pools(&mut c), vec![pool]);
        assert!(copy(&mut c, SAVED, "dhcp_relay", "dhcp", "mf_lan_relay"));
        assert_eq!(
            c.get("dhcp", "mf_lan_relay", "server_addr")
                .as_ref()
                .and_then(UciValue::as_str),
            Some("10.0.0.1")
        );
    }

    #[test]
    fn vlan_networks_wait_for_router_mode() {
        let (_both, mut both) = vlan_root(true, true);
        let named = |id: &str, name: &str| (id.to_owned(), name.to_owned());
        assert_eq!(
            blocking_networks(&mut both),
            [named("net1", "Cameras"), named("guest", "Visitors")]
        );
        assert_eq!(
            [
                default_label("guest"),
                default_label("guest2"),
                default_label("net3"),
                default_label("iot")
            ],
            ["Guests", "Guest network 2", "Network 3", "iot"]
        );
        let (_lan, mut lan) = vlan_root(false, false);
        assert_eq!(
            blocking_networks(&mut lan),
            Vec::<(String, String)>::new(),
            "the LAN on VLAN 1 alone is fine"
        );
        // a network LuCI put on a VLAN's device itself (no bridge of its own); one sharing the LAN's device isn't one
        let _ = lan.set_type("network", "iot", "interface");
        let _ = lan.set("network", "iot", "device", "br-lan.9");
        let _ = lan.set_type("network", "lan6", "interface");
        let _ = lan.set("network", "lan6", "device", "br-lan.1");
        assert_eq!(blocking_networks(&mut lan), [named("iot", "iot")]);
    }

    #[test]
    fn a_lan_off_its_bridges_vlans_is_seen() {
        let (_d, mut c) = vlan_root(false, false);
        // the LAN on VLAN 5, which the bridge has no section for
        let _ = c.set("network", "lan", "device", "br-lan.5");
        let on5 = lan_bridge(&mut c).unwrap();
        assert_eq!((on5.vlan, on5.vlans.len()), (None, 2));
        // on the bridge itself, while it has VLANs
        let _ = c.set("network", "lan", "device", "br-lan");
        let on_bridge = lan_bridge(&mut c).unwrap();
        assert_eq!((on_bridge.vlan, on_bridge.vlans.len()), (None, 2));
        // a plain bridge
        let _ = c.delete("network", "vlan1", None);
        let _ = c.delete("network", "vlan9", None);
        let plain = lan_bridge(&mut c).unwrap();
        assert_eq!((plain.vlan, plain.vlans.len()), (None, 0));
    }

    #[test]
    fn the_wan_port_joins_the_lans_vlan_and_leaves_it_again() {
        let (_d, mut c) = vlan_root(false, false);
        let lan = lan_bridge(&mut c).unwrap();
        assert_eq!(lan.brsec, "cfg030f15");
        assert_eq!(lan.vlan.as_deref(), Some("vlan1"));
        let ports =
            |cur: &mut Cursor, sec: &str| as_list(cur.get("network", sec, "ports").as_ref());
        let kept = keep_router_mode(&mut c, &lan.brsec, lan.vlan.as_deref(), "eth1");

        // access point mode: one more port, on VLAN 1 untagged as its primary
        join_bridge(&mut c, &lan.brsec, lan.vlan.as_deref(), "eth1", kept.ports);
        assert_eq!(ports(&mut c, "cfg030f15"), ["lan1", "lan2", "eth1"]);
        assert_eq!(ports(&mut c, "vlan1"), ["lan1:u*", "eth1:u*"]);
        assert_eq!(
            ports(&mut c, "vlan9"),
            ["lan2:u*"],
            "the other VLANs as they were"
        );
        assert_eq!(
            as_list(c.get(SAVED, "network_vlan", "ports").as_ref()),
            ["lan1:u*"],
            "as router mode had it"
        );
        assert_eq!(
            c.get(SAVED, "mode", "vlan")
                .as_ref()
                .and_then(UciValue::as_str),
            Some("vlan1")
        );
        // joining again doesn't add it twice
        join_vlan(&mut c, "vlan1", "eth1");
        assert_eq!(ports(&mut c, "vlan1"), ["lan1:u*", "eth1:u*"]);

        // router mode again: as before
        put_back_bridge(&mut c, Some("eth1"));
        assert_eq!(ports(&mut c, "cfg030f15"), ["lan1", "lan2"]);
        assert_eq!(ports(&mut c, "vlan1"), ["lan1:u*"]);
        assert_eq!(
            c.get("network", "vlan1", "device")
                .as_ref()
                .and_then(UciValue::as_str),
            Some("br-lan")
        );
    }
}
