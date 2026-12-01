//! Feature "wifi-roaming": `milkflint.roaming`, whether full wpad (with
//! 802.11k/v/r) is installed and usteer running.
//!
//! It also lists the access points usteer knows of (`remote_info`), and
//! syncs usteer after uci edits (stopped and disabled whenever it is off).
//! Replaces `features/wifi-roaming/rpcd.uc`.

use std::sync::Arc;
use std::time::Duration;

use milkflint_core::uc::truthy;
use milkflint_sys::uci::{Uci, UciValue};
use milkflint_sys::{Cmd, Root, Runner, SystemRunner};
use milkflint_ubus::{Bus, Call, HandlerError, NO_ARGS, Object};
use serde_json::{Value, json};

use crate::pkgdb;

const USTEER_BIN: &str = "/sbin/usteerd";
const USTEER_INIT: &str = "/etc/init.d/usteer";
/// At most this many nodes are listed.
pub const MAX_NODES: usize = 32;

/// Whether a procd service has a running instance.
pub async fn service_running(bus: &Bus, name: &str) -> bool {
    let svc: Option<Value> = bus
        .call("service", "list", &json!({ "name": name }))
        .await
        .ok();
    svc.as_ref()
        .and_then(|s| s.get(name))
        .and_then(|s| s.get("instances"))
        .and_then(Value::as_object)
        .is_some_and(|i| {
            i.values()
                .any(|inst| inst.get("running").is_some_and(truthy))
        })
}

/// `'1'` or `'true'`.
pub fn on(v: Option<&str>) -> bool {
    matches!(v, Some("1" | "true"))
}

fn int_or_null(v: Option<&Value>) -> Value {
    v.and_then(Value::as_i64).map_or(Value::Null, Value::from)
}

fn string_or_null(v: Option<&Value>) -> Value {
    v.filter(|v| v.is_string()).cloned().unwrap_or(Value::Null)
}

/// usteer's `local_info`/`remote_info` reply as the page lists it: up to
/// [`MAX_NODES`] nodes, each field null unless it has its type.
pub fn nodes(data: Option<&Value>) -> Vec<Value> {
    data.and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter(|(_, info)| info.is_object())
        .take(MAX_NODES)
        .map(|(node, info)| {
            json!({
                "node": node,
                "bssid": string_or_null(info.get("bssid")),
                "ssid": string_or_null(info.get("ssid")),
                "freq": int_or_null(info.get("freq")),
                "n_assoc": int_or_null(info.get("n_assoc")),
                "load": int_or_null(info.get("load")),
                "noise": int_or_null(info.get("noise")),
            })
        })
        .collect()
}

/// The access-point interfaces with fast transition (802.11r) on.
pub fn ft_ifaces(wireless: Option<&milkflint_sys::uci::Package>) -> Vec<String> {
    wireless
        .into_iter()
        .flat_map(|w| w.of_type("wifi-iface"))
        .filter(|(_, s)| {
            // a mode that isn't ap (a list counts as one) is left out
            let not_ap = match s.get("mode") {
                Some(UciValue::Single(m)) => !m.is_empty() && m != "ap",
                Some(UciValue::List(_)) => true,
                None => false,
            };
            !not_ap && on(s.get_str("ieee80211r"))
        })
        .map(|(_, s)| s.name.clone())
        .collect()
}

#[derive(Debug)]
struct Roaming<R> {
    root: Root,
    runner: R,
}

impl<R: Runner> Roaming<R> {
    fn installed(&self) -> bool {
        self.root.is_executable(USTEER_BIN) && self.root.is_executable(USTEER_INIT)
    }

    /// The last usteer section's `enabled`.
    fn enabled(&self) -> bool {
        let usteer = Uci::new(self.root.clone()).load("usteer").ok().flatten();
        usteer
            .as_ref()
            .and_then(|p| p.of_type("usteer").last())
            .is_some_and(|(_, s)| on(s.get_str("enabled")))
    }

    async fn status(&self, bus: &Bus) -> Value {
        let installed = self.installed();
        let running = installed && service_running(bus, "usteer").await;
        let ask = |method: &'static str| async move {
            let data: Option<Value> = bus.call("usteer", method, &json!({})).await.ok();
            nodes(data.as_ref())
        };
        let (local, neighbors) = if running {
            (ask("local_info").await.len(), ask("remote_info").await)
        } else {
            (0, Vec::new())
        };
        let wireless = Uci::new(self.root.clone()).load("wireless").ok().flatten();
        json!({
            "wpad_full": pkgdb::full_wpad(&self.root, true),
            "usteer_installed": installed,
            "usteer_running": running,
            "ft_ifaces": ft_ifaces(wireless.as_ref()),
            "local_nodes": local,
            "neighbors": neighbors,
        })
    }

    /// Keeps usteer enabled and running only when it is turned on.
    async fn sync(&self) -> Value {
        let on = self.enabled();
        if self.installed() {
            let actions: &[&str] = if on {
                &["enable", "restart"]
            } else {
                &["stop", "disable"]
            };
            for a in actions {
                let cmd = Cmd::new(USTEER_INIT)
                    .arg(*a)
                    .timeout(Duration::from_secs(50));
                let _: Option<_> = self.runner.run(cmd).await.ok();
            }
        }
        json!({ "synced": true, "usteer_enabled": on })
    }
}

/// `milkflint.roaming`.
pub fn objects_with<R: Runner + 'static>(root: Root, runner: R) -> Vec<Object> {
    let roaming = Arc::new(Roaming { root, runner });
    vec![
        Object::new("milkflint.roaming")
            .method_on(&roaming, "status", NO_ARGS, |r, call: Call, ()| async move {
                Ok::<_, HandlerError>(r.status(call.bus()).await)
            })
            .method_on_with_timeout(&roaming, "sync", NO_ARGS, Duration::from_secs(120), |r, _, ()| async move {
                Ok::<_, HandlerError>(r.sync().await)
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

    #[test]
    fn usteer_nodes() {
        let data = json!({
            "ap1#lan": { "bssid": "02:00:00:00:00:01", "ssid": "Home", "freq": 5180, "n_assoc": 2, "load": 10.5, "noise": -95 },
            "bad": 5,
            "ap2": { "bssid": 7, "freq": "2412" }
        });
        assert_eq!(
            Value::Array(nodes(Some(&data))),
            json!([
                { "node": "ap1#lan", "bssid": "02:00:00:00:00:01", "ssid": "Home", "freq": 5180, "n_assoc": 2, "load": null, "noise": -95 },
                { "node": "ap2", "bssid": null, "ssid": null, "freq": null, "n_assoc": null, "load": null, "noise": null }
            ])
        );
        let many: serde_json::Map<String, Value> =
            (0..40).map(|i| (format!("n{i}"), json!({}))).collect();
        assert_eq!(nodes(Some(&Value::Object(many))).len(), 32);
        assert_eq!(nodes(Some(&json!([1]))), Vec::<Value>::new());
    }

    #[test]
    fn fast_transition() {
        let w = Package::parse(
            "wireless",
            "config wifi-iface 'a'\n\toption ieee80211r '1'\n\
             config wifi-iface 'b'\n\toption mode 'ap'\n\toption ieee80211r 'true'\n\
             config wifi-iface 'c'\n\toption mode 'sta'\n\toption ieee80211r '1'\n\
             config wifi-iface 'd'\n\toption mode 'ap'\n",
        )
        .unwrap();
        assert_eq!(ft_ifaces(Some(&w)), ["a", "b"]);
    }
}
