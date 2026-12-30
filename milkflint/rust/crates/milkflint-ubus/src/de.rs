//! blobmsg → serde: a call's arguments and other objects' replies, read
//! into typed structs (or `serde_json::Value`).
//!
//! Integers of every width (`INT8` to `INT64`) read into any integer type
//! that holds the value, so a field is the same whether the caller's JSON
//! number was small (`INT32`) or not (`INT64`): rpcd's ucode bridge refused
//! the wider one for an argument declared as a 32-bit number. blobmsg keeps
//! no sign: an unsigned field takes the bits as they are, except those of an
//! `INT32` below 0, as a caller's -1 is one. `INT8` is also blobmsg's
//! boolean. Strings stop at their first NUL, as C reads them; bytes that
//! aren't UTF-8 read with U+FFFD in their place. Nesting deeper than
//! [`MAX_NESTING`] is refused, so no payload can run the stack out.

use std::borrow::Cow;

use serde::de::{self, DeserializeSeed, IntoDeserializer, Visitor};

use crate::Error;
use crate::blob::{Attrs, MsgAttr, msg_type};

/// How deep arrays and tables may nest.
pub const MAX_NESTING: usize = 32;

/// The name rpcd lets through every method's arguments: uhttpd-mod-ubus adds
/// the caller's session to each call.
pub const SESSION_ARG: &str = "ubus_rpc_session";

/// A table's entries (a `DATA` attribute's payload) read as `T`. The
/// session uhttpd adds is left out, so argument structs need no field for it.
///
/// # Errors
/// Malformed blobmsg, nesting past [`MAX_NESTING`], or values that don't
/// fit `T`.
pub fn from_table_bytes<'de, T: de::Deserialize<'de>>(bytes: &'de [u8]) -> Result<T, Error> {
    T::deserialize(TopDeserializer { bytes, args: true })
}

/// A reply's entries read as `T`, all of them: a reply's
/// `ubus_rpc_session` (rpcd's `session create`) is its data, not a caller's
/// session.
///
/// # Errors
/// As [`from_table_bytes`].
pub fn from_reply_bytes<'de, T: de::Deserialize<'de>>(bytes: &'de [u8]) -> Result<T, Error> {
    T::deserialize(TopDeserializer { bytes, args: false })
}

impl de::Error for Error {
    fn custom<T: std::fmt::Display>(msg: T) -> Self {
        Self::Serde(msg.to_string())
    }
}

/// The top level: a table without a header of its own.
struct TopDeserializer<'de> {
    bytes: &'de [u8],
    /// A call's arguments: the session uhttpd adds is left out.
    args: bool,
}

impl<'de> de::Deserializer<'de> for TopDeserializer<'de> {
    type Error = Error;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        visitor.visit_map(TableAccess::new(self.bytes, 1, self.args))
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        visitor.visit_some(self)
    }

    fn deserialize_unit<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        visitor.visit_unit()
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _: &'static str,
        visitor: V,
    ) -> Result<V::Value, Error> {
        visitor.visit_newtype_struct(self)
    }

    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
        bytes byte_buf unit_struct seq tuple tuple_struct map struct enum identifier
        ignored_any
    }
}

/// The entries of a table.
struct TableAccess<'de> {
    attrs: Attrs<'de>,
    depth: usize,
    /// The top level: the session argument is skipped.
    top: bool,
    value: Option<MsgAttr<'de>>,
}

impl<'de> TableAccess<'de> {
    const fn new(bytes: &'de [u8], depth: usize, top: bool) -> Self {
        Self {
            attrs: Attrs::new(bytes),
            depth,
            top,
            value: None,
        }
    }
}

impl<'de> de::MapAccess<'de> for TableAccess<'de> {
    type Error = Error;

    fn next_key_seed<K: DeserializeSeed<'de>>(
        &mut self,
        seed: K,
    ) -> Result<Option<K::Value>, Error> {
        loop {
            let Some(attr) = self.attrs.next().transpose()? else {
                return Ok(None);
            };
            if !attr.extended {
                return Err(Error::Malformed("a table entry without a name"));
            }
            let entry = MsgAttr::parse(attr)?;
            if self.top && entry.name == SESSION_ARG.as_bytes() && entry.ty == msg_type::STRING {
                continue;
            }
            self.value = Some(entry);
            return seed
                .deserialize(KeyDeserializer { name: entry.name })
                .map(Some);
        }
    }

    fn next_value_seed<V: DeserializeSeed<'de>>(&mut self, seed: V) -> Result<V::Value, Error> {
        let attr = self
            .value
            .take()
            .ok_or(Error::Malformed("a table value without its key"))?;
        seed.deserialize(ValueDeserializer {
            attr,
            depth: self.depth,
        })
    }
}

/// The elements of an array.
struct ArrayAccess<'de> {
    attrs: Attrs<'de>,
    depth: usize,
}

impl<'de> de::SeqAccess<'de> for ArrayAccess<'de> {
    type Error = Error;

    fn next_element_seed<T: DeserializeSeed<'de>>(
        &mut self,
        seed: T,
    ) -> Result<Option<T::Value>, Error> {
        let Some(attr) = self.attrs.next().transpose()? else {
            return Ok(None);
        };
        let attr = MsgAttr::parse(attr)?;
        seed.deserialize(ValueDeserializer {
            attr,
            depth: self.depth,
        })
        .map(Some)
    }
}

/// A table key: the entry's name.
struct KeyDeserializer<'de> {
    name: &'de [u8],
}

impl<'de> de::Deserializer<'de> for KeyDeserializer<'de> {
    type Error = Error;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        match text(self.name) {
            Cow::Borrowed(s) => visitor.visit_borrowed_str(s),
            Cow::Owned(s) => visitor.visit_string(s),
        }
    }

    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
        bytes byte_buf option unit unit_struct newtype_struct seq tuple
        tuple_struct map struct enum identifier ignored_any
    }
}

/// Text from blobmsg bytes: as it is when it is UTF-8.
fn text(bytes: &[u8]) -> Cow<'_, str> {
    String::from_utf8_lossy(bytes)
}

/// One value.
struct ValueDeserializer<'de> {
    attr: MsgAttr<'de>,
    depth: usize,
}

impl<'de> ValueDeserializer<'de> {
    /// The value of an integer attribute of any width.
    fn int(&self) -> Option<i64> {
        let data = self.attr.data;
        match self.attr.ty {
            msg_type::INT8 => data
                .first_chunk::<1>()
                .map(|b| i64::from(i8::from_be_bytes(*b))),
            msg_type::INT16 => data
                .first_chunk::<2>()
                .map(|b| i64::from(i16::from_be_bytes(*b))),
            msg_type::INT32 => data
                .first_chunk::<4>()
                .map(|b| i64::from(i32::from_be_bytes(*b))),
            msg_type::INT64 => data.first_chunk::<8>().map(|b| i64::from_be_bytes(*b)),
            _ => None,
        }
    }

    /// The value for a type without a sign. `None` for one below 0: a
    /// small number of a JSON or ucode caller is an `INT32`, and has one.
    fn unsigned(&self) -> Option<u64> {
        let data = self.attr.data;
        match self.attr.ty {
            msg_type::INT8 => data
                .first_chunk::<1>()
                .map(|b| u64::from(u8::from_be_bytes(*b))),
            msg_type::INT16 => data
                .first_chunk::<2>()
                .map(|b| u64::from(u16::from_be_bytes(*b))),
            msg_type::INT64 => data.first_chunk::<8>().map(|b| u64::from_be_bytes(*b)),
            _ => self.int().and_then(|n| u64::try_from(n).ok()),
        }
    }

    const fn check_len(&self) -> Result<(), Error> {
        let want = match self.attr.ty {
            msg_type::INT8 => 1,
            msg_type::INT16 => 2,
            msg_type::INT32 => 4,
            msg_type::INT64 | msg_type::DOUBLE => 8,
            _ => return Ok(()),
        };
        if self.attr.data.len() == want {
            Ok(())
        } else {
            Err(Error::Malformed("a number of the wrong size"))
        }
    }

    /// A string's bytes, before its first NUL; it must end with one.
    fn string_bytes(&self) -> Result<&'de [u8], Error> {
        let data = self.attr.data;
        if data.last() != Some(&0) {
            return Err(Error::Malformed("a string without its NUL"));
        }
        let end = data.iter().position(|&b| b == 0).unwrap_or(0);
        Ok(data.get(..end).unwrap_or_default())
    }

    fn deeper(&self) -> Result<usize, Error> {
        let depth = self.depth.checked_add(1).ok_or(Error::TooDeep)?;
        if depth > MAX_NESTING {
            Err(Error::TooDeep)
        } else {
            Ok(depth)
        }
    }
}

impl<'de> de::Deserializer<'de> for ValueDeserializer<'de> {
    type Error = Error;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        self.check_len()?;
        match self.attr.ty {
            msg_type::UNSPEC => visitor.visit_unit(),
            msg_type::ARRAY => {
                let depth = self.deeper()?;
                visitor.visit_seq(ArrayAccess {
                    attrs: Attrs::new(self.attr.data),
                    depth,
                })
            }
            msg_type::TABLE => {
                let depth = self.deeper()?;
                visitor.visit_map(TableAccess::new(self.attr.data, depth, false))
            }
            msg_type::STRING => match text(self.string_bytes()?) {
                Cow::Borrowed(s) => visitor.visit_borrowed_str(s),
                Cow::Owned(s) => visitor.visit_string(s),
            },
            msg_type::INT8 => visitor.visit_bool(self.int().unwrap_or(0) != 0),
            msg_type::INT16 | msg_type::INT32 | msg_type::INT64 => {
                visitor.visit_i64(self.int().ok_or(Error::Malformed("a number cut short"))?)
            }
            msg_type::DOUBLE => {
                let bits = self
                    .attr
                    .data
                    .first_chunk::<8>()
                    .ok_or(Error::Malformed("double"))?;
                visitor.visit_f64(f64::from_bits(u64::from_be_bytes(*bits)))
            }
            _ => Err(Error::Malformed("an unknown blobmsg type")),
        }
    }

    fn deserialize_bool<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        self.deserialize_any(visitor)
    }

    fn deserialize_i64<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        self.check_len()?;
        match self.int() {
            Some(n) => visitor.visit_i64(n),
            None => self.deserialize_any(visitor),
        }
    }

    fn deserialize_i8<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        self.deserialize_i64(visitor)
    }

    fn deserialize_i16<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        self.deserialize_i64(visitor)
    }

    fn deserialize_i32<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        self.deserialize_i64(visitor)
    }

    fn deserialize_u8<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        self.deserialize_u64(visitor)
    }

    fn deserialize_u16<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        self.deserialize_u64(visitor)
    }

    fn deserialize_u32<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        self.deserialize_u64(visitor)
    }

    fn deserialize_u64<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        self.check_len()?;
        match self.unsigned() {
            Some(n) => visitor.visit_u64(n),
            None => self.deserialize_i64(visitor),
        }
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        if self.attr.ty == msg_type::UNSPEC {
            visitor.visit_none()
        } else {
            visitor.visit_some(self)
        }
    }

    fn deserialize_unit<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        self.deserialize_any(visitor)
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _: &'static str,
        visitor: V,
    ) -> Result<V::Value, Error> {
        visitor.visit_newtype_struct(self)
    }

    fn deserialize_bytes<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        match self.attr.ty {
            msg_type::STRING => visitor.visit_borrowed_bytes(self.string_bytes()?),
            msg_type::UNSPEC => visitor.visit_borrowed_bytes(self.attr.data),
            _ => self.deserialize_any(visitor),
        }
    }

    fn deserialize_byte_buf<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        self.deserialize_bytes(visitor)
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        _: &'static str,
        _: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Error> {
        match self.attr.ty {
            msg_type::STRING => {
                let name = text(self.string_bytes()?).into_owned();
                visitor.visit_enum(name.into_deserializer())
            }
            msg_type::TABLE => {
                let depth = self.deeper()?;
                let mut entries = Attrs::new(self.attr.data);
                let first = entries
                    .next()
                    .ok_or(Error::Malformed("an empty enum table"))??;
                if entries.next().is_some() {
                    return Err(Error::Malformed("an enum table with more than one entry"));
                }
                let attr = MsgAttr::parse(first)?;
                visitor.visit_enum(EnumAccess { attr, depth })
            }
            _ => Err(Error::Serde(
                "an enum is a string or a one-entry table".into(),
            )),
        }
    }

    fn deserialize_ignored_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        visitor.visit_unit()
    }

    serde::forward_to_deserialize_any! {
        i128 u128 f32 f64 char str string unit_struct seq tuple tuple_struct map
        struct identifier
    }
}

/// `{ variant: <content> }`.
struct EnumAccess<'de> {
    attr: MsgAttr<'de>,
    depth: usize,
}

impl<'de> de::EnumAccess<'de> for EnumAccess<'de> {
    type Error = Error;
    type Variant = ValueDeserializer<'de>;

    fn variant_seed<V: DeserializeSeed<'de>>(
        self,
        seed: V,
    ) -> Result<(V::Value, Self::Variant), Error> {
        let variant = seed.deserialize(KeyDeserializer {
            name: self.attr.name,
        })?;
        Ok((
            variant,
            ValueDeserializer {
                attr: self.attr,
                depth: self.depth,
            },
        ))
    }
}

impl<'de> de::VariantAccess<'de> for ValueDeserializer<'de> {
    type Error = Error;

    fn unit_variant(self) -> Result<(), Error> {
        de::Deserialize::deserialize(self)
    }

    fn newtype_variant_seed<T: DeserializeSeed<'de>>(self, seed: T) -> Result<T::Value, Error> {
        seed.deserialize(self)
    }

    fn tuple_variant<V: Visitor<'de>>(self, _: usize, visitor: V) -> Result<V::Value, Error> {
        de::Deserializer::deserialize_any(self, visitor)
    }

    fn struct_variant<V: Visitor<'de>>(
        self,
        _: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Error> {
        de::Deserializer::deserialize_any(self, visitor)
    }
}
