//! Feature "upnp": `milkflint.upnp`, the port mappings devices have opened.
//!
//! Through `UPnP` / NAT-PMP (miniupnpd's lease file), the IPv6 ports they
//! opened to themselves (its pinhole lease file), and clearing both.
//! Replaces `features/upnp/rpcd.uc`.

use std::sync::Arc;
use std::time::Duration;

use milkflint_core::{inet, uc};
use milkflint_sys::uci::Uci;
use milkflint_sys::{Clock, Cmd, Root, Runner, SystemClock, SystemRunner};
use milkflint_ubus::{Call, HandlerError, NO_ARGS, Object};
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
struct Upnp<R, C> {
    root: Root,
    runner: R,
    clock: C,
}

impl<R: Runner, C: Clock> Upnp<R, C> {
    /// The lease files: the IPv4 one (its default when unset) and the IPv6
    /// one (none when unset: miniupnpd keeps none then).
    fn lease_files(&self) -> (String, Option<String>) {
        let upnpd = Uci::new(self.root.clone()).load("upnpd").ok().flatten();
        let get = |o: &str| {
            upnpd
                .as_ref()
                .and_then(|p| p.get_str("config", o))
                .map(str::to_owned)
        };
        (
            get("upnp_lease_file")
                .filter(|f| !f.is_empty())
                .unwrap_or_else(|| DEFAULT_LEASES.to_owned()),
            get("upnp_lease_file6").filter(|f| !f.is_empty()),
        )
    }

    fn list(&self) -> Value {
        let (v4, v6) = self.lease_files();
        let now = i64::try_from(self.clock.unix_secs()).unwrap_or(i64::MAX);
        let read = |p: &str| self.root.read(p).ok().flatten().unwrap_or_default();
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
        let _: Option<_> = self.runner.run(service("stop")).await.ok();
        for f in std::iter::once(v4).chain(v6) {
            // gone already is fine
            std::fs::remove_file(self.root.path(f)).unwrap_or(());
        }
        let _: Option<_> = self.runner.run(service("start")).await.ok();
        json!({ "cleared": true })
    }
}

/// `milkflint.upnp`.
pub fn objects_with<R: Runner + 'static, C: Clock + 'static>(
    root: Root,
    runner: R,
    clock: C,
) -> Vec<Object> {
    let u = Arc::new(Upnp {
        root,
        runner,
        clock,
    });
    let c = Arc::clone(&u);
    vec![
        Object::new("milkflint.upnp")
            .method("mappings", NO_ARGS, move |_: Call, (): ()| {
                let s = Arc::clone(&u);
                async move { Ok::<_, HandlerError>(s.list()) }
            })
            .method_with_timeout(
                "clear",
                NO_ARGS,
                Duration::from_secs(75),
                move |_: Call, (): ()| {
                    let s = Arc::clone(&c);
                    async move { Ok::<_, HandlerError>(s.clear().await) }
                },
            ),
    ]
}

/// The feature's objects, on the router.
pub fn objects() -> Vec<Object> {
    objects_with(Root::system(), SystemRunner, SystemClock)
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
}
