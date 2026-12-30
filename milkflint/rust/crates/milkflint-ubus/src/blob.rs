//! libubox's `blob_attr` layer: the framing under both ubus messages and
//! blobmsg values.
//!
//! An attribute is a 4-byte big-endian header (bit 31: "extended", i.e. a
//! blobmsg with a name; bits 30-24: the type id; bits 23-0: the length,
//! header included, padding not) followed by its payload, padded with zeros
//! to a multiple of 4. A blobmsg ("extended") payload starts with its name:
//! a big-endian `u16` length, the name, a NUL, zero padding to 4.

use crate::Error;

/// Every attribute starts and ends on a 4-byte boundary.
pub(crate) const ALIGN: usize = 4;
/// The `id_len` header word.
pub(crate) const HDR_LEN: usize = 4;
const ID_MASK: u32 = 0x7f00_0000;
const ID_SHIFT: u32 = 24;
const LEN_MASK: u32 = 0x00ff_ffff;
const EXTENDED: u32 = 0x8000_0000;
/// The biggest length a header can carry (24 bits).
const MAX_RAW_LEN: usize = 0x00ff_ffff;

/// blobmsg's value types (libubox `enum blobmsg_type`).
pub mod msg_type {
    /// No value: JSON `null` (and opaque bytes).
    pub const UNSPEC: u8 = 0;
    /// A list of unnamed values.
    pub const ARRAY: u8 = 1;
    /// A list of named values.
    pub const TABLE: u8 = 2;
    /// NUL-terminated text.
    pub const STRING: u8 = 3;
    /// Big-endian 64-bit integer.
    pub const INT64: u8 = 4;
    /// Big-endian 32-bit integer.
    pub const INT32: u8 = 5;
    /// Big-endian 16-bit integer.
    pub const INT16: u8 = 6;
    /// One byte: blobmsg's boolean.
    pub const INT8: u8 = 7;
    /// IEEE 754 double, big-endian.
    pub const DOUBLE: u8 = 8;
}

/// `len` rounded up to the 4-byte boundary.
pub(crate) const fn padded(len: usize) -> usize {
    len.saturating_add(ALIGN - 1) & !(ALIGN - 1)
}

/// One attribute as read from a buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Attr<'a> {
    /// The type id (a `UBUS_ATTR_*` or a blobmsg type).
    pub id: u8,
    /// A blobmsg attribute (with a name header).
    pub extended: bool,
    /// The payload after the 4-byte header, without the padding.
    pub payload: &'a [u8],
}

/// The attributes in a buffer, in order. Like libubox, it stops at fewer
/// than 4 bytes left; unlike it, an attribute that claims more than what is
/// left is an error instead of the end.
#[derive(Debug, Clone)]
pub struct Attrs<'a> {
    rest: &'a [u8],
}

impl<'a> Attrs<'a> {
    /// The attributes in `buf`.
    pub const fn new(buf: &'a [u8]) -> Self {
        Self { rest: buf }
    }
}

impl<'a> Iterator for Attrs<'a> {
    type Item = Result<Attr<'a>, Error>;

    fn next(&mut self) -> Option<Self::Item> {
        let (head, _) = self.rest.split_first_chunk::<HDR_LEN>()?;
        let word = u32::from_be_bytes(*head);
        let raw_len = usize::try_from(word & LEN_MASK).unwrap_or(usize::MAX);
        // the last attribute of a buffer may end unpadded (a message's own
        // container does): accept it when its raw length fits
        let take = padded(raw_len).min(self.rest.len());
        if raw_len < HDR_LEN || raw_len > self.rest.len() {
            self.rest = &[];
            return Some(Err(Error::Malformed("attribute length out of bounds")));
        }
        let payload = self.rest.get(HDR_LEN..raw_len).unwrap_or_default();
        self.rest = self.rest.get(take..).unwrap_or_default();
        let id = u8::try_from((word & ID_MASK) >> ID_SHIFT).unwrap_or(u8::MAX);
        Some(Ok(Attr {
            id,
            extended: word & EXTENDED != 0,
            payload,
        }))
    }
}

/// A blobmsg attribute split into its name and its data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MsgAttr<'a> {
    /// The blobmsg type.
    pub ty: u8,
    /// The name (empty for array elements).
    pub name: &'a [u8],
    /// The value's bytes.
    pub data: &'a [u8],
}

impl<'a> MsgAttr<'a> {
    /// Splits a blobmsg attribute. One without the extended bit (allowed in
    /// arrays) has no name: all its payload is data.
    ///
    /// # Errors
    /// A name header that doesn't fit, or a name without its NUL.
    pub fn parse(attr: Attr<'a>) -> Result<Self, Error> {
        if !attr.extended {
            return Ok(Self {
                ty: attr.id,
                name: &[],
                data: attr.payload,
            });
        }
        let (len, rest) = attr
            .payload
            .split_first_chunk::<2>()
            .ok_or(Error::Malformed("blobmsg name header cut short"))?;
        let name_len = usize::from(u16::from_be_bytes(*len));
        let hdr_len = name_hdr_len(name_len);
        if hdr_len > attr.payload.len() {
            return Err(Error::Malformed("blobmsg name runs past its attribute"));
        }
        let name = rest
            .get(..name_len)
            .ok_or(Error::Malformed("blobmsg name cut short"))?;
        if rest.get(name_len) != Some(&0) {
            return Err(Error::Malformed("blobmsg name without its NUL"));
        }
        // as `blobmsg_name()` gives it to every C reader (rpcd, ucode, LuCI):
        // up to the first NUL, should the length take in more
        let name = name.split(|&b| b == 0).next().unwrap_or(name);
        let data = attr.payload.get(hdr_len..).unwrap_or_default();
        Ok(Self {
            ty: attr.id,
            name,
            data,
        })
    }
}

/// The bytes a blobmsg name header takes: length word, name, NUL, padding.
const fn name_hdr_len(name_len: usize) -> usize {
    padded(name_len.saturating_add(3))
}

/// Writes attributes into a buffer, nesting by patching each container's
/// length when it closes.
#[derive(Debug, Default, Clone)]
pub struct BlobBuf {
    buf: Vec<u8>,
}

/// An open container: where its header is.
#[derive(Debug, Clone, Copy)]
#[must_use = "a nested attribute must be closed"]
pub struct Nest {
    at: usize,
    word: u32,
}

impl BlobBuf {
    /// An empty buffer.
    pub const fn new() -> Self {
        Self { buf: Vec::new() }
    }

    /// The bytes written so far.
    pub fn as_bytes(&self) -> &[u8] {
        &self.buf
    }

    /// The buffer's bytes.
    pub fn into_bytes(self) -> Vec<u8> {
        self.buf
    }

    fn header_word(id: u8, extended: bool) -> u32 {
        let mut word = (u32::from(id) << ID_SHIFT) & ID_MASK;
        if extended {
            word |= EXTENDED;
        }
        word
    }

    fn open(&mut self, id: u8, extended: bool, name: Option<&[u8]>) -> Result<Nest, Error> {
        let at = self.buf.len();
        let word = Self::header_word(id, extended);
        self.buf.extend_from_slice(&word.to_be_bytes());
        if let Some(name) = name {
            let len = u16::try_from(name.len()).map_err(|_| Error::TooBig("blobmsg name"))?;
            self.buf.extend_from_slice(&len.to_be_bytes());
            self.buf.extend_from_slice(name);
            self.buf.push(0);
            self.pad();
        }
        Ok(Nest { at, word })
    }

    fn pad(&mut self) {
        while !self.buf.len().is_multiple_of(ALIGN) {
            self.buf.push(0);
        }
    }

    /// Closes a container (or a plain attribute whose payload was written
    /// after it was opened): sets its length, pads the buffer.
    ///
    /// # Errors
    /// The attribute is longer than a header can say (16 MiB).
    pub fn close(&mut self, nest: Nest) -> Result<(), Error> {
        let raw_len = self
            .buf
            .len()
            .checked_sub(nest.at)
            .ok_or(Error::Malformed("nest"))?;
        if raw_len > MAX_RAW_LEN {
            return Err(Error::TooBig("attribute"));
        }
        let len = u32::try_from(raw_len).map_err(|_| Error::TooBig("attribute"))?;
        let word = (nest.word | len).to_be_bytes();
        let end = nest
            .at
            .checked_add(HDR_LEN)
            .ok_or(Error::Malformed("nest"))?;
        self.buf
            .get_mut(nest.at..end)
            .ok_or(Error::Malformed("nest"))?
            .copy_from_slice(&word);
        self.pad();
        Ok(())
    }

    /// Opens a plain (unnamed) attribute: a ubus message attribute.
    ///
    /// # Errors
    /// Never for a plain attribute; the signature matches [`Self::open_msg`].
    pub fn open_attr(&mut self, id: u8) -> Result<Nest, Error> {
        self.open(id, false, None)
    }

    /// Opens a blobmsg attribute named `name` (empty for array elements).
    ///
    /// # Errors
    /// A name longer than 65535 bytes.
    pub fn open_msg(&mut self, ty: u8, name: &[u8]) -> Result<Nest, Error> {
        self.open(ty, true, Some(name))
    }

    /// Appends raw bytes to the attribute being written.
    pub fn extend(&mut self, bytes: &[u8]) {
        self.buf.extend_from_slice(bytes);
    }

    /// A whole plain attribute.
    ///
    /// # Errors
    /// The payload is longer than a header can say.
    pub fn put_attr(&mut self, id: u8, payload: &[u8]) -> Result<(), Error> {
        let nest = self.open_attr(id)?;
        self.extend(payload);
        self.close(nest)
    }

    /// A plain attribute holding a big-endian `u32`.
    ///
    /// # Errors
    /// As [`Self::put_attr`].
    pub fn put_u32(&mut self, id: u8, value: u32) -> Result<(), Error> {
        self.put_attr(id, &value.to_be_bytes())
    }

    /// A plain attribute holding one byte.
    ///
    /// # Errors
    /// As [`Self::put_attr`].
    pub fn put_u8(&mut self, id: u8, value: u8) -> Result<(), Error> {
        self.put_attr(id, &[value])
    }

    /// A plain attribute holding a NUL-terminated string.
    ///
    /// # Errors
    /// As [`Self::put_attr`].
    pub fn put_string(&mut self, id: u8, value: &str) -> Result<(), Error> {
        let nest = self.open_attr(id)?;
        self.extend(c_str_bytes(value));
        self.buf.push(0);
        self.close(nest)
    }

    /// A whole blobmsg attribute.
    ///
    /// # Errors
    /// As [`Self::open_msg`] and [`Self::close`].
    pub fn put_msg(&mut self, ty: u8, name: &[u8], data: &[u8]) -> Result<(), Error> {
        let nest = self.open_msg(ty, name)?;
        self.extend(data);
        self.close(nest)
    }
}

/// What C sees of a string: the bytes before its first NUL (`strlen`).
pub(crate) fn c_str_bytes(value: &str) -> &[u8] {
    let bytes = value.as_bytes();
    bytes
        .iter()
        .position(|&b| b == 0)
        .map_or(bytes, |nul| bytes.get(..nul).unwrap_or(bytes))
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
    fn plain_attr_round_trip() {
        let mut b = BlobBuf::new();
        assert!(b.put_u32(3, 0xdead_beef).is_ok());
        assert!(b.put_string(4, "status").is_ok());
        let bytes = b.into_bytes();
        // id 3, len 8; then id 4, len 4 + 7 ("status\0") = 11, padded to 12
        assert_eq!(
            bytes.get(..8),
            Some(&[0x03, 0, 0, 8, 0xde, 0xad, 0xbe, 0xef][..])
        );
        assert_eq!(bytes.get(8..12), Some(&[0x04, 0, 0, 11][..]));
        assert_eq!(bytes.len(), 20);
        let attrs: Vec<_> = Attrs::new(&bytes)
            .collect::<Result<_, _>>()
            .unwrap_or_default();
        assert_eq!(attrs.len(), 2);
        assert_eq!(
            attrs.first().map(|a| a.payload),
            Some(&[0xde, 0xad, 0xbe, 0xef][..])
        );
        assert_eq!(attrs.get(1).map(|a| a.payload), Some(&b"status\0"[..]));
    }

    #[test]
    fn blobmsg_name_header_is_padded() {
        let mut b = BlobBuf::new();
        assert!(
            b.put_msg(msg_type::INT32, b"pid", &7_u32.to_be_bytes())
                .is_ok()
        );
        // header 4 + namelen 2 + "pid\0" 4 = 10 -> padded 12, + 4 data = 16
        let bytes = b.into_bytes();
        assert_eq!(
            bytes,
            [0x85, 0, 0, 16, 0, 3, b'p', b'i', b'd', 0, 0, 0, 0, 0, 0, 7].to_vec()
        );
        let attr = Attrs::new(&bytes).next().and_then(Result::ok);
        let msg = attr.map(MsgAttr::parse).and_then(Result::ok);
        assert_eq!(msg.map(|m| m.name), Some(&b"pid"[..]));
        assert_eq!(msg.map(|m| m.data), Some(&[0, 0, 0, 7][..]));
    }

    #[test]
    fn rejects_lengths_past_the_buffer() {
        let bytes = [0x03, 0, 0, 40, 1, 2, 3, 4];
        assert!(matches!(Attrs::new(&bytes).next(), Some(Err(_))));
        let short = [0x03, 0, 0, 2];
        assert!(matches!(Attrs::new(&short).next(), Some(Err(_))));
    }

    #[test]
    fn what_a_header_cant_say_isnt_written() {
        let mut b = BlobBuf::new();
        let long = vec![b'n'; usize::from(u16::MAX) + 1];
        assert!(matches!(
            b.put_msg(msg_type::INT8, &long, &[1]),
            Err(Error::TooBig(_))
        ));
        assert!(matches!(
            b.put_attr(1, &vec![0; MAX_RAW_LEN]),
            Err(Error::TooBig(_))
        ));
    }

    #[test]
    fn rejects_names_cut_short() {
        for payload in [&[0][..], &[0, 9, b'a', 0], &[0, 1, b'a']] {
            let attr = Attr {
                id: 3,
                extended: true,
                payload,
            };
            assert!(MsgAttr::parse(attr).is_err(), "{payload:?}");
        }
    }

    #[test]
    fn rejects_names_without_nul() {
        let attr = Attr {
            id: 3,
            extended: true,
            payload: &[0, 2, b'a', b'b', b'c', 0, 0, 0],
        };
        assert!(MsgAttr::parse(attr).is_err());
    }

    #[test]
    fn names_stop_at_nul_like_blobmsg_name() {
        // found by fuzz/ubus_blobmsg: a name whose length takes in a NUL
        let attr = Attr {
            id: 3,
            extended: true,
            payload: &[0, 4, b'n', b'e', 1, 0, 0, 0, b'x', 0],
        };
        let m = MsgAttr::parse(attr).unwrap();
        assert_eq!(m.name, b"ne\x01");
        assert_eq!(m.data, b"x\0");
    }

    #[test]
    fn strings_stop_at_nul_like_c() {
        assert_eq!(c_str_bytes("ab\0cd"), b"ab");
        assert_eq!(c_str_bytes("abc"), b"abc");
    }
}
