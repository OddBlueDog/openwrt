//! Home's layout and the samples' filter, without input or output.

use milkflint_core::uc;
use serde_json::{Value, json};

use super::wire::{WidgetEntry, WidgetSize};

/// The most widgets a layout holds.
pub const MAX_WIDGETS: usize = 64;
/// The most bytes its file holds (as ucode's `%J` writes it).
pub const MAX_BYTES: usize = 4096;

/// A whole number from JSON in `low..=high` (ucode's `type(v) == 'int'`:
/// `2.0` is a double, not a whole number).
fn whole(v: Option<&Value>, low: i64, high: i64) -> Option<i64> {
    v?.as_i64().filter(|n| (low..=high).contains(n))
}

/// A widget id: `[a-z][a-z0-9-]{0,31}`.
pub fn is_widget_id(id: &str) -> bool {
    let mut bytes = id.bytes();
    bytes.next().is_some_and(|b| b.is_ascii_lowercase())
        && id.len() <= 32
        && bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// The widgets in the stored shape (`{ id, size: { w, h } }`, nothing
/// else kept), or `None` when anything else is there.
pub fn widgets(list: &Value) -> Option<Vec<WidgetEntry>> {
    let list = list.as_array().filter(|l| l.len() <= MAX_WIDGETS)?;
    list.iter()
        .map(|w| {
            let id = w.get("id")?.as_str().filter(|id| is_widget_id(id))?;
            let size = w.get("size").filter(|s| s.is_object())?;
            let width = whole(size.get("w"), 1, 4)?;
            let height = whole(size.get("h"), 1, 2)?;
            Some(WidgetEntry {
                id: id.to_owned(),
                size: WidgetSize {
                    w: width,
                    h: height,
                },
            })
        })
        .collect()
}

/// The fastest line a speed is kept for, kbit/s (100 Gbit/s).
const MAX_LINE_KBIT: i64 = 100_000_000;

/// A line's speed one way, kbit/s: a whole number from 1.
pub fn line_kbit(v: Option<&Value>) -> Option<i64> {
    whole(v, 1, MAX_LINE_KBIT)
}

/// The samples newer than `since`: ucode's `filter(samples, (x) => x.t >
/// since)`; `null` when what's stored isn't a list (ucode's `filter` of
/// anything else).
pub fn newer(samples: Option<&Value>, since: i64) -> Value {
    #[allow(
        clippy::cast_precision_loss,
        reason = "epoch seconds fit a double exactly"
    )]
    let since = since as f64;
    match samples {
        None | Some(Value::Null) => json!([]),
        Some(Value::Array(list)) => Value::Array(
            list.iter()
                .filter(|x| uc::number(x.get("t")) > since)
                .cloned()
                .collect(),
        ),
        Some(_) => Value::Null,
    }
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
    fn layouts() {
        let good = json!([{"id": "cpu", "size": {"w": 2, "h": 1}, "extra": true}, {"id": "guest-2", "size": {"w": 4, "h": 2}}]);
        assert_eq!(
            serde_json::to_value(widgets(&good)).ok(),
            Some(json!([
                {"id": "cpu", "size": {"w": 2, "h": 1}},
                {"id": "guest-2", "size": {"w": 4, "h": 2}}
            ]))
        );
        for bad in [
            json!({}),
            json!([{"id": "Cpu", "size": {"w": 1, "h": 1}}]),
            json!([{"id": "1cpu", "size": {"w": 1, "h": 1}}]),
            json!([{"id": "cpu", "size": {"w": 5, "h": 1}}]),
            json!([{"id": "cpu", "size": {"w": 2.0, "h": 1}}]),
            json!([{"id": "cpu", "size": {"w": 1}}]),
            json!([{"id": "cpu"}]),
            json!([{"id": "x".repeat(33), "size": {"w": 1, "h": 1}}]),
            json!(["cpu"]),
        ] {
            assert_eq!(widgets(&bad), None, "{bad}");
        }
        let many = Value::Array(vec![json!({"id": "a", "size": {"w": 1, "h": 1}}); 65]);
        assert_eq!(widgets(&many), None);
        assert!(widgets(&json!([])).is_some_and(|w| w.is_empty()));
    }

    #[test]
    fn samples_newer_than() {
        let s = json!([{"t": 5}, {"t": 10}, {"t": null}, {}, "x", {"t": "11"}]);
        assert_eq!(newer(Some(&s), 9), json!([{"t": 10}, {"t": "11"}]));
        // null counts as 0, as in ucode: newer than -1
        assert_eq!(newer(Some(&json!([{"t": null}])), -1), json!([{"t": null}]));
        assert_eq!(newer(None, 0), json!([]));
        assert_eq!(newer(Some(&json!(3)), 0), Value::Null);
    }
}
