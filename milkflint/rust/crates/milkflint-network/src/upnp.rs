//! Feature "upnp": `milkflint.upnp`, the port mappings devices have opened.
//!
//! Through `UPnP` / NAT-PMP (miniupnpd's lease file), the IPv6 ports they
//! opened to themselves (its pinhole lease file), and clearing both.
//! Replaces `features/upnp/rpcd.uc`.

use std::sync::Arc;
use std::time::Duration;

use milkflint_core::{inet, uc};
use milkflint_sys::{Cmd, Host, Runner};
use milkflint_ubus::{HandlerError, NO_ARGS, Object};
use serde_json::{Value, json};

/// miniupnpd's default IPv4 lease file.
pub const DEFAULT_LEASES: &str = "/var/run/miniupnpd.leases";

/// Seconds left by the router's clock; `None` (null): it never expires.
pub fn remaining(expires: uc::Num, now: i64) -> Option<Value> {
    (expires.as_f64() > 0.0).then(|| match expires {
        uc::Num::Int(e) => Value::from(e.saturating_sub(now).max(0)),
        // a double or a huge one, as ucode subtracted it
        other => {
            let e = other.as_f64();
            #[allow(clippy::cast_precision_loss, reason = "ucode's own double arithmetic")]
            let now_f = now as f64;
            if e > now_f {
                serde_json::Number::from_f64(e - now_f).map_or(Value::Null, Value::Number)
            } else {
                Value::from(0)
            }
        }
    })
}

fn number(text: &str) -> Value {
    uc::to_number(text).to_json().unwrap_or(Value::Null)
}

/// `PROTO:EXT_PORT:INT_IP:INT_PORT:EXPIRES:DESCRIPTION` lines.
pub fn mappings(text: &str, now: i64) -> Vec<Value> {
    text.split('\n')
        .filter_map(|line| {
            let f: Vec<&str> = line.splitn(6, ':').collect();
            let [proto, ext, addr, int, expires, desc] = f.as_slice() else {
                return None;
            };
            Some(json!({
                "proto": proto,
                "ext_port": number(ext),
                "int_addr": addr,
                "int_port": number(int),
                "remaining": remaining(uc::to_number(expires), now),
                "description": desc,
            }))
        })
        .collect()
}

/// `PROTO;INT_IP;INT_PORT;REM_IP;REM_PORT;UID;EXPIRES;DESCRIPTION` lines.
///
/// miniupnpd's `upnppinhole.c`; an empty `REM_IP` and `REM_PORT` 0 mean
/// anyone. Addresses as the router writes them elsewhere, so the page can
/// name the device.
pub fn pinholes(text: &str, now: i64) -> Vec<Value> {
    text.split('\n')
        .filter_map(|line| {
            let f: Vec<&str> = line.splitn(8, ';').collect();
            let [proto, addr, port, rem, rem_port, _uid, expires, desc] = f.as_slice() else {
                return None;
            };
            Some(json!({
                "proto": proto,
                "int_addr": inet::canonical(addr),
                "int_port": number(port),
                "rem_addr": (!rem.is_empty()).then(|| inet::canonical(rem)),
                "rem_port": number(rem_port),
                "remaining": remaining(uc::to_number(expires), now),
                "description": uc::trim(desc),
            }))
        })
        .collect()
}

#[derive(Debug)]
struct Upnp<R>(Host<R>);

impl<R: Runner> Upnp<R> {
    /// The lease files: the IPv4 one (its default when unset) and the IPv6
    /// one (none when unset: miniupnpd keeps none then).
    fn lease_files(&self) -> (String, Option<String>) {
        let upnpd = self.0.uci("upnpd");
        let get = |o: &str| {
            let file = upnpd.as_ref()?.get_str("config", o)?;
            (!file.is_empty()).then(|| file.to_owned())
        };
        (
            get("upnp_lease_file").unwrap_or_else(|| DEFAULT_LEASES.to_owned()),
            get("upnp_lease_file6"),
        )
    }

    fn list(&self) -> Value {
        let (v4, v6) = self.lease_files();
        let now = self.0.now();
        // a device writes its own description, in whatever encoding it has
        let read = |p: &str| self.0.root.read_lossy(p).unwrap_or_default();
        json!({
            "mappings": mappings(&read(&v4), now),
            "pinholes": pinholes(&v6.map_or_else(String::new, |p| read(&p)), now),
        })
    }

    /// Stopping miniupnpd flushes its firewall chains, but it restores every
    /// mapping and pinhole in its lease files when it starts, so they go in
    /// between.
    async fn clear(&self) -> Value {
        let (v4, v6) = self.lease_files();
        let service = |action: &str| {
            Cmd::new("/etc/init.d/miniupnpd")
                .arg(action)
                .timeout(Duration::from_secs(30))
        };
        drop(self.0.run(service("stop")).await);
        for f in std::iter::once(v4).chain(v6) {
            self.0.root.remove(f);
        }
        drop(self.0.run(service("start")).await);
        json!({ "cleared": true })
    }
}

/// `milkflint.upnp`.
pub fn objects_with<R: Runner + 'static>(host: Host<R>) -> Vec<Object> {
    let upnp = Arc::new(Upnp(host));
    let slow = Duration::from_secs(75);
    vec![
        Object::new("milkflint.upnp")
            .method_on(&upnp, "mappings", NO_ARGS, |u, _, (): ()| async move {
                Ok::<_, HandlerError>(u.list())
            })
            .method_on_with_timeout(&upnp, "clear", NO_ARGS, slow, |u, _, (): ()| async move {
                Ok::<_, HandlerError>(u.clear().await)
            }),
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
    use super::*;
    use crate::tests::{ran, write};
    use milkflint_sys::{FakeClock, FakeRunner, Output, Root};
    use milkflint_ubus::testing::Served;

    #[test]
    fn lease_lines() {
        let m = mappings(
            "UDP:4500:192.168.1.37:4500:1000:IPsec: NAT-T\nTCP:80:192.168.1.5:8080:0:web\nbad:line\n",
            400,
        );
        assert_eq!(
            Value::Array(m),
            json!([
                { "proto": "UDP", "ext_port": 4500, "int_addr": "192.168.1.37", "int_port": 4500, "remaining": 600, "description": "IPsec: NAT-T" },
                { "proto": "TCP", "ext_port": 80, "int_addr": "192.168.1.5", "int_port": 8080, "remaining": null, "description": "web" },
            ])
        );
        assert_eq!(
            mappings("TCP:1:a:2:300:x", 400)[0]["remaining"],
            0,
            "expired"
        );
        assert_eq!(mappings("TCP:x:a:2:y:z", 400)[0]["remaining"], Value::Null);
        let p = pinholes("UDP;2001:0db8::0005;5000;;0;7;900;  game \nshort;line", 400);
        assert_eq!(
            Value::Array(p),
            json!([{ "proto": "UDP", "int_addr": "2001:db8::5", "int_port": 5000, "rem_addr": null, "rem_port": 0, "remaining": 500, "description": "game" }])
        );
        assert_eq!(
            pinholes("TCP;nonsense;1;fe80:0::1;2;3;0;d", 0)[0]["int_addr"],
            "nonsense"
        );
        assert_eq!(
            pinholes("TCP;nonsense;1;fe80:0::1;2;3;0;d", 0)[0]["rem_addr"],
            "fe80::1"
        );
    }

    /// The object, on a router with these files.
    async fn served(root: &Root, runner: &FakeRunner) -> Served {
        let objects = objects_with(Host::new(root.clone(), runner.clone(), FakeClock::new(400)));
        Served::new(objects).await.unwrap()
    }

    #[tokio::test]
    async fn a_description_that_is_not_utf8_hides_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        // a device of Latin-1 days: "Caméra"
        write(
            &root,
            DEFAULT_LEASES,
            b"TCP:80:192.168.1.5:80:0:Cam\xe9ra\nUDP:9:192.168.1.6:9:0:game\n",
        );
        let u = served(&root, &FakeRunner::new()).await;
        let list = u
            .call("milkflint.upnp", "mappings", json!({}))
            .await
            .unwrap();
        assert_eq!(list["mappings"][0]["description"], "Cam\u{fffd}ra");
        assert_eq!(list["mappings"][1]["int_addr"], "192.168.1.6");
    }

    #[test]
    fn a_time_left_as_ucode_worked_it_out() {
        assert_eq!(remaining(uc::to_number("1.5"), 1), Some(json!(0.5)));
        assert_eq!(remaining(uc::to_number("1e20"), 400), Some(json!(1e20)));
        assert_eq!(remaining(uc::to_number("399.5"), 400), Some(json!(0)));
        assert_eq!(remaining(uc::to_number("-5"), 400), None);
    }

    #[tokio::test]
    async fn clearing_takes_the_leases_away_while_the_service_is_stopped() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        let init = "/etc/init.d/miniupnpd";
        let config = |file, file6| {
            let text = format!(
                "config upnpd 'config'\n\toption upnp_lease_file '{file}'\n\toption upnp_lease_file6 '{file6}'\n"
            );
            write(&root, "/etc/config/upnpd", text);
        };
        let leases = |file| write(&root, file, "TCP:80:192.168.1.5:80:0:web\n");
        leases(DEFAULT_LEASES);
        leases("/tmp/v4");
        write(&root, "/tmp/v6", "TCP;2001:db8::5;80;;0;1;0;web\n");
        let runner = FakeRunner::new()
            .answer(init, Output::ok(""))
            .answer(init, Output::ok(""));
        let u = served(&root, &runner).await;
        let ask = async |method| u.call("milkflint.upnp", method, json!({})).await.unwrap();
        config("/tmp/v4", "/tmp/v6");
        assert_eq!(
            ask("mappings").await["pinholes"][0]["int_addr"],
            "2001:db8::5"
        );
        assert_eq!(ask("clear").await, json!({ "cleared": true }));
        assert_eq!(
            ask("mappings").await,
            json!({ "mappings": [], "pinholes": [] })
        );
        assert_eq!(
            ran(&runner),
            [format!("{init} stop"), format!("{init} start")]
        );
        assert_eq!(root.list("/tmp"), Vec::<String>::new());
        // the usual file when the settings name none, and no IPv6 one
        assert!(root.exists(DEFAULT_LEASES));
        config("", "");
        assert_eq!(ask("mappings").await["mappings"][0]["int_port"], 80);
        let _: Value = ask("clear").await;
        assert!(!root.exists(DEFAULT_LEASES));
    }
}
