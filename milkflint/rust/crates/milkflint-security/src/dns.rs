//! Feature "dns": `milkflint.dns` status.
//!
//! Reports whether AdGuard's `dnsproxy` is installed and running, and any
//! outside DNS program on this router that devices' lookups reach (via
//! [`milkflint_sys::dns_path`]). Replaces `features/dns/rpcd.uc` and
//! `features/dns/bin/dns-path.uc`.

use std::sync::Arc;

use milkflint_sys::Root;
use milkflint_sys::dns_path::{DnsPath, Outside};
use milkflint_ubus::{Call, HandlerError, NO_ARGS, Object};
use serde::Serialize;
use serde_json::{Value, json};

const DNSPROXY_INIT: &str = "/etc/init.d/dnsproxy";

/// Reply of `milkflint.dns status`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Status {
    pub installed: bool,
    pub running: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outside: Option<Outside>,
}

/// Whether `service.list` says any instance of `dnsproxy` is running.
pub fn dnsproxy_running(svc: Option<&Value>) -> bool {
    svc.and_then(|v| v.get("dnsproxy"))
        .and_then(|v| v.get("instances"))
        .and_then(Value::as_object)
        .is_some_and(|instances| {
            instances
                .values()
                .any(|inst| inst.get("running").and_then(Value::as_bool) == Some(true))
        })
}

async fn status(root: &Root, call: Call) -> Result<Status, HandlerError> {
    let installed = root.is_executable(DNSPROXY_INIT);
    let running = if installed {
        let svc: Option<Value> = call
            .bus()
            .call("service", "list", &json!({ "name": "dnsproxy" }))
            .await
            .ok();
        dnsproxy_running(svc.as_ref())
    } else {
        false
    };
    let outside = DnsPath::default().lookups(root).outside;
    Ok(Status {
        installed,
        running,
        outside,
    })
}

/// `milkflint.dns` with an injectable filesystem root (for tests).
pub fn objects_with(root: Root) -> Vec<Object> {
    vec![Object::new("milkflint.dns").method_on(
        &Arc::new(root),
        "status",
        NO_ARGS,
        |root, call, (): ()| async move { status(&root, call).await },
    )]
}

/// `milkflint.dns` against the router's own filesystem.
pub fn objects() -> Vec<Object> {
    objects_with(Root::system())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, reason = "tests")]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt as _;
    use std::time::Duration;

    use milkflint_ubus::Bus;
    use milkflint_ubus::testing::FakeUbusd;
    use serde_json::{Value, json};
    use tempfile::tempdir;

    use super::*;

    #[test]
    fn dnsproxy_running_checks_instances() {
        assert!(!dnsproxy_running(None));
        assert!(!dnsproxy_running(Some(&json!({}))));
        assert!(!dnsproxy_running(Some(&json!({
            "dnsproxy": { "instances": { "main": { "running": false } } }
        }))));
        assert!(dnsproxy_running(Some(&json!({
            "dnsproxy": { "instances": { "a": { "running": false }, "b": { "running": true } } }
        }))));
    }

    #[tokio::test]
    async fn status_reports_installed_running_and_omits_outside_when_none() {
        const LIST_POLICY: &milkflint_ubus::Policy = &[("name", milkflint_ubus::ArgType::String)];
        let dir = tempdir().unwrap();
        let init = dir.path().join("etc/init.d/dnsproxy");
        fs::create_dir_all(init.parent().unwrap()).unwrap();
        fs::write(&init, "#!/bin/sh\n").unwrap();
        fs::set_permissions(&init, fs::Permissions::from_mode(0o755)).unwrap();

        let service = Object::new("service").method("list", LIST_POLICY, |_c, _a: Value| async {
            Ok::<_, HandlerError>(json!({
                "dnsproxy": { "instances": { "instance1": { "running": true } } }
            }))
        });
        let broker = FakeUbusd::start().unwrap();
        let mut objs = objects_with(Root::at(dir.path()));
        objs.push(service);
        let server = Bus::start_at(broker.path(), objs);
        server.connected(Duration::from_secs(5)).await.unwrap();
        let client = Bus::start_at(broker.path(), Vec::new());
        client.connected(Duration::from_secs(5)).await.unwrap();

        let reply: Value = client
            .call("milkflint.dns", "status", &json!({}))
            .await
            .unwrap();
        assert_eq!(reply, json!({ "installed": true, "running": true }));
        client.stop();
        server.stop();
    }

    #[tokio::test]
    async fn status_not_installed_never_marks_running() {
        let dir = tempdir().unwrap();
        let broker = FakeUbusd::start().unwrap();
        let server = Bus::start_at(broker.path(), objects_with(Root::at(dir.path())));
        server.connected(Duration::from_secs(5)).await.unwrap();
        let client = Bus::start_at(broker.path(), Vec::new());
        client.connected(Duration::from_secs(5)).await.unwrap();

        let reply: Value = client
            .call("milkflint.dns", "status", &json!({}))
            .await
            .unwrap();
        assert_eq!(reply, json!({ "installed": false, "running": false }));
        client.stop();
        server.stop();
    }
}
