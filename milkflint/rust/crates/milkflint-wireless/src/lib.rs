//! MilkFlint's Wi-Fi features, each served by a process of its own.

#![forbid(unsafe_code)]

pub mod mesh;
pub mod phy;
pub mod pkgdb;
pub mod radar;
pub mod roaming;
pub mod scan;
pub mod wifi;

use milkflint_sys::Root;
use serde_json::{Map, Value, json};

/// What a background scan last wrote in its state file, `{ state: 'none' }`
/// before the first.
fn last_scan(root: &Root, path: &str) -> Map<String, Value> {
    match root.read_json(path) {
        Some(Value::Object(state)) => state,
        _ => Map::from_iter([("state".to_owned(), json!("none"))]),
    }
}

fn set(m: &mut Map<String, Value>, key: &str, value: impl Into<Value>) {
    let _: Option<Value> = m.insert(key.to_owned(), value.into());
}

/// A call's reply: what it gives, or `{ error }` for the page to say.
fn reply(result: Result<Value, &'static str>) -> Value {
    result.unwrap_or_else(|e| json!({ "error": e }))
}

/// What the features' tests share.
#[cfg(test)]
mod testing {
    use std::os::unix::fs::PermissionsExt as _;

    use milkflint_sys::Root;
    use milkflint_ubus::{ArgType, HandlerError, Object, Policy};
    use serde_json::Value;

    /// A file under `root`, its folders made.
    pub(crate) fn write(root: &Root, path: &str, text: impl AsRef<[u8]>) {
        let path = root.path(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    #[test]
    fn each_features_objects_are_the_ones_the_pages_call() {
        let served: Vec<String> = [
            crate::mesh::objects,
            crate::radar::objects,
            crate::roaming::objects,
            crate::scan::objects,
            crate::wifi::objects,
        ]
        .iter()
        .flat_map(|objects| objects())
        .map(|o| {
            let methods: Vec<&str> = o.method_names().collect();
            format!("{} {}", o.name(), methods.join(" "))
        })
        .collect();
        assert_eq!(
            served,
            [
                "milkflint.mesh status sync",
                "milkflint.radarscan start stop status reports",
                "milkflint.roaming status sync",
                "milkflint.wifiscan start results",
                "milkflint.wifi countries regulatory dfs radar beamforming spatial_reuse muru twt twt_end",
            ]
        );
    }

    /// A program that's there (it's never run).
    pub(crate) fn executable(root: &Root, path: &str) {
        write(root, path, "");
        let mode = std::fs::Permissions::from_mode(0o755);
        std::fs::set_permissions(root.path(path), mode).unwrap();
    }

    /// procd's `service list { name }` is the one asked with arguments.
    const ARGS: &Policy = &[("name", ArgType::String)];

    /// Another service's object with one method, which says `reply`.
    pub(crate) fn says(
        object: &str,
        method: &str,
        reply: impl Fn() -> Value + Send + Sync + 'static,
    ) -> Object {
        Object::new(object).method(method, ARGS, move |_, _: Value| {
            std::future::ready(Ok::<_, HandlerError>(reply()))
        })
    }
}
