//! ubus messages (ubus `ubusmsg.h`): an 8-byte header (version 0, type,
//! big-endian sequence number and peer id) and one blob attribute holding
//! the message's attributes.

use crate::Error;
use crate::blob::{Attrs, BlobBuf, HDR_LEN};

/// ubusd's socket.
pub const SOCKET: &str = "/var/run/ubus/ubus.sock";

/// The biggest message ubusd takes (`UBUS_MAX_MSGLEN`, OpenWrt's default
/// 1 MiB): it drops a client that sends a bigger one.
pub const MAX_MSG_LEN: usize = 1_048_576;

/// The message header's length.
pub const HEADER_LEN: usize = 8;

/// Message types (`enum ubus_msg_type`).
pub mod msg {
    /// ubusd's greeting; its peer is the client's id.
    pub const HELLO: u8 = 0;
    /// A request's outcome.
    pub const STATUS: u8 = 1;
    /// A reply's data.
    pub const DATA: u8 = 2;
    /// Ping ubusd.
    pub const PING: u8 = 3;
    /// Find objects.
    pub const LOOKUP: u8 = 4;
    /// Call a method.
    pub const INVOKE: u8 = 5;
    /// Register an object.
    pub const ADD_OBJECT: u8 = 6;
    /// Unregister an object.
    pub const REMOVE_OBJECT: u8 = 7;
    /// Watch an object's notifications.
    pub const SUBSCRIBE: u8 = 8;
    /// Stop watching (from ubusd: the object went away).
    pub const UNSUBSCRIBE: u8 = 9;
    /// A notification (from ubusd to an object: its subscribers changed).
    pub const NOTIFY: u8 = 10;
    /// ubusd's message monitor.
    pub const MONITOR: u8 = 11;
}

/// Message attributes (`enum ubus_msg_attr`).
pub mod attr {
    /// A status code (`INT32`).
    pub const STATUS: u8 = 1;
    /// An object's name (string).
    pub const OBJPATH: u8 = 2;
    /// An object's id (`INT32`).
    pub const OBJID: u8 = 3;
    /// A method's name (string).
    pub const METHOD: u8 = 4;
    /// An object type's id (`INT32`).
    pub const OBJTYPE: u8 = 5;
    /// An object's methods and their arguments (nested).
    pub const SIGNATURE: u8 = 6;
    /// A call's arguments or a reply (nested blobmsg table).
    pub const DATA: u8 = 7;
    /// A subscription's target object (`INT32`).
    pub const TARGET: u8 = 8;
    /// Whether an object has subscribers (`INT8`).
    pub const ACTIVE: u8 = 9;
    /// The caller wants no reply (`INT8`).
    pub const NO_REPLY: u8 = 10;
    /// The subscribers a notification went to (nested).
    pub const SUBSCRIBERS: u8 = 11;
    /// The caller's user (string, for an object's own ACL checks).
    pub const USER: u8 = 12;
    /// The caller's group (string).
    pub const GROUP: u8 = 13;
}

/// A message header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    /// One of [`msg`].
    pub ty: u8,
    /// Pairs a request with its replies.
    pub seq: u16,
    /// The other end: a client or an object id, or 0 for ubusd itself.
    pub peer: u32,
}

/// A whole message: the header and its attributes.
///
/// # Errors
/// A message bigger than [`MAX_MSG_LEN`].
pub fn encode(header: Header, body: &BlobBuf) -> Result<Vec<u8>, Error> {
    let body = body.as_bytes();
    let raw_len = HDR_LEN
        .checked_add(body.len())
        .ok_or(Error::TooBig("message"))?;
    if raw_len > MAX_MSG_LEN {
        return Err(Error::TooBig("message"));
    }
    let len = u32::try_from(raw_len).map_err(|_| Error::TooBig("message"))?;
    let mut out = Vec::with_capacity(HEADER_LEN.saturating_add(raw_len));
    out.push(0);
    out.push(header.ty);
    out.extend_from_slice(&header.seq.to_be_bytes());
    out.extend_from_slice(&header.peer.to_be_bytes());
    // the container: blob id 0, plain
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(body);
    Ok(out)
}

/// A message's first 12 bytes (header and its container's header): the
/// header, and how many more bytes the message has.
///
/// # Errors
/// Not version 0, or a length under 4 or over [`MAX_MSG_LEN`].
pub fn parse_start(start: &[u8; 12]) -> Result<(Header, usize), Error> {
    let [version, ty, s0, s1, p0, p1, p2, p3, l0, l1, l2, l3] = *start;
    if version != 0 {
        return Err(Error::Malformed("ubus message version"));
    }
    let raw_len = usize::try_from(u32::from_be_bytes([l0, l1, l2, l3]) & 0x00ff_ffff)
        .map_err(|_| Error::TooBig("message"))?;
    if raw_len < HDR_LEN {
        return Err(Error::Malformed("ubus message length"));
    }
    if crate::blob::padded(raw_len).is_none_or(|p| p > MAX_MSG_LEN) {
        return Err(Error::TooBig("message"));
    }
    let header = Header {
        ty,
        seq: u16::from_be_bytes([s0, s1]),
        peer: u32::from_be_bytes([p0, p1, p2, p3]),
    };
    Ok((header, raw_len.saturating_sub(HDR_LEN)))
}

/// A message's attributes that ubus uses, checked as libubus checks them
/// (`ubus_policy`): one of the wrong type or size is left out. When an
/// attribute comes twice, the last counts.
#[derive(Debug, Default, Clone, Copy)]
pub struct Fields<'a> {
    /// [`attr::STATUS`].
    pub status: Option<i32>,
    /// [`attr::OBJPATH`].
    pub objpath: Option<&'a [u8]>,
    /// [`attr::OBJID`].
    pub objid: Option<u32>,
    /// [`attr::METHOD`].
    pub method: Option<&'a [u8]>,
    /// [`attr::OBJTYPE`].
    pub objtype: Option<u32>,
    /// [`attr::SIGNATURE`]'s payload.
    pub signature: Option<&'a [u8]>,
    /// [`attr::DATA`]'s payload: a blobmsg table's entries.
    pub data: Option<&'a [u8]>,
    /// [`attr::TARGET`].
    pub target: Option<u32>,
    /// [`attr::ACTIVE`].
    pub active: Option<bool>,
    /// [`attr::NO_REPLY`].
    pub no_reply: Option<bool>,
    /// [`attr::USER`].
    pub user: Option<&'a [u8]>,
    /// [`attr::GROUP`].
    pub group: Option<&'a [u8]>,
}

fn u32_of(payload: &[u8]) -> Option<u32> {
    if payload.len() == 4 {
        payload.first_chunk::<4>().map(|b| u32::from_be_bytes(*b))
    } else {
        None
    }
}

fn str_of(payload: &[u8]) -> Option<&[u8]> {
    if payload.last() != Some(&0) {
        return None;
    }
    let end = payload.iter().position(|&b| b == 0)?;
    payload.get(..end)
}

const fn u8_of(payload: &[u8]) -> Option<bool> {
    match payload {
        [b] => Some(*b != 0),
        _ => None,
    }
}

impl<'a> Fields<'a> {
    /// The attributes of a message's body.
    ///
    /// # Errors
    /// Attributes whose lengths run past the body.
    pub fn parse(body: &'a [u8]) -> Result<Self, Error> {
        let mut f = Self::default();
        for attr in Attrs::new(body) {
            let attr = attr?;
            let p = attr.payload;
            match attr.id {
                attr::STATUS => f.status = u32_of(p).map(|v| i32::from_be_bytes(v.to_be_bytes())),
                attr::OBJPATH => f.objpath = str_of(p),
                attr::OBJID => f.objid = u32_of(p),
                attr::METHOD => f.method = str_of(p),
                attr::OBJTYPE => f.objtype = u32_of(p),
                attr::SIGNATURE => f.signature = Some(p),
                attr::DATA => f.data = Some(p),
                attr::TARGET => f.target = u32_of(p),
                attr::ACTIVE => f.active = u8_of(p),
                attr::NO_REPLY => f.no_reply = u8_of(p),
                attr::USER => f.user = str_of(p),
                attr::GROUP => f.group = str_of(p),
                _ => {}
            }
        }
        Ok(f)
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
    fn encodes_like_libubus() {
        let mut body = BlobBuf::new();
        assert!(body.put_u32(attr::OBJID, 0x1234_5678).is_ok());
        let msg = encode(
            Header {
                ty: msg::LOOKUP,
                seq: 0x0102,
                peer: 7,
            },
            &body,
        );
        assert_eq!(
            msg.ok(),
            Some(vec![
                0, 4, 1, 2, 0, 0, 0, 7, 0, 0, 0, 12, 3, 0, 0, 8, 0x12, 0x34, 0x56, 0x78
            ])
        );
    }

    #[test]
    fn parses_its_own_start() {
        let start = [0, 2, 0, 9, 0, 0, 1, 0, 0, 0, 0, 20];
        let parsed = parse_start(&start).ok();
        assert_eq!(
            parsed,
            Some((
                Header {
                    ty: msg::DATA,
                    seq: 9,
                    peer: 256
                },
                16
            ))
        );
    }

    #[test]
    fn refuses_bad_starts() {
        assert!(parse_start(&[1, 2, 0, 9, 0, 0, 1, 0, 0, 0, 0, 20]).is_err());
        assert!(parse_start(&[0, 2, 0, 9, 0, 0, 1, 0, 0, 0, 0, 3]).is_err());
        assert!(parse_start(&[0, 2, 0, 9, 0, 0, 1, 0, 0, 0x20, 0, 0]).is_err());
    }

    #[test]
    fn fields_skip_wrong_sizes() {
        let mut body = BlobBuf::new();
        assert!(body.put_attr(attr::STATUS, &[0, 0, 7]).is_ok());
        assert!(body.put_string(attr::METHOD, "list").is_ok());
        assert!(body.put_attr(attr::OBJPATH, b"no-nul").is_ok());
        let f = Fields::parse(body.as_bytes()).unwrap_or_default();
        assert_eq!(f.status, None);
        assert_eq!(f.method, Some(&b"list"[..]));
        assert_eq!(f.objpath, None);
    }
}
