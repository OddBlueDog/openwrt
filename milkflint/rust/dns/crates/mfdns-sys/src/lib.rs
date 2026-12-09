//! The one crate of MilkFlint's DNS filter that talks to the operating
//! system.
//!
//! Everything else is handed bytes, the time and its key as values, which
//! is what lets it be tested without a file, a clock or a socket. What
//! the workspace's `clippy.toml` disallows everywhere (files, the clock,
//! the random source, the environment, threads) is reached here and
//! nowhere else; the arrows test in `milkflint-dns` fails if another crate
//! lifts that lint.
//!
//! Everywhere: files, the random source and the clock, which is what
//! building an index, looking into one and timing either need. On Linux,
//! which is where the front runs, also what the front needs and the
//! standard library cannot give: sockets that say which address a
//! datagram arrived on (`net`), the readiness loop (`ready`), signals read
//! as events (`signals`) and the index's memory mapping (`mapped`). Those
//! use epoll, signalfd and `sendmmsg`, which are Linux's own; what can be
//! the standard library's type is handed on as one.

// `deny`, not `forbid`: the index's mapping is this crate's one `unsafe`
// module, under a scoped and documented exception
#![deny(unsafe_code)]
#![expect(
    clippy::disallowed_methods,
    reason = "this is the crate that reaches what the others are handed"
)]

pub mod clock;
pub mod file;
#[cfg(target_os = "linux")]
pub mod mapped;
#[cfg(target_os = "linux")]
pub mod net;
#[cfg(target_os = "linux")]
pub mod ready;
#[cfg(target_os = "linux")]
pub mod signals;

/// Why the operating system did not do what was asked.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// A file could not be read or written.
    #[error("{path}: {source}")]
    File {
        /// The file.
        path: std::path::PathBuf,
        /// What the system said.
        #[source]
        source: std::io::Error,
    },
    /// A file is larger than what may be read of it.
    #[error("{path}: larger than the {limit} bytes that may be read")]
    TooLarge {
        /// The file.
        path: std::path::PathBuf,
        /// The most that may be read.
        limit: u64,
    },
    /// The system's random source gave nothing.
    #[error("the system's random source failed: {0}")]
    Random(getrandom::Error),
    /// A socket, the readiness loop or a signal could not be set up or
    /// used.
    #[error("{what}: {source}")]
    System {
        /// What was being done.
        what: &'static str,
        /// What the system said.
        #[source]
        source: std::io::Error,
    },
    /// A datagram arrived without the address it was sent to, so no
    /// answer can be made to leave from that address.
    #[error("a datagram arrived without its packet information")]
    NoPacketInfo,
    /// An answer was to leave by one family's socket for the other
    /// family's address.
    #[error("an IPv4 and an IPv6 address in one send")]
    Family,
}

/// Sixty-four bits from the system's random source: half of an index's
/// hash key.
///
/// # Errors
///
/// [`Error::Random`] if the system has no randomness to give, in which
/// case no index may be built: a key that can be guessed is no key.
pub fn random_u64() -> Result<u64, Error> {
    getrandom::u64().map_err(Error::Random)
}

/// The error for `what` failing, from the standard library's error or
/// `nix`'s.
#[cfg(target_os = "linux")]
fn system<E: Into<std::io::Error>>(what: &'static str) -> impl Fn(E) -> Error {
    move |source| Error::System {
        what,
        source: source.into(),
    }
}
