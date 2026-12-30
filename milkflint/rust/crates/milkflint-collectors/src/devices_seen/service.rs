//! The feature's handlers: the record, read; devices forgotten; the wired
//! ones' links.

use std::sync::Arc;

use milkflint_sys::Root;
use milkflint_ubus::{HandlerError, NO_ARGS, Object, Status};
use serde_json::{Value, json};

use super::forget::{self, Kernel};
use super::links::links;
use super::recorder::read_record;
use super::wire::{FORGET_POLICY, ForgetArgs, Forgot, Seen};

fn seen(root: &Root) -> Seen {
    let d = read_record(root);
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

async fn forget<K: Kernel>(kernel: &K, args: ForgetArgs) -> Result<Forgot, HandlerError> {
    let Some(macs) = forget::parse_macs(args.macs.as_deref()) else {
        return Err(HandlerError::new(
            Status::InvalidArgument,
            "macs: one to 256 MACs, aa:bb:cc:dd:ee:ff",
        ));
    };
    forget::forget(kernel, &macs)
        .await
        .map_err(|_| Status::NoData.into())
}

/// The objects, reading under `root`.
pub fn objects(root: Root) -> Vec<Object> {
    let kernel = forget::System { root: root.clone() };
    objects_with(root, kernel)
}

/// The objects, reading under `root`, forgetting through `kernel`.
pub fn objects_with<K: Kernel>(root: Root, kernel: K) -> Vec<Object> {
    let (root, kernel) = (Arc::new(root), Arc::new(kernel));
    vec![
        Object::new("milkflint.devices")
            .method_on(&root, "seen", NO_ARGS, |r, _, (): ()| async move {
                Ok::<_, HandlerError>(seen(&r))
            })
            .method_on(&root, "links", NO_ARGS, |r, _, (): ()| async move {
                Ok::<_, HandlerError>(links(&r))
            })
            .method_on(&kernel, "forget", FORGET_POLICY, |k, _, args| async move {
                forget(&*k, args).await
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

    use super::super::recorder::FILE;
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
        assert_eq!(bad, Err(Status::InvalidArgument));
        let links: Value = client
            .call("milkflint.devices", "links", &json!({}))
            .await
            .unwrap();
        assert_eq!(links, json!({"devices": {}}));
    }

    /// Nothing to forget, and nothing touched: a kernel whose table is
    /// empty, or one that doesn't give it.
    struct Empty {
        refuses: bool,
    }

    impl Kernel for Empty {
        fn neighbors(&self) -> std::io::Result<Vec<milkflint_sys::netlink::Neighbor>> {
            if self.refuses {
                return Err(std::io::Error::other("not now"));
            }
            Ok(Vec::new())
        }
        fn delete_neighbor(&self, _: i32, _: std::net::IpAddr) -> std::io::Result<()> {
            Err(std::io::Error::other("not here"))
        }
        fn addresses(&self) -> std::io::Result<Vec<milkflint_sys::netlink::Address>> {
            Ok(Vec::new())
        }
        fn ifname(&self, _: u32) -> Option<String> {
            None
        }
        fn send_release(&self, _: &str, _: std::net::Ipv4Addr, _: &[u8]) -> std::io::Result<()> {
            Err(std::io::Error::other("not here"))
        }
        fn lease_file(&self) -> String {
            String::new()
        }
        fn xid(&self) -> u32 {
            0
        }
    }

    #[tokio::test]
    async fn forget_checks_its_macs() {
        let dir = tempfile::tempdir().unwrap();
        let fake = FakeUbusd::start().unwrap();
        let kernel = Empty { refuses: false };
        let server = Bus::start_at(fake.path(), objects_with(Root::at(dir.path()), kernel));
        server.connected(Duration::from_secs(5)).await.unwrap();
        let client = Bus::start_at(fake.path(), Vec::new());
        client.connected(Duration::from_secs(5)).await.unwrap();
        let got: Value = client
            .call(
                "milkflint.devices",
                "forget",
                &json!({"macs": ["02:AA:00:00:00:01"]}),
            )
            .await
            .unwrap();
        assert_eq!(
            got,
            json!({"neighbors": 0, "released": 0, "online": [], "kept": []})
        );
        for bad in [
            json!({}),
            json!({"macs": []}),
            json!({"macs": ["02:aa:00:00:00"]}),
            json!({"macs": [7]}),
            json!({"macs": "02:aa:00:00:00:01"}),
        ] {
            let r: Result<Value, _> = client.call("milkflint.devices", "forget", &bad).await;
            assert_eq!(r, Err(Status::InvalidArgument), "{bad}");
        }
    }

    /// Without the kernel's table nobody knows who is here: said so, not
    /// that nothing was left of it.
    #[tokio::test]
    async fn forget_needs_the_kernels_table() {
        let dir = tempfile::tempdir().unwrap();
        let fake = FakeUbusd::start().unwrap();
        let kernel = Empty { refuses: true };
        let server = Bus::start_at(fake.path(), objects_with(Root::at(dir.path()), kernel));
        server.connected(Duration::from_secs(5)).await.unwrap();
        let client = Bus::start_at(fake.path(), Vec::new());
        client.connected(Duration::from_secs(5)).await.unwrap();
        let macs = json!({"macs": ["02:aa:00:00:00:01"]});
        let r: Result<Value, _> = client.call("milkflint.devices", "forget", &macs).await;
        assert_eq!(r, Err(Status::NoData));
    }
}
