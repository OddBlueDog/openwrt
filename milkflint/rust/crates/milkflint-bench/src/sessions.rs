//! `bench-sessions SID...`: ends members' rpcd sessions.
//!
//! The sessions of members that left or were taken off, or whose bench
//! closed. The bench starts it in the background (as the plugin had to:
//! rpcd couldn't take a call to its own session object while it answered
//! one). Arguments that aren't a session id (32 lower-case hex digits) are
//! passed over; it always exits 0.

use std::ffi::OsString;
use std::time::Duration;

use milkflint_ubus::Bus;
use serde_json::{Value, json};

use crate::model::valid_sid;

/// How long to wait for ubusd (ucode's `connect()` failed at once when it
/// wasn't there).
const CONNECT: Duration = Duration::from_secs(5);

/// The session ids among `args`, in their order.
pub fn sids(args: &[OsString]) -> Vec<String> {
    args.iter()
        .filter_map(|a| a.to_str())
        .filter(|s| valid_sid(s))
        .map(str::to_owned)
        .collect()
}

/// Ends each of `sids` (`session destroy`) once `bus` is there; a failed
/// call is passed over.
pub async fn end(bus: &Bus, sids: &[String]) {
    if sids.is_empty() || bus.connected(CONNECT).await.is_err() {
        return;
    }
    for sid in sids {
        let done: Result<Value, _> = bus
            .call("session", "destroy", &json!({ "ubus_rpc_session": sid }))
            .await;
        drop(done);
    }
}

/// `bench-sessions`.
pub fn main(args: &[OsString]) -> u8 {
    let list = sids(args);
    milkflint_sys::block_on(async move {
        let bus = Bus::start(Vec::new());
        end(&bus, &list).await;
        bus.stop();
        0
    })
    .unwrap_or(1)
}

#[cfg(test)]
#[allow(
    clippy::panic_in_result_fn,
    clippy::let_underscore_must_use,
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    clippy::unwrap_used,
    reason = "tests"
)]
mod tests {
    use super::*;
    use milkflint_ubus::testing::FakeUbusd;
    use milkflint_ubus::{HandlerError, Object};
    use std::sync::{Arc, Mutex};

    #[test]
    fn only_session_ids() {
        let args: Vec<OsString> = [
            "0123456789abcdef0123456789abcdef",
            "0123456789ABCDEF0123456789ABCDEF",
            "0123456789abcdef0123456789abcde",
            "0123456789abcdef0123456789abcdef0",
            "; reboot",
            "",
            "fedcba9876543210fedcba9876543210",
        ]
        .iter()
        .map(OsString::from)
        .collect();
        assert_eq!(
            sids(&args),
            [
                "0123456789abcdef0123456789abcdef",
                "fedcba9876543210fedcba9876543210"
            ]
        );
        // none to end: nothing to wait for
        assert_eq!(main(&["; reboot".into()]), 0);
    }

    #[tokio::test]
    async fn each_session_is_destroyed() {
        const DESTROY: &milkflint_ubus::Policy =
            &[("ubus_rpc_session", milkflint_ubus::ArgType::String)];
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&seen);
        // the session named is the call's (rpcd's session methods take it so)
        let session = Object::new("session").method("destroy", DESTROY, move |c, _a: Value| {
            log.lock()
                .unwrap()
                .push(c.session().unwrap_or("").to_owned());
            async { Ok::<_, HandlerError>(json!({})) }
        });
        let broker = FakeUbusd::start().unwrap();
        let server = Bus::start_at(broker.path(), vec![session]);
        server.connected(Duration::from_secs(5)).await.unwrap();
        let client = Bus::start_at(broker.path(), Vec::new());
        end(&client, &["a".repeat(32), "b".repeat(32)]).await;
        assert_eq!(*seen.lock().unwrap(), vec!["a".repeat(32), "b".repeat(32)]);
        client.stop();
        server.stop();
    }
}
