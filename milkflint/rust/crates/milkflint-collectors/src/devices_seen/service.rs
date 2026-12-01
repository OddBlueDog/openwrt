//! The feature's handler: the record, read.

use std::sync::Arc;

use milkflint_sys::Root;
use milkflint_ubus::{Call, HandlerError, NO_ARGS, Object};
use serde_json::{Value, json};

use super::recorder::FILE;
use super::wire::Seen;

fn seen(root: &Root) -> Seen {
    let d = root.read_json(FILE);
    match d {
        Some(d) if d.get("devices").is_some_and(Value::is_object) => Seen {
            since: d.get("since").cloned().unwrap_or(Value::Null),
            devices: d.get("devices").cloned().unwrap_or_else(|| json!({})),
        },
        _ => Seen {
            since: Value::Null,
            devices: json!({}),
        },
    }
}

/// The objects, reading under `root`.
pub fn objects(root: Root) -> Vec<Object> {
    let root = Arc::new(root);
    vec![
        Object::new("milkflint.devices").method("seen", NO_ARGS, move |_: Call, (): ()| {
            std::future::ready(Ok::<_, HandlerError>(seen(&root)))
        }),
    ]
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
    use std::time::Duration;

    use super::*;
    use milkflint_ubus::Bus;
    use milkflint_ubus::testing::FakeUbusd;

    #[tokio::test]
    async fn answers_the_record() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        std::fs::create_dir_all(root.path("/etc/milkflint")).unwrap();
        let fake = FakeUbusd::start().unwrap();
        let server = Bus::start_at(fake.path(), objects(root.clone()));
        server.connected(Duration::from_secs(5)).await.unwrap();
        let client = Bus::start_at(fake.path(), Vec::new());
        client.connected(Duration::from_secs(5)).await.unwrap();
        let none: Value = client
            .call("milkflint.devices", "seen", &json!({}))
            .await
            .unwrap();
        assert_eq!(none, json!({"since": null, "devices": {}}));
        std::fs::write(
            root.path(FILE),
            r#"{ "since": 5, "devices": { "02:aa:00:00:00:01": [ 5, 6 ] }, "x": 1 }"#,
        )
        .unwrap();
        let got: Value = client
            .call("milkflint.devices", "seen", &json!({}))
            .await
            .unwrap();
        assert_eq!(
            got,
            json!({"since": 5, "devices": {"02:aa:00:00:00:01": [5, 6]}})
        );
        // a record the recorder would set aside is still answered as it is
        std::fs::write(root.path(FILE), r#"{ "devices": { } }"#).unwrap();
        let got: Value = client
            .call("milkflint.devices", "seen", &json!({}))
            .await
            .unwrap();
        assert_eq!(got, json!({"since": null, "devices": {}}));
        std::fs::write(root.path(FILE), "not json {").unwrap();
        let got: Value = client
            .call("milkflint.devices", "seen", &json!({}))
            .await
            .unwrap();
        assert_eq!(got, json!({"since": null, "devices": {}}));
        let bad: Result<Value, _> = client
            .call("milkflint.devices", "seen", &json!({"x": 1}))
            .await;
        assert_eq!(bad, Err(milkflint_ubus::Status::InvalidArgument));
    }
}
