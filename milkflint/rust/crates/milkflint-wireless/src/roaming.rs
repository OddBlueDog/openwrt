//! Feature "wifi-roaming": `milkflint.roaming`, whether full wpad (with
//! 802.11k/v/r) is installed and usteer running.
//!
//! It also lists the access points usteer knows of (`remote_info`), and
//! syncs usteer after uci edits (stopped and disabled whenever it is off).

use std::sync::Arc;
use std::time::Duration;

use milkflint_sys::uci::{self, UciValue};
use milkflint_sys::{Cmd, Host, Root, Runner};
use milkflint_ubus::{Bus, Call, HandlerError, NO_ARGS, Object, procd};
use serde_json::{Value, json};

use crate::pkgdb;

const USTEER_BIN: &str = "/sbin/usteerd";
const USTEER_INIT: &str = "/etc/init.d/usteer";
/// At most this many nodes are listed.
pub const MAX_NODES: usize = 32;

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
pub fn ft_ifaces(wireless: Option<&uci::Package>) -> Vec<String> {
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

fn installed(root: &Root) -> bool {
    root.is_executable(USTEER_BIN) && root.is_executable(USTEER_INIT)
}

async fn status(host: &Host<impl Runner>, bus: &Bus) -> Value {
    let installed = installed(&host.root);
    let running = installed && procd::running(bus, "usteer").await;
    let ask = async |method: &str| {
        if !running {
            return Vec::new();
        }
        let data: Option<Value> = bus.call("usteer", method, &json!({})).await.ok();
        nodes(data.as_ref())
    };
    json!({
        "wpad_full": pkgdb::full_wpad(&host.root, true),
        "usteer_installed": installed,
        "usteer_running": running,
        "ft_ifaces": ft_ifaces(host.uci("wireless").as_ref()),
        "local_nodes": ask("local_info").await.len(),
        "neighbors": ask("remote_info").await,
    })
}

/// Keeps usteer enabled and running only when it is turned on (its last
/// section says so). One that can't be read says neither: left as it is.
async fn sync(host: &Host<impl Runner>) -> Result<Value, HandlerError> {
    if let Some(e) = uci::unreadable(&host.root, &["usteer"]) {
        return Err(HandlerError::unknown(e.to_string()));
    }
    let usteer = host.uci("usteer");
    let on = usteer
        .as_ref()
        .and_then(|p| p.of_type("usteer").last())
        .is_some_and(|(_, s)| on(s.get_str("enabled")));
    if installed(&host.root) {
        for action in if on {
            ["enable", "restart"]
        } else {
            ["stop", "disable"]
        } {
            let cmd = Cmd::new(USTEER_INIT)
                .arg(action)
                .timeout(Duration::from_secs(50));
            drop(host.run(cmd).await);
        }
    }
    Ok(json!({ "synced": true, "usteer_enabled": on }))
}

/// `milkflint.roaming`.
pub fn objects_with(host: Host<impl Runner + 'static>) -> Vec<Object> {
    let host = Arc::new(host);
    vec![
        Object::new("milkflint.roaming")
            .method_on(&host, "status", NO_ARGS, |h, call: Call, ()| async move {
                Ok::<_, HandlerError>(status(&h, call.bus()).await)
            })
            .method_on_with_timeout(
                &host,
                "sync",
                NO_ARGS,
                Duration::from_secs(120),
                |h, _, ()| async move { sync(&h).await },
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
    use milkflint_sys::uci::Package;
    use milkflint_sys::{FakeClock, FakeRunner, Output};
    use milkflint_ubus::testing::Served;

    use super::*;
    use crate::testing::{executable, says, write};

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
             config wifi-iface 'd'\n\toption mode 'ap'\n\
             config wifi-iface 'e'\n\tlist mode 'ap'\n\toption ieee80211r '1'\n",
        )
        .unwrap();
        assert_eq!(ft_ifaces(Some(&w)), ["a", "b"]);
    }

    #[tokio::test]
    async fn usteer_as_the_page_sees_it() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        let init = |action: &str| format!("{USTEER_INIT} {action}");
        let runner = FakeRunner::new()
            .answer(&init("enable"), Output::ok(""))
            .answer(&init("restart"), Output::ok(""))
            .answer(&init("stop"), Output::failed(1, ""))
            .answer(&init("disable"), Output::ok(""));
        let host = Host::new(root.clone(), runner.clone(), FakeClock::new(0));
        let mut objects = objects_with(host);
        objects.push(says(
            "service",
            "list",
            || json!({ "usteer": { "instances": { "instance1": { "running": true } } } }),
        ));
        objects.push(
            says("usteer", "local_info", || json!({ "a#b": {}, "a#c": {} })).method(
                "remote_info",
                NO_ARGS,
                |_, _: Value| async { Ok::<_, HandlerError>(json!({ "ap2": { "freq": 2412 } })) },
            ),
        );
        let bus = Served::new(objects).await.unwrap();
        let call = async |method: &str| {
            let reply = bus.call("milkflint.roaming", method, json!({})).await;
            reply.unwrap()
        };
        // not installed: nothing to run or ask
        assert_eq!(
            call("sync").await,
            json!({ "synced": true, "usteer_enabled": false })
        );
        assert_eq!(
            call("status").await,
            json!({ "wpad_full": null, "usteer_installed": false, "usteer_running": false, "ft_ifaces": [],
                    "local_nodes": 0, "neighbors": [] })
        );
        assert_eq!(runner.seen().len(), 0);

        executable(&root, USTEER_BIN);
        executable(&root, USTEER_INIT);
        write(
            &root,
            "/etc/config/wireless",
            "config wifi-iface 'a'\n\toption ieee80211r '1'\n",
        );
        let status = call("status").await;
        assert_eq!(status["usteer_running"], true);
        assert_eq!(status["local_nodes"], 2);
        assert_eq!(status["neighbors"][0]["freq"], 2412);
        assert_eq!(status["ft_ifaces"], json!(["a"]));

        let usteer = |on: u8| {
            format!("config usteer\n\toption enabled '1'\nconfig usteer\n\toption enabled '{on}'\n")
        };
        write(&root, "/etc/config/usteer", usteer(1));
        assert_eq!(call("sync").await["usteer_enabled"], true);
        write(&root, "/etc/config/usteer", usteer(0));
        assert_eq!(call("sync").await["usteer_enabled"], false);
        let unfinished = format!("{}config usteer 'odd\n", usteer(1));
        write(&root, "/etc/config/usteer", unfinished);
        let said = bus.call("milkflint.roaming", "sync", json!({})).await;
        assert!(said.is_err(), "{said:?}");
        let ran: Vec<String> = runner.seen().iter().map(Cmd::display).collect();
        assert_eq!(ran, ["enable", "restart", "stop", "disable"].map(init));
    }
}
