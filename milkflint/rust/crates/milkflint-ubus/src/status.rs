//! ubus status codes (`enum ubus_msg_status`): all a caller learns of how a
//! call went (uhttpd-mod-ubus turns them into JSON-RPC error codes).

use std::fmt;

/// A call's outcome.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Status {
    /// Success.
    Ok,
    /// The message type isn't known.
    InvalidCommand,
    /// An argument is missing, unknown or of the wrong type.
    InvalidArgument,
    /// The object has no such method.
    MethodNotFound,
    /// No such object (or thing the call is about).
    NotFound,
    /// Nothing to reply with.
    NoData,
    /// Not allowed.
    PermissionDenied,
    /// It took too long.
    Timeout,
    /// Not on this router.
    NotSupported,
    /// Something else went wrong (and was logged).
    UnknownError,
    /// The ubus connection is down.
    ConnectionFailed,
    /// Out of memory, or a reply too big for ubus.
    NoMemory,
    /// A reply couldn't be read.
    ParseError,
    /// A system call failed.
    SystemError,
    /// A code from a newer ubus.
    Other(i32),
}

impl Status {
    /// The code on the wire.
    pub const fn code(self) -> i32 {
        match self {
            Self::Ok => 0,
            Self::InvalidCommand => 1,
            Self::InvalidArgument => 2,
            Self::MethodNotFound => 3,
            Self::NotFound => 4,
            Self::NoData => 5,
            Self::PermissionDenied => 6,
            Self::Timeout => 7,
            Self::NotSupported => 8,
            Self::UnknownError => 9,
            Self::ConnectionFailed => 10,
            Self::NoMemory => 11,
            Self::ParseError => 12,
            Self::SystemError => 13,
            Self::Other(code) => code,
        }
    }

    /// The status a code stands for.
    pub const fn from_code(code: i32) -> Self {
        match code {
            0 => Self::Ok,
            1 => Self::InvalidCommand,
            2 => Self::InvalidArgument,
            3 => Self::MethodNotFound,
            4 => Self::NotFound,
            5 => Self::NoData,
            6 => Self::PermissionDenied,
            7 => Self::Timeout,
            8 => Self::NotSupported,
            9 => Self::UnknownError,
            10 => Self::ConnectionFailed,
            11 => Self::NoMemory,
            12 => Self::ParseError,
            13 => Self::SystemError,
            other => Self::Other(other),
        }
    }
}

impl fmt::Display for Status {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self {
            Self::Ok => "success",
            Self::InvalidCommand => "invalid command",
            Self::InvalidArgument => "invalid argument",
            Self::MethodNotFound => "method not found",
            Self::NotFound => "not found",
            Self::NoData => "no response",
            Self::PermissionDenied => "permission denied",
            Self::Timeout => "request timed out",
            Self::NotSupported => "operation not supported",
            Self::UnknownError => "unknown error",
            Self::ConnectionFailed => "connection failed",
            Self::NoMemory => "out of memory",
            Self::ParseError => "parsing message data failed",
            Self::SystemError => "system error",
            Self::Other(code) => return write!(f, "status {code}"),
        };
        f.write_str(text)
    }
}

impl std::error::Error for Status {}

#[cfg(test)]
#[allow(
    clippy::panic_in_result_fn,
    clippy::let_underscore_must_use,
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    reason = "tests"
)]
mod tests {
    use super::Status;

    #[test]
    fn codes_round_trip() {
        for code in -1..=14 {
            assert_eq!(Status::from_code(code).code(), code);
        }
    }

    #[test]
    fn each_code_says_what_it_is() {
        let texts: Vec<String> = (0..=14)
            .map(|code| Status::from_code(code).to_string())
            .collect();
        assert_eq!(texts[0], "success");
        assert_eq!(texts[4], "not found");
        assert_eq!(texts[7], "request timed out");
        assert_eq!(texts[14], "status 14");
        let mut once = texts.clone();
        once.sort();
        once.dedup();
        assert_eq!(once.len(), texts.len(), "{texts:?}");
    }
}
