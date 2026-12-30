//! What procd says of a service (`ubus call service list`).

use serde_json::{Map, Value, json};

use crate::Bus;

/// The service `name`'s instances, by their names: none for a service that
/// isn't started, or when procd doesn't answer.
pub async fn instances(bus: &Bus, name: &str) -> Map<String, Value> {
    let list: Option<Value> = bus
        .call("service", "list", &json!({ "name": name }))
        .await
        .ok();
    list.as_ref()
        .and_then(|l| l.get(name)?.get("instances")?.as_object())
        .cloned()
        .unwrap_or_default()
}

/// An instance's process is there.
pub fn is_running(instance: &Value) -> bool {
    instance.get("running").and_then(Value::as_bool) == Some(true)
}

/// Whether any instance of the service `name` is running.
pub async fn running(bus: &Bus, name: &str) -> bool {
    instances(bus, name).await.values().any(is_running)
}

#[cfg(test)]
#[cfg(not(miri))]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::testing::FakeUbusd;
    use crate::{ArgType, HandlerError, Object, Policy};

    const LIST: &Policy = &[("name", ArgType::String)];

    #[tokio::test]
    async fn what_is_running() {
        let ubusd = FakeUbusd::start().unwrap();
        let bus = Bus::start_at(ubusd.path(), Vec::new());
        bus.connected(Duration::from_secs(5)).await.unwrap();
        // no procd
        assert!(!running(&bus, "a").await);

        let procd = Object::new("service").method("list", LIST, |_, args: Value| {
            let all = json!({
                "a": { "instances": { "one": { "running": false }, "two": { "running": true, "pid": 7 } } },
                "b": { "instances": { "one": { "running": false } } },
                "c": {},
            });
            let name = args["name"].as_str().unwrap_or_default().to_owned();
            let asked = all.get(&name).map_or_else(|| json!({}), |s| json!({ name: s }));
            std::future::ready(Ok::<_, HandlerError>(asked))
        });
        let served = Bus::start_at(ubusd.path(), vec![procd]);
        served.connected(Duration::from_secs(5)).await.unwrap();
        for (name, runs) in [("a", true), ("b", false), ("c", false), ("d", false)] {
            assert_eq!(running(&bus, name).await, runs, "{name}");
        }
        assert_eq!(instances(&bus, "a").await["two"]["pid"], 7);
    }
}
