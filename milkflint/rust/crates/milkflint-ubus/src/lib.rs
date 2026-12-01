//! OpenWrt's ubus in safe Rust, without libubus or libubox.
//!
//! - [`blob`]: the `blob_attr` framing, and [`to_table_bytes`] /
//!   [`from_table_bytes`]: serde for blobmsg tables, written as rpcd's
//!   ucode bridge writes replies and read with every integer width accepted
//! - [`proto`]: ubus messages
//! - [`Bus`]: a self-healing connection to ubusd that serves [`Object`]s
//!   (each call in a task of its own, see [`bus`]) and makes calls
//!
//! Checked against libubox/ubus sources from OpenWrt 25.12 (ubus
//! 2026.06.28, libubox 2026.06.19) and live against ubusd in the QEMU VM.

#![forbid(unsafe_code)]

pub mod blob;
pub mod bus;
mod de;
pub mod notices;
mod object;
pub mod policy;
pub mod proto;
pub mod schema;
mod ser;
mod status;
#[cfg(any(test, feature = "testing"))]
pub mod testing;

pub use bus::{Bus, ObjectInfo};
pub use de::{MAX_NESTING, SESSION_ARG, from_reply_bytes, from_table_bytes};
pub use notices::{Notice, Notices};
pub use object::{Call, DEFAULT_TIMEOUT, HandlerError, NO_ARGS, Object};
pub use policy::{ArgType, Policy};
pub use schema::WireSchema;
pub use ser::{to_table_bytes, write_value};
pub use status::Status;

#[cfg(test)]
use proptest as _;

/// What can go wrong reading or writing ubus data.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Bytes that aren't valid blob/blobmsg/ubus.
    #[error("malformed ubus data: {0}")]
    Malformed(&'static str),
    /// More than the format (or ubusd) takes.
    #[error("{0} too big for ubus")]
    TooBig(&'static str),
    /// Arrays and tables nested past [`MAX_NESTING`].
    #[error("nested deeper than {MAX_NESTING} levels")]
    TooDeep,
    /// The top level of a call's arguments or reply is a table.
    #[error("a ubus table is needed at the top level")]
    NotATable,
    /// A value serde couldn't map.
    #[error("{0}")]
    Serde(String),
    /// The socket.
    #[error("ubus socket: {0}")]
    Io(#[from] std::io::Error),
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
    use proptest::prelude::*;
    use serde::{Deserialize, Serialize};
    use serde_json::{Value, json};

    fn round_trip(v: &Value) -> Option<Value> {
        let bytes = to_table_bytes(v).ok()?;
        from_table_bytes(&bytes).ok()
    }

    #[test]
    fn json_round_trips() {
        let v = json!({
            "s": "text", "n": -5, "big": 2_500_000_000_i64, "b": true, "f": 1.5,
            "none": null, "list": [1, "two", [3], {"four": 4}], "empty": {}, "nolist": []
        });
        assert_eq!(round_trip(&v), Some(v));
    }

    #[test]
    fn integers_are_int32_unless_too_big() {
        let small = to_table_bytes(&json!({"a": 7})).unwrap_or_default();
        // header 0x85 = extended + INT32
        assert_eq!(small.first(), Some(&0x85));
        let big = to_table_bytes(&json!({"a": 5_000_000_000_i64})).unwrap_or_default();
        assert_eq!(big.first(), Some(&0x84));
    }

    #[derive(Debug, Serialize, Deserialize, PartialEq)]
    struct Args {
        since: Option<i64>,
        pid: u32,
        name: String,
        on: bool,
        tags: Vec<String>,
    }

    #[test]
    fn typed_structs_and_the_session_left_out() {
        let bytes = to_table_bytes(&json!({
            "since": 2_500_000_000_i64, "pid": 42, "name": "x", "on": false, "tags": ["a"],
            "ubus_rpc_session": "0123"
        }))
        .unwrap_or_default();
        let args: Result<Args, _> = from_table_bytes(&bytes);
        assert_eq!(
            args.ok(),
            Some(Args {
                since: Some(2_500_000_000),
                pid: 42,
                name: "x".into(),
                on: false,
                tags: vec!["a".into()]
            })
        );
    }

    #[test]
    fn numbers_too_big_for_the_field_are_refused() {
        let bytes = to_table_bytes(&json!({"pid": -1, "name": "", "on": true, "tags": []}))
            .unwrap_or_default();
        assert!(from_table_bytes::<Args>(&bytes).is_err());
    }

    #[test]
    fn top_level_must_be_a_table() {
        assert!(matches!(
            to_table_bytes(&json!([1, 2])),
            Err(Error::NotATable)
        ));
        assert!(matches!(to_table_bytes(&json!(3)), Err(Error::NotATable)));
        assert_eq!(to_table_bytes(&()).ok(), Some(Vec::new()));
    }

    #[test]
    fn deep_nesting_is_refused() {
        let mut v = json!(1);
        for _ in 0..(MAX_NESTING + 2) {
            v = json!([v]);
        }
        let bytes = to_table_bytes(&json!({"deep": v})).unwrap_or_default();
        assert!(matches!(
            from_table_bytes::<Value>(&bytes),
            Err(Error::TooDeep)
        ));
    }

    #[test]
    fn a_replys_session_is_kept() {
        let bytes =
            to_table_bytes(&json!({"ubus_rpc_session": "abc", "timeout": 60})).unwrap_or_default();
        assert_eq!(
            from_table_bytes::<Value>(&bytes).ok(),
            Some(json!({"timeout": 60}))
        );
        assert_eq!(
            from_reply_bytes::<Value>(&bytes).ok(),
            Some(json!({"ubus_rpc_session": "abc", "timeout": 60}))
        );
    }

    #[test]
    fn strings_stop_at_nul() {
        let bytes = to_table_bytes(&json!({"s": "ab\u{0}cd"})).unwrap_or_default();
        assert_eq!(
            from_table_bytes::<Value>(&bytes).ok(),
            Some(json!({"s": "ab"}))
        );
    }

    #[test]
    fn enums_as_serde_json_writes_them() {
        #[derive(Debug, Serialize, Deserialize, PartialEq)]
        #[serde(rename_all = "lowercase")]
        enum Mode {
            Router,
            Ap { upstream: String },
        }
        #[derive(Debug, Serialize, Deserialize, PartialEq)]
        struct Holder {
            a: Mode,
            b: Mode,
        }
        let h = Holder {
            a: Mode::Router,
            b: Mode::Ap {
                upstream: "lan".into(),
            },
        };
        let bytes = to_table_bytes(&h).unwrap_or_default();
        assert_eq!(
            from_table_bytes::<Value>(&bytes).ok(),
            Some(json!({"a": "router", "b": {"ap": {"upstream": "lan"}}}))
        );
        assert_eq!(from_table_bytes::<Holder>(&bytes).ok(), Some(h));
    }

    fn json_value() -> impl Strategy<Value = Value> {
        let leaf = prop_oneof![
            Just(Value::Null),
            any::<bool>().prop_map(Value::Bool),
            any::<i64>().prop_map(|n| json!(n)),
            (-1.0e12_f64..1.0e12).prop_map(|f| json!(f)),
            "[^\u{0}]{0,12}".prop_map(Value::String),
        ];
        leaf.prop_recursive(6, 64, 8, |inner| {
            prop_oneof![
                prop::collection::vec(inner.clone(), 0..6).prop_map(Value::Array),
                prop::collection::btree_map("[a-z_]{1,8}", inner, 0..6)
                    .prop_map(|m| Value::Object(m.into_iter().collect())),
            ]
        })
    }

    proptest! {
        #[test]
        fn any_json_table_round_trips(map in prop::collection::btree_map("[a-z_]{1,8}", json_value(), 0..8)) {
            let v = Value::Object(map.into_iter().collect());
            prop_assert_eq!(round_trip(&v), Some(v));
        }

        #[test]
        fn any_bytes_never_panic(bytes in prop::collection::vec(any::<u8>(), 0..512)) {
            let _ = from_table_bytes::<Value>(&bytes);
            let _ = policy::check(&[("a", ArgType::Int32)], &bytes);
            let _ = proto::Fields::parse(&bytes);
        }

        #[test]
        fn corrupted_tables_never_panic(
            map in prop::collection::btree_map("[a-z]{1,4}", json_value(), 1..4),
            flips in prop::collection::vec((any::<prop::sample::Index>(), any::<u8>()), 1..8),
        ) {
            let mut bytes = to_table_bytes(&Value::Object(map.into_iter().collect())).unwrap_or_default();
            for (at, b) in flips {
                if !bytes.is_empty() {
                    let i = at.index(bytes.len());
                    if let Some(slot) = bytes.get_mut(i) { *slot = b; }
                }
            }
            let _ = from_table_bytes::<Value>(&bytes);
        }
    }
}
