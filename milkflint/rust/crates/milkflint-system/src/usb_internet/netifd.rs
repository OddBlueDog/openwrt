//! The router's side of a USB connection: the interfaces netifd has for one,
//! and what's asked of netifd about them. All of them are netifd's own
//! protocols (`qmi`, `mbim`, `dhcp`), which `LuCI` shows too.

use milkflint_sys::uci::{Cursor, Uci};
use milkflint_sys::{Cmd, Host, Root, Runner};
use serde_json::Value;

use super::usb::{Found, Kind};

const UBUS: &str = "/bin/ubus";
const UCI: &str = "/sbin/uci";
/// Set on an interface the pages made for the USB port (ui's
/// usb-internet/model.ts writes it): a phone's is only `dhcp` to netifd.
const MARK: &str = "mf_usb";

/// An interface that uses what's on the USB port.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Interface {
    pub name: String,
    pub proto: String,
    pub device: String,
    /// `mf_usb` is on.
    pub marked: bool,
    /// May be used away from the home network (`allow_roaming`, as
    /// netifd's `mbim` reads it; `qmi` has no such option).
    pub roaming: bool,
    /// Has a PIN of its own (set in `LuCI`), which netifd sends by itself.
    pub own_pin: bool,
}

impl Interface {
    /// Whether it's this modem's kind of interface.
    pub fn serves(&self, kind: Kind) -> bool {
        matches!(
            (self.proto.as_str(), kind),
            ("qmi", Kind::Qmi) | ("mbim", Kind::Mbim)
        )
    }
}

/// Every enabled interface for something on the USB port.
pub fn interfaces(root: &Root) -> Vec<Interface> {
    let Ok(Some(network)) = Uci::new(root.clone()).load("network") else {
        return Vec::new();
    };
    // As the page reads these switches. An explicit "0" on a wired WAN
    // must not let a phone's plug event replace its device.
    let on = |value: Option<&str>| matches!(value, Some("1" | "true" | "yes" | "on" | "enabled"));
    network
        .of_type("interface")
        .map(|(_, s)| s)
        // netifd's config_parse_interface skips only the literal "1".
        .filter(|s| s.get_str("disabled") != Some("1"))
        .filter_map(|s| {
            let proto = s.get_str("proto")?;
            let marked = on(s.get_str(MARK));
            (matches!(proto, "qmi" | "mbim") || (marked && proto == "dhcp")).then(|| Interface {
                name: s.name.clone(),
                proto: proto.to_owned(),
                device: s.get_str("device").unwrap_or_default().to_owned(),
                marked,
                roaming: on(s.get_str("allow_roaming")),
                own_pin: s.get_str("pincode").is_some_and(|p| !p.is_empty()),
            })
        })
        .collect()
}

/// An interface as netifd has it now; all false when netifd can't say.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct State {
    pub up: bool,
    pub pending: bool,
}

/// `interface` as netifd has it. Up only by its own protocol: just after a
/// save netifd can still be running what the section was before (the WAN
/// port's DHCP), which is no connection of the modem's.
pub async fn state(runner: &impl Runner, interface: &Interface) -> State {
    let Ok(out) = runner.run(interface_call(&interface.name, "status")).await else {
        return State::default();
    };
    let json: Value = serde_json::from_slice(&out.stdout).unwrap_or_default();
    let is = |key: &str| json.get(key).and_then(Value::as_bool) == Some(true);
    let same = json.get("proto").and_then(Value::as_str) == Some(interface.proto.as_str());
    State {
        up: same && is("up"),
        pending: same && is("pending"),
    }
}

/// The next MBIM transaction of a connection netifd holds open (mbim.sh
/// keeps it in the interface's state).
pub async fn mbim_transaction(runner: &impl Runner, name: &str) -> Option<u32> {
    let get = Cmd::new(UCI).args([
        "-P",
        "/var/state",
        "-q",
        "get",
        &format!("network.{name}.tid"),
    ]);
    let out = runner.run(get).await.ok()?;
    out.stdout_text().trim().parse().ok()
}

/// Keeps the next transaction where netifd looks for it when the connection
/// ends. The old one is taken out first, as its `uci_toggle_state` does: each
/// `set` alone would add a line to the state file.
pub async fn set_mbim_transaction(runner: &impl Runner, name: &str, tid: u32) {
    let set = Cmd::new(UCI)
        .args(["-P", "/var/state", "batch"])
        .stdin(format!(
            "revert network.{name}.tid\nset network.{name}.tid={tid}\n"
        ));
    quietly(runner, set).await;
}

async fn quietly(runner: &impl Runner, cmd: Cmd) {
    let what = cmd.display();
    if let Err(e) = runner.run(cmd).await {
        tracing::warn!("{what}: {e}");
    }
}

fn interface_call(name: &str, method: &str) -> Cmd {
    Cmd::new(UBUS).args(["call", &format!("network.interface.{name}"), method])
}

/// Ends any attempt netifd is making, so the modem is free to be asked.
pub async fn down(runner: &impl Runner, name: &str) {
    quietly(runner, interface_call(name, "down")).await;
}

/// Starts it again. A modem that went away left it marked unavailable, which
/// only its protocol's side can undo (netifd-proto.sh's
/// `proto_set_available`).
pub async fn up(runner: &impl Runner, name: &str) {
    let available = serde_json::json!({ "interface": name, "action": 5, "available": true });
    let notify = Cmd::new(UBUS).args(["call", "network.interface", "notify_proto"]);
    quietly(runner, notify.arg(available.to_string())).await;
    quietly(runner, interface_call(name, "up")).await;
}

/// Points the pages' interfaces at the device that's there now: another phone
/// (or a modem plugged in again) can come under another name.
pub async fn follow<R: Runner>(host: &Host<R>, found: &Found) {
    let mut uci = Cursor::new(host.root.clone());
    let mut changed = false;
    for i in interfaces(&host.root) {
        let same_sort = match i.proto.as_str() {
            "dhcp" => !found.kind.is_modem(),
            _ => i.serves(found.kind),
        };
        if i.marked && same_sort && i.device != found.device {
            changed |= uci.set("network", &i.name, "device", &found.device);
        }
    }
    if !changed {
        return;
    }
    let runner = &*host.runner;
    match uci.commit(&[], runner).await {
        Ok(()) => quietly(runner, Cmd::new(UBUS).args(["call", "network", "reload"])).await,
        Err(e) => tracing::warn!("network: {e}"),
    }
}
