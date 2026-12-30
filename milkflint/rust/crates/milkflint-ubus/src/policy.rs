//! A method's arguments: their names and types.
//!
//! `ubus -v list` shows them, and calls are checked against them as rpcd's
//! ucode bridge checks a plugin's (`rpc_ucode_validate_call_args`): every
//! argument must be one the method names, of its type; uhttpd's
//! `ubus_rpc_session` string is let through.
//!
//! One difference on purpose: an argument declared as any integer width
//! takes a number of any width. A JSON number is `INT32` when it fits and
//! `INT64` when not, so rpcd refused, say, a time in microseconds for an
//! argument written `since: 0`; here the handler's type decides what fits.

use crate::Error;
use crate::blob::{Attrs, BlobBuf, MsgAttr, msg_type};
use crate::de::SESSION_ARG;
use crate::status::Status;

/// An argument's type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArgType {
    /// Anything.
    Any,
    /// A list.
    Array,
    /// An object.
    Table,
    /// Text.
    String,
    /// A number (shown as 64-bit).
    Int64,
    /// A number (shown as 32-bit, as ucode's `0` hint).
    Int32,
    /// A number (shown as 16-bit).
    Int16,
    /// `true` or `false`.
    Bool,
    /// A number with a fraction.
    Double,
}

impl ArgType {
    /// The blobmsg type `ubus -v list` shows.
    pub const fn wire(self) -> u8 {
        match self {
            Self::Any => msg_type::UNSPEC,
            Self::Array => msg_type::ARRAY,
            Self::Table => msg_type::TABLE,
            Self::String => msg_type::STRING,
            Self::Int64 => msg_type::INT64,
            Self::Int32 => msg_type::INT32,
            Self::Int16 => msg_type::INT16,
            Self::Bool => msg_type::INT8,
            Self::Double => msg_type::DOUBLE,
        }
    }

    /// Whether a value of blobmsg type `ty` is one of these.
    pub const fn accepts(self, ty: u8) -> bool {
        let int = matches!(ty, msg_type::INT16 | msg_type::INT32 | msg_type::INT64);
        match self {
            Self::Any => true,
            Self::Int64 | Self::Int32 | Self::Int16 => int,
            Self::Double => int || ty == msg_type::DOUBLE,
            Self::Array => ty == msg_type::ARRAY,
            Self::Table => ty == msg_type::TABLE,
            Self::String => ty == msg_type::STRING,
            Self::Bool => ty == msg_type::INT8,
        }
    }

    /// The policy type's name in schema manifests.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Any => "any",
            Self::Array => "array",
            Self::Table => "table",
            Self::String => "string",
            Self::Int64 => "int64",
            Self::Int32 => "int32",
            Self::Int16 => "int16",
            Self::Bool => "bool",
            Self::Double => "double",
        }
    }
}

/// A method's arguments.
pub type Policy = [(&'static str, ArgType)];

/// Checks a call's arguments (a `DATA` payload) against a method's policy.
///
/// # Errors
/// [`Status::InvalidArgument`] for malformed data, an argument the method
/// doesn't name, or one of the wrong type.
pub fn check(policy: &Policy, data: &[u8]) -> Result<(), Status> {
    for attr in Attrs::new(data) {
        let attr = attr.map_err(|_| Status::InvalidArgument)?;
        if !attr.extended {
            return Err(Status::InvalidArgument);
        }
        let arg = MsgAttr::parse(attr).map_err(|_| Status::InvalidArgument)?;
        match policy.iter().find(|(name, _)| name.as_bytes() == arg.name) {
            Some((_, ty)) if ty.accepts(arg.ty) => {}
            None if arg.name == SESSION_ARG.as_bytes() && arg.ty == msg_type::STRING => {}
            _ => return Err(Status::InvalidArgument),
        }
    }
    Ok(())
}

/// The session uhttpd-mod-ubus added to a call, if any (the last one,
/// matching `blobmsg_parse` / `rpcd`).
pub fn session(data: &[u8]) -> Option<String> {
    Attrs::new(data)
        .filter_map(Result::ok)
        .filter(|a| a.extended)
        .filter_map(|a| MsgAttr::parse(a).ok())
        .filter(|a| {
            a.name == SESSION_ARG.as_bytes()
                && a.ty == msg_type::STRING
                && a.data.last() == Some(&0)
        })
        .last()
        .and_then(|a| {
            let end = a.data.iter().position(|&b| b == 0)?;
            a.data
                .get(..end)
                .map(|s| String::from_utf8_lossy(s).into_owned())
        })
}

/// Writes one method's entry of an object's signature: a table named after
/// the method, one `INT32` per argument holding its blobmsg type.
///
/// # Errors
/// Names too long for blobmsg.
pub fn write_signature(buf: &mut BlobBuf, method: &str, policy: &Policy) -> Result<(), Error> {
    let nest = buf.open_msg(msg_type::TABLE, method.as_bytes())?;
    for (name, ty) in policy {
        buf.put_msg(
            msg_type::INT32,
            name.as_bytes(),
            &u32::from(ty.wire()).to_be_bytes(),
        )?;
    }
    buf.close(nest)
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
    use crate::to_table_bytes;
    use serde_json::json;

    const POLICY: &Policy = &[("since", ArgType::Int32), ("name", ArgType::String)];

    fn data(value: &serde_json::Value) -> Vec<u8> {
        to_table_bytes(value).unwrap_or_default()
    }

    #[test]
    fn takes_known_arguments_and_the_session() {
        assert_eq!(check(POLICY, &data(&json!({}))), Ok(()));
        assert_eq!(
            check(POLICY, &data(&json!({"since": 1, "name": "x"}))),
            Ok(())
        );
        assert_eq!(
            check(POLICY, &data(&json!({"ubus_rpc_session": "abc"}))),
            Ok(())
        );
    }

    #[test]
    fn takes_wide_numbers_for_narrow_hints() {
        assert_eq!(
            check(POLICY, &data(&json!({"since": 2_500_000_000_u64}))),
            Ok(())
        );
    }

    #[test]
    fn refuses_unknown_and_mistyped_arguments() {
        assert_eq!(
            check(POLICY, &data(&json!({"other": 1}))),
            Err(Status::InvalidArgument)
        );
        assert_eq!(
            check(POLICY, &data(&json!({"since": "1"}))),
            Err(Status::InvalidArgument)
        );
        assert_eq!(
            check(POLICY, &data(&json!({"since": true}))),
            Err(Status::InvalidArgument)
        );
        assert_eq!(
            check(POLICY, &data(&json!({"ubus_rpc_session": 1}))),
            Err(Status::InvalidArgument)
        );
    }

    #[test]
    fn an_argument_that_says_it_has_no_name_is_none() {
        let sent = json!({"ubus_rpc_session": "abc"});
        let mut args = data(&sent);
        assert_eq!(session(&args).as_deref(), Some("abc"));
        let read = |args: &[u8]| crate::from_table_bytes::<serde_json::Value>(args).ok();
        assert_eq!(read(&args), Some(json!({})));
        // the header's first bit: a name comes first
        args[0] &= 0x7f;
        assert_eq!(check(POLICY, &args), Err(Status::InvalidArgument));
        assert_eq!(session(&args), None);
        assert_eq!(read(&args), None);
    }

    #[test]
    fn an_argument_takes_its_own_type_and_numbers_of_any_width() {
        let types = [
            (ArgType::Any, "any"),
            (ArgType::Array, "array"),
            (ArgType::Table, "table"),
            (ArgType::String, "string"),
            (ArgType::Int64, "int64"),
            (ArgType::Int32, "int32"),
            (ArgType::Int16, "int16"),
            (ArgType::Bool, "bool"),
            (ArgType::Double, "double"),
        ];
        let int = ["int64", "int32", "int16"];
        for (declared, name) in types {
            assert_eq!(declared.as_str(), name);
            for (given, given_name) in types {
                let taken = name == "any"
                    || name == given_name
                    || (int.contains(&given_name) && (int.contains(&name) || name == "double"));
                assert_eq!(
                    declared.accepts(given.wire()),
                    taken,
                    "{given_name} for {name}"
                );
            }
        }
    }

    #[test]
    fn an_argument_without_a_name_is_refused() {
        let mut bare = BlobBuf::new();
        bare.put_u32(msg_type::INT32, 1).unwrap();
        assert_eq!(check(POLICY, bare.as_bytes()), Err(Status::InvalidArgument));
        assert_eq!(check(POLICY, &[0, 0, 0, 9]), Err(Status::InvalidArgument));
    }

    #[test]
    fn finds_the_session() {
        assert_eq!(
            session(&data(&json!({"a": 1, "ubus_rpc_session": "s1"}))).as_deref(),
            Some("s1")
        );
        assert_eq!(session(&data(&json!({"a": 1}))), None);
    }
}
