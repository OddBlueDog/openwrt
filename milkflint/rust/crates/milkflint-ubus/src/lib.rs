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
pub mod procd;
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

    #[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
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

    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    struct Unit;

    #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
    struct Name(String);

    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    struct Pair(i8, String);

    #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
    enum Shape {
        Plain,
        One(u8),
        Two(u8, bool),
        Named { a: Option<char> },
    }

    /// A field of every kind serde has.
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    struct Every {
        small: (i8, i16, i32, i64),
        plain: (u8, u16, u32, u64),
        real: (f32, f64),
        letter: char,
        unit: ((), Unit),
        some: Option<u16>,
        none: Option<u16>,
        name: Name,
        pair: Pair,
        shapes: Vec<Shape>,
        within: Args,
    }

    /// The ucode features returned JSON-like values: the types that took
    /// their place must write the same.
    #[test]
    fn every_kind_of_field_is_written_as_json_has_it_and_read_back() {
        let every = Every {
            small: (-8, -16, -32, i64::MIN),
            plain: (8, 16, 32, 1 << 40),
            real: (0.5, -1.25),
            letter: 'ß',
            unit: ((), Unit),
            some: Some(1),
            none: None,
            name: Name("n".into()),
            pair: Pair(-1, "p".into()),
            shapes: vec![
                Shape::Plain,
                Shape::One(1),
                Shape::Two(2, true),
                Shape::Named { a: Some('x') },
                Shape::Named { a: None },
            ],
            within: Args {
                since: None,
                pid: 1,
                name: String::new(),
                on: true,
                tags: Vec::new(),
            },
        };
        let bytes = to_table_bytes(&every).unwrap();
        let json: Value = from_table_bytes(&bytes).unwrap();
        assert_eq!(json, serde_json::to_value(&every).unwrap());
        assert_eq!(from_table_bytes::<Every>(&bytes).unwrap(), every);
    }

    #[test]
    fn a_number_past_i64_keeps_its_bits() {
        let bytes = to_table_bytes(&json!({"n": u64::MAX})).unwrap();
        assert_eq!(
            from_table_bytes::<Value>(&bytes).unwrap(),
            json!({"n": -1}),
            "as ucode's blobmsg_add_u64"
        );
        // a field without a sign has them back
        for n in [0, 1, i64::MAX.unsigned_abs(), 1 << 63, u64::MAX] {
            let table = std::collections::BTreeMap::from([("n".to_owned(), n)]);
            let bytes = to_table_bytes(&table).unwrap();
            assert_eq!(table, from_table_bytes(&bytes).unwrap());
        }
    }

    #[test]
    fn a_negative_number_is_none_without_a_sign() {
        fn read<T: serde::de::DeserializeOwned>(n: i64) -> Result<T, Error> {
            let bytes = to_table_bytes(&json!({"n": n}))?;
            let table: std::collections::HashMap<String, T> = from_table_bytes(&bytes)?;
            table.into_values().next().ok_or(Error::Malformed("empty"))
        }
        let refused = read::<u64>(-1).unwrap_err().to_string();
        assert!(refused.contains("integer `-1`"), "{refused}");
        assert!(read::<u32>(-1).is_err() && read::<u8>(-1).is_err());
        assert!(read::<u32>(i64::MIN).is_err());
    }

    #[test]
    fn a_table_may_sit_in_an_option_or_a_newtype() {
        #[derive(Debug, PartialEq, Serialize, Deserialize)]
        struct Wrapped(Option<std::collections::BTreeMap<String, u8>>);
        let wrapped = Wrapped(Some([("a".to_owned(), 1)].into()));
        let bytes = to_table_bytes(&wrapped).unwrap();
        assert_eq!(bytes, to_table_bytes(&json!({"a": 1})).unwrap());
        assert_eq!(from_table_bytes::<Wrapped>(&bytes).unwrap(), wrapped);
        let one = to_table_bytes(&Shape::One(7)).unwrap();
        assert_eq!(one, to_table_bytes(&json!({"One": 7})).unwrap());
        assert_eq!(to_table_bytes(&()).unwrap(), Vec::<u8>::new());
        from_table_bytes::<()>(&bytes).unwrap();
    }

    #[test]
    fn nothing_but_a_table_goes_at_the_top() {
        fn refused(value: &impl Serialize) {
            let written = to_table_bytes(value);
            assert!(matches!(written, Err(Error::NotATable)), "{written:?}");
        }
        refused(&1_u8);
        refused(&"text");
        refused(&None::<u8>);
        refused(&[1, 2].as_slice());
        refused(&(1, 2));
        refused(&Pair(1, "x".into()));
        refused(&Shape::Plain);
        refused(&Shape::Two(1, false));
        refused(&Shape::Named { a: None });
    }

    #[test]
    fn a_value_that_cant_be_written_says_why() {
        use std::os::unix::ffi::OsStrExt;
        let odd = std::path::Path::new(std::ffi::OsStr::from_bytes(b"/mnt/caf\xe9"));
        let map = std::collections::BTreeMap::from([("path", odd)]);
        let refused = to_table_bytes(&map).unwrap_err().to_string();
        assert!(refused.contains("UTF-8"), "{refused}");
    }

    fn keyed<K: Serialize + Ord>(key: K) -> Result<Value, Error> {
        let map = std::collections::BTreeMap::from([(key, 1)]);
        from_table_bytes(&to_table_bytes(&map)?)
    }

    #[test]
    fn a_tables_keys_are_text() {
        #[derive(Serialize, PartialEq, Eq, PartialOrd, Ord)]
        struct Struct {
            a: u8,
        }
        #[derive(Serialize, PartialEq, Eq, PartialOrd, Ord)]
        struct Two(u8, u8);
        assert_eq!(keyed(true).unwrap(), json!({"true": 1}));
        assert_eq!(keyed(-5).unwrap(), json!({"-5": 1}));
        assert_eq!(keyed('c').unwrap(), json!({"c": 1}));
        assert_eq!(keyed(Shape::Plain).unwrap(), json!({"Plain": 1}));
        assert_eq!(keyed(Some(Name("n".into()))).unwrap(), json!({"n": 1}));
        assert!(keyed(()).is_err());
        assert!(keyed((1, 2)).is_err());
        assert!(keyed(vec![1]).is_err());
        assert!(keyed(Shape::One(1)).is_err());
        assert!(keyed(Shape::Two(1, true)).is_err());
        assert!(keyed(Shape::Named { a: None }).is_err());
        assert!(keyed(std::collections::BTreeMap::from([(1, 1)])).is_err());
        assert!(keyed(None::<u8>).is_err());
        assert!(keyed(Struct { a: 1 }).is_err());
        assert!(keyed(Two(1, 2)).is_err());
    }

    /// Bytes as serde has them (`Vec<u8>` is a list of numbers to it).
    #[derive(Debug, PartialEq)]
    struct Bytes(Vec<u8>);

    impl Serialize for Bytes {
        fn serialize<S: serde::Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
            to.serialize_bytes(&self.0)
        }
    }

    impl<'de> Deserialize<'de> for Bytes {
        fn deserialize<D: serde::Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
            struct V;
            impl serde::de::Visitor<'_> for V {
                type Value = Bytes;
                fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                    f.write_str("bytes")
                }
                fn visit_bytes<E>(self, v: &[u8]) -> Result<Bytes, E> {
                    Ok(Bytes(v.to_vec()))
                }
            }
            from.deserialize_byte_buf(V)
        }
    }

    #[test]
    fn bytes_are_read_but_have_no_type_to_be_written_as() {
        let written = to_table_bytes(&json!({"a": "text"})).unwrap();
        let read: std::collections::BTreeMap<String, Bytes> = from_table_bytes(&written).unwrap();
        assert_eq!(read["a"], Bytes(b"text".to_vec()));
        let mut raw = blob::BlobBuf::new();
        raw.put_msg(blob::msg_type::UNSPEC, b"a", &[1, 0, 2])
            .unwrap();
        let opaque: std::collections::BTreeMap<String, Bytes> =
            from_table_bytes(raw.as_bytes()).unwrap();
        assert_eq!(opaque["a"], Bytes(vec![1, 0, 2]));
        let number = to_table_bytes(&json!({"a": 1})).unwrap();
        assert!(from_table_bytes::<std::collections::BTreeMap<String, Bytes>>(&number).is_err());
        assert!(to_table_bytes(&read).is_err());
    }

    /// What another program's bytes read as.
    fn read_raw<T: serde::de::DeserializeOwned>(ty: u8, data: &[u8]) -> Result<T, Error> {
        #[derive(Deserialize)]
        struct Holder<T> {
            v: T,
        }
        let mut raw = blob::BlobBuf::new();
        raw.put_msg(ty, b"v", data)?;
        from_table_bytes::<Holder<T>>(raw.as_bytes()).map(|h| h.v)
    }

    #[test]
    fn other_programs_values_are_checked_as_they_are_read() {
        use blob::msg_type::{DOUBLE, INT8, INT16, INT32, INT64, STRING, TABLE};
        assert_eq!(read_raw::<i64>(INT16, &[0xff, 0xfe]).unwrap(), -2);
        assert_eq!(read_raw::<Value>(INT16, &[1, 0]).unwrap(), json!(256));
        assert_eq!(read_raw::<u8>(INT8, &[1]).unwrap(), 1);
        assert_eq!(read_raw::<u8>(INT8, &[200]).unwrap(), 200);
        assert_eq!(read_raw::<u64>(INT16, &[0xff, 0xfe]).unwrap(), 0xfffe);
        // sizes that aren't their type's
        assert!(read_raw::<Value>(INT32, &[1, 2]).is_err());
        assert!(read_raw::<i64>(INT64, &[0; 4]).is_err());
        assert!(read_raw::<f64>(DOUBLE, &[0; 4]).is_err());
        assert!(read_raw::<String>(STRING, b"no nul").is_err());
        assert!(read_raw::<Value>(9, &[]).is_err(), "no such type");
        assert!(read_raw::<u8>(STRING, b"1\0").is_err());
        // not UTF-8: still text
        assert_eq!(
            read_raw::<String>(STRING, b"caf\xe9\0").unwrap(),
            "caf\u{fffd}"
        );
        assert!(read_raw::<Shape>(INT32, &[0; 4]).is_err());
        assert!(read_raw::<Shape>(TABLE, &[]).is_err(), "no variant");
        let two = to_table_bytes(&json!({"One": 1, "Two": 2})).unwrap();
        assert!(read_raw::<Shape>(TABLE, &two).is_err(), "two variants");
        // a unit variant's value is null
        let plain = to_table_bytes(&json!({"Plain": null})).unwrap();
        assert_eq!(read_raw::<Shape>(TABLE, &plain).unwrap(), Shape::Plain);
        // an entry of a table without a name
        let mut bare = blob::BlobBuf::new();
        bare.put_u32(INT32, 1).unwrap();
        assert!(from_table_bytes::<Value>(bare.as_bytes()).is_err());
    }

    #[test]
    fn a_name_that_isnt_utf8_is_text_too() {
        let mut raw = blob::BlobBuf::new();
        raw.put_msg(blob::msg_type::INT8, b"caf\xe9", &[1]).unwrap();
        assert_eq!(
            from_table_bytes::<Value>(raw.as_bytes()).unwrap(),
            json!({"caf\u{fffd}": true})
        );
    }

    #[test]
    fn a_field_nobody_reads_is_passed_over() {
        #[derive(Debug, Deserialize)]
        struct Only {
            a: u8,
        }
        let bytes = to_table_bytes(&json!({"b": {"deep": [1]}, "a": 3})).unwrap();
        assert_eq!(from_table_bytes::<Only>(&bytes).unwrap().a, 3);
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
