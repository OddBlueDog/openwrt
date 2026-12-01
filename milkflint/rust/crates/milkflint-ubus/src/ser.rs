//! serde → blobmsg: what a handler returns, written as rpcd's ucode bridge
//! writes a plugin's reply (`rpc_ucode_ucv_to_blob`).
//!
//! - integers: `INT32` when they fit in `i32`, `INT64` otherwise (a `u64`
//!   past `i64::MAX` keeps its bits, as ucode's does)
//! - `bool`: `INT8`; floats: `DOUBLE`; strings: `STRING`, cut at a NUL as C
//!   reads them
//! - `None`, `()`: `UNSPEC` (JSON `null`)
//! - sequences: `ARRAY`; maps and structs: `TABLE`; enums as `serde_json`
//!   writes them (a unit variant is its name, the others a one-key table)

use serde::ser::{self, Serialize};

use crate::Error;
use crate::blob::{BlobBuf, Nest, c_str_bytes, msg_type};

/// A table's entries as the bytes of a ubus message's `DATA` attribute (the
/// top level is the table itself, without a header of its own).
///
/// # Errors
/// The value isn't a map or a struct (or unit: an empty table), or it holds
/// something blobmsg can't carry (bytes, non-string keys), or it is too big.
pub fn to_table_bytes<T: Serialize + ?Sized>(value: &T) -> Result<Vec<u8>, Error> {
    let mut buf = BlobBuf::new();
    value.serialize(TopSerializer { buf: &mut buf })?;
    Ok(buf.into_bytes())
}

/// One value written as a blobmsg attribute called `name`.
///
/// # Errors
/// As [`to_table_bytes`], for any value.
pub fn write_value<T: Serialize + ?Sized>(
    buf: &mut BlobBuf,
    name: &str,
    value: &T,
) -> Result<(), Error> {
    value.serialize(ValueSerializer { buf, name })
}

impl ser::Error for Error {
    fn custom<T: std::fmt::Display>(msg: T) -> Self {
        Self::Serde(msg.to_string())
    }
}

/// The top level: only a table's entries.
struct TopSerializer<'a> {
    buf: &'a mut BlobBuf,
}

/// One value under a name.
struct ValueSerializer<'a> {
    buf: &'a mut BlobBuf,
    name: &'a str,
}

impl<'a> ValueSerializer<'a> {
    fn put(self, ty: u8, data: &[u8]) -> Result<(), Error> {
        self.buf.put_msg(ty, c_str_bytes(self.name), data)
    }

    fn int(self, v: i64) -> Result<(), Error> {
        match i32::try_from(v) {
            Ok(small) => self.put(msg_type::INT32, &small.to_be_bytes()),
            Err(_) => self.put(msg_type::INT64, &v.to_be_bytes()),
        }
    }

    fn open(self, ty: u8) -> Result<Compound<'a>, Error> {
        let nest = self.buf.open_msg(ty, c_str_bytes(self.name))?;
        Ok(Compound {
            buf: self.buf,
            nest: Some(nest),
            key: None,
        })
    }
}

/// An open array or table (or the top-level table, with no header).
struct Compound<'a> {
    buf: &'a mut BlobBuf,
    /// `None` at the top level.
    nest: Option<Nest>,
    /// A map's key, waiting for its value.
    key: Option<String>,
}

impl Compound<'_> {
    fn finish(self) -> Result<(), Error> {
        match self.nest {
            Some(nest) => self.buf.close(nest),
            None => Ok(()),
        }
    }
}

/// A `{ variant: <content> }` wrapper around a tuple or struct variant: the
/// outer table and the inner compound, closed in turn.
struct VariantCompound<'a> {
    outer: Option<Nest>,
    inner: Compound<'a>,
}

impl VariantCompound<'_> {
    fn finish(self) -> Result<(), Error> {
        let VariantCompound { outer, inner } = self;
        let buf = inner.buf;
        if let Some(nest) = inner.nest {
            buf.close(nest)?;
        }
        outer.map_or(Ok(()), |nest| buf.close(nest))
    }
}

macro_rules! not_a_table {
    ($($method:ident($($arg:ty),*)),* $(,)?) => {
        $(
            fn $method(self, $(_: $arg),*) -> Result<(), Error> {
                Err(Error::NotATable)
            }
        )*
    };
}

impl<'a> ser::Serializer for TopSerializer<'a> {
    type Ok = ();
    type Error = Error;
    type SerializeSeq = ser::Impossible<(), Error>;
    type SerializeTuple = ser::Impossible<(), Error>;
    type SerializeTupleStruct = ser::Impossible<(), Error>;
    type SerializeTupleVariant = ser::Impossible<(), Error>;
    type SerializeMap = Compound<'a>;
    type SerializeStruct = Compound<'a>;
    type SerializeStructVariant = ser::Impossible<(), Error>;

    not_a_table! {
        serialize_bool(bool), serialize_i8(i8), serialize_i16(i16), serialize_i32(i32),
        serialize_i64(i64), serialize_u8(u8), serialize_u16(u16), serialize_u32(u32),
        serialize_u64(u64), serialize_f32(f32), serialize_f64(f64), serialize_char(char),
        serialize_str(&str), serialize_bytes(&[u8]), serialize_none(),
        serialize_unit_struct(&'static str),
        serialize_unit_variant(&'static str, u32, &'static str),
    }

    fn serialize_unit(self) -> Result<(), Error> {
        Ok(())
    }

    fn serialize_some<T: Serialize + ?Sized>(self, value: &T) -> Result<(), Error> {
        value.serialize(self)
    }

    fn serialize_newtype_struct<T: Serialize + ?Sized>(
        self,
        _: &'static str,
        value: &T,
    ) -> Result<(), Error> {
        value.serialize(self)
    }

    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        value: &T,
    ) -> Result<(), Error> {
        write_value(self.buf, variant, value)
    }

    fn serialize_seq(self, _: Option<usize>) -> Result<Self::SerializeSeq, Error> {
        Err(Error::NotATable)
    }

    fn serialize_tuple(self, _: usize) -> Result<Self::SerializeTuple, Error> {
        Err(Error::NotATable)
    }

    fn serialize_tuple_struct(
        self,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeTupleStruct, Error> {
        Err(Error::NotATable)
    }

    fn serialize_tuple_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeTupleVariant, Error> {
        Err(Error::NotATable)
    }

    fn serialize_map(self, _: Option<usize>) -> Result<Self::SerializeMap, Error> {
        Ok(Compound {
            buf: self.buf,
            nest: None,
            key: None,
        })
    }

    fn serialize_struct(self, _: &'static str, _: usize) -> Result<Self::SerializeStruct, Error> {
        Ok(Compound {
            buf: self.buf,
            nest: None,
            key: None,
        })
    }

    fn serialize_struct_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeStructVariant, Error> {
        Err(Error::NotATable)
    }
}

impl<'a> ser::Serializer for ValueSerializer<'a> {
    type Ok = ();
    type Error = Error;
    type SerializeSeq = Compound<'a>;
    type SerializeTuple = Compound<'a>;
    type SerializeTupleStruct = Compound<'a>;
    type SerializeTupleVariant = VariantCompound<'a>;
    type SerializeMap = Compound<'a>;
    type SerializeStruct = Compound<'a>;
    type SerializeStructVariant = VariantCompound<'a>;

    fn serialize_bool(self, v: bool) -> Result<(), Error> {
        self.put(msg_type::INT8, &[u8::from(v)])
    }

    fn serialize_i8(self, v: i8) -> Result<(), Error> {
        self.int(i64::from(v))
    }

    fn serialize_i16(self, v: i16) -> Result<(), Error> {
        self.int(i64::from(v))
    }

    fn serialize_i32(self, v: i32) -> Result<(), Error> {
        self.int(i64::from(v))
    }

    fn serialize_i64(self, v: i64) -> Result<(), Error> {
        self.int(v)
    }

    fn serialize_u8(self, v: u8) -> Result<(), Error> {
        self.int(i64::from(v))
    }

    fn serialize_u16(self, v: u16) -> Result<(), Error> {
        self.int(i64::from(v))
    }

    fn serialize_u32(self, v: u32) -> Result<(), Error> {
        self.int(i64::from(v))
    }

    fn serialize_u64(self, v: u64) -> Result<(), Error> {
        match i64::try_from(v) {
            Ok(signed) => self.int(signed),
            // past i64: the bits, as ucode's blobmsg_add_u64 writes them
            Err(_) => self.put(msg_type::INT64, &v.to_be_bytes()),
        }
    }

    fn serialize_f32(self, v: f32) -> Result<(), Error> {
        self.serialize_f64(f64::from(v))
    }

    fn serialize_f64(self, v: f64) -> Result<(), Error> {
        self.put(msg_type::DOUBLE, &v.to_bits().to_be_bytes())
    }

    fn serialize_char(self, v: char) -> Result<(), Error> {
        let mut tmp = [0_u8; 4];
        self.serialize_str(v.encode_utf8(&mut tmp))
    }

    fn serialize_str(self, v: &str) -> Result<(), Error> {
        let nest = self
            .buf
            .open_msg(msg_type::STRING, c_str_bytes(self.name))?;
        self.buf.extend(c_str_bytes(v));
        self.buf.extend(&[0]);
        self.buf.close(nest)
    }

    fn serialize_bytes(self, _: &[u8]) -> Result<(), Error> {
        Err(Error::Serde("bytes have no blobmsg type".into()))
    }

    fn serialize_none(self) -> Result<(), Error> {
        self.put(msg_type::UNSPEC, &[])
    }

    fn serialize_some<T: Serialize + ?Sized>(self, value: &T) -> Result<(), Error> {
        value.serialize(self)
    }

    fn serialize_unit(self) -> Result<(), Error> {
        self.serialize_none()
    }

    fn serialize_unit_struct(self, _: &'static str) -> Result<(), Error> {
        self.serialize_none()
    }

    fn serialize_unit_variant(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
    ) -> Result<(), Error> {
        self.serialize_str(variant)
    }

    fn serialize_newtype_struct<T: Serialize + ?Sized>(
        self,
        _: &'static str,
        value: &T,
    ) -> Result<(), Error> {
        value.serialize(self)
    }

    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        value: &T,
    ) -> Result<(), Error> {
        let nest = self.buf.open_msg(msg_type::TABLE, c_str_bytes(self.name))?;
        write_value(self.buf, variant, value)?;
        self.buf.close(nest)
    }

    fn serialize_seq(self, _: Option<usize>) -> Result<Compound<'a>, Error> {
        self.open(msg_type::ARRAY)
    }

    fn serialize_tuple(self, _: usize) -> Result<Compound<'a>, Error> {
        self.open(msg_type::ARRAY)
    }

    fn serialize_tuple_struct(self, _: &'static str, _: usize) -> Result<Compound<'a>, Error> {
        self.open(msg_type::ARRAY)
    }

    fn serialize_tuple_variant(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        _: usize,
    ) -> Result<VariantCompound<'a>, Error> {
        let outer = self.buf.open_msg(msg_type::TABLE, c_str_bytes(self.name))?;
        let inner = self.buf.open_msg(msg_type::ARRAY, c_str_bytes(variant))?;
        Ok(VariantCompound {
            outer: Some(outer),
            inner: Compound {
                buf: self.buf,
                nest: Some(inner),
                key: None,
            },
        })
    }

    fn serialize_map(self, _: Option<usize>) -> Result<Compound<'a>, Error> {
        self.open(msg_type::TABLE)
    }

    fn serialize_struct(self, _: &'static str, _: usize) -> Result<Compound<'a>, Error> {
        self.open(msg_type::TABLE)
    }

    fn serialize_struct_variant(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        _: usize,
    ) -> Result<VariantCompound<'a>, Error> {
        let outer = self.buf.open_msg(msg_type::TABLE, c_str_bytes(self.name))?;
        let inner = self.buf.open_msg(msg_type::TABLE, c_str_bytes(variant))?;
        Ok(VariantCompound {
            outer: Some(outer),
            inner: Compound {
                buf: self.buf,
                nest: Some(inner),
                key: None,
            },
        })
    }
}

impl ser::SerializeSeq for Compound<'_> {
    type Ok = ();
    type Error = Error;

    fn serialize_element<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Error> {
        write_value(self.buf, "", value)
    }

    fn end(self) -> Result<(), Error> {
        self.finish()
    }
}

impl ser::SerializeTuple for Compound<'_> {
    type Ok = ();
    type Error = Error;

    fn serialize_element<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Error> {
        write_value(self.buf, "", value)
    }

    fn end(self) -> Result<(), Error> {
        self.finish()
    }
}

impl ser::SerializeTupleStruct for Compound<'_> {
    type Ok = ();
    type Error = Error;

    fn serialize_field<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Error> {
        write_value(self.buf, "", value)
    }

    fn end(self) -> Result<(), Error> {
        self.finish()
    }
}

impl ser::SerializeMap for Compound<'_> {
    type Ok = ();
    type Error = Error;

    fn serialize_key<T: Serialize + ?Sized>(&mut self, key: &T) -> Result<(), Error> {
        self.key = Some(key.serialize(KeySerializer)?);
        Ok(())
    }

    fn serialize_value<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Error> {
        let key = self
            .key
            .take()
            .ok_or_else(|| Error::Serde("map value without a key".into()))?;
        write_value(self.buf, &key, value)
    }

    fn end(self) -> Result<(), Error> {
        self.finish()
    }
}

impl ser::SerializeStruct for Compound<'_> {
    type Ok = ();
    type Error = Error;

    fn serialize_field<T: Serialize + ?Sized>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<(), Error> {
        write_value(self.buf, key, value)
    }

    fn end(self) -> Result<(), Error> {
        self.finish()
    }
}

impl ser::SerializeTupleVariant for VariantCompound<'_> {
    type Ok = ();
    type Error = Error;

    fn serialize_field<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Error> {
        write_value(self.inner.buf, "", value)
    }

    fn end(self) -> Result<(), Error> {
        self.finish()
    }
}

impl ser::SerializeStructVariant for VariantCompound<'_> {
    type Ok = ();
    type Error = Error;

    fn serialize_field<T: Serialize + ?Sized>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<(), Error> {
        write_value(self.inner.buf, key, value)
    }

    fn end(self) -> Result<(), Error> {
        self.finish()
    }
}

/// Map keys: strings, and numbers and booleans written as text (as
/// `serde_json` does).
struct KeySerializer;

macro_rules! key_to_string {
    ($($method:ident($ty:ty)),* $(,)?) => {
        $(
            fn $method(self, v: $ty) -> Result<String, Error> {
                Ok(v.to_string())
            }
        )*
    };
}

macro_rules! key_refused {
    ($($method:ident($($arg:ty),*)),* $(,)?) => {
        $(
            fn $method(self, $(_: $arg),*) -> Result<String, Error> {
                Err(Error::Serde("a table key must be a string".into()))
            }
        )*
    };
}

impl ser::Serializer for KeySerializer {
    type Ok = String;
    type Error = Error;
    type SerializeSeq = ser::Impossible<String, Error>;
    type SerializeTuple = ser::Impossible<String, Error>;
    type SerializeTupleStruct = ser::Impossible<String, Error>;
    type SerializeTupleVariant = ser::Impossible<String, Error>;
    type SerializeMap = ser::Impossible<String, Error>;
    type SerializeStruct = ser::Impossible<String, Error>;
    type SerializeStructVariant = ser::Impossible<String, Error>;

    key_to_string! {
        serialize_bool(bool), serialize_i8(i8), serialize_i16(i16), serialize_i32(i32),
        serialize_i64(i64), serialize_u8(u8), serialize_u16(u16), serialize_u32(u32),
        serialize_u64(u64), serialize_char(char),
    }

    key_refused! {
        serialize_f32(f32), serialize_f64(f64), serialize_bytes(&[u8]), serialize_none(),
        serialize_unit(), serialize_unit_struct(&'static str),
    }

    fn serialize_str(self, v: &str) -> Result<String, Error> {
        Ok(v.to_owned())
    }

    fn serialize_unit_variant(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
    ) -> Result<String, Error> {
        Ok(variant.to_owned())
    }

    fn serialize_some<T: Serialize + ?Sized>(self, value: &T) -> Result<String, Error> {
        value.serialize(self)
    }

    fn serialize_newtype_struct<T: Serialize + ?Sized>(
        self,
        _: &'static str,
        value: &T,
    ) -> Result<String, Error> {
        value.serialize(self)
    }

    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: &T,
    ) -> Result<String, Error> {
        Err(Error::Serde("a table key must be a string".into()))
    }

    fn serialize_seq(self, _: Option<usize>) -> Result<Self::SerializeSeq, Error> {
        Err(Error::Serde("a table key must be a string".into()))
    }

    fn serialize_tuple(self, _: usize) -> Result<Self::SerializeTuple, Error> {
        Err(Error::Serde("a table key must be a string".into()))
    }

    fn serialize_tuple_struct(
        self,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeTupleStruct, Error> {
        Err(Error::Serde("a table key must be a string".into()))
    }

    fn serialize_tuple_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeTupleVariant, Error> {
        Err(Error::Serde("a table key must be a string".into()))
    }

    fn serialize_map(self, _: Option<usize>) -> Result<Self::SerializeMap, Error> {
        Err(Error::Serde("a table key must be a string".into()))
    }

    fn serialize_struct(self, _: &'static str, _: usize) -> Result<Self::SerializeStruct, Error> {
        Err(Error::Serde("a table key must be a string".into()))
    }

    fn serialize_struct_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeStructVariant, Error> {
        Err(Error::Serde("a table key must be a string".into()))
    }
}
