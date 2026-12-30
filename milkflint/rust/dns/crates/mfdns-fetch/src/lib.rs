//! Fetching a list for MilkFlint's DNS filter.
//!
//! A [`Fetcher`] hands a list's bytes, as they arrive, to whoever reads
//! them, and says why it stopped if it did not finish. [`Uclient`] is the
//! one the router uses: OpenWrt's `uclient-fetch` as a child process
//! writing to a pipe, so there is no TLS code here and certificates are
//! checked against the system's bundle by the program that already does
//! it for package updates. What comes out of the pipe goes through
//! [`Body`], which enforces its limits (time, bytes in,
//! bytes after gunzip, the compression ratio), gunzips a gzip stream
//! (asked for with `Accept-Encoding: gzip`) and checking its trailer, and
//! refuses a page that starts like HTML: what a captive portal or an error
//! page sends instead of a list.
//!
//! A list's address can hold a personal key, so nothing here writes one
//! anywhere: the child's own messages go nowhere.

#![forbid(unsafe_code)]

mod gzip;
#[cfg(test)]
mod tests;

use core::fmt;
use core::time::Duration;
use std::io::{ErrorKind, Read};
use std::path::PathBuf;
use std::process::{Command, Stdio};

pub use gzip::GzipError;
use gzip::{Gunzip, MAGIC};

/// What a fetch may take.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Octets off the network.
    pub bytes_in: u64,
    /// Octets of the list, after gunzip.
    pub bytes_out: u64,
    /// How many times its compressed size the list may be.
    pub ratio: u64,
    /// The whole fetch, from start to end.
    pub total: Duration,
    /// The longest the server may stay silent, as `uclient-fetch -T` has
    /// it.
    pub silence: Duration,
}

impl Limits {
    /// Room for the largest list in the catalog several times over: text
    /// gzips to a third or a quarter, a ratio of 30 is a bomb.
    pub const DEFAULT: Self = Self {
        bytes_in: 32 * 1024 * 1024,
        bytes_out: 64 * 1024 * 1024,
        ratio: 30,
        total: Duration::from_secs(300),
        silence: Duration::from_secs(30),
    };
}

/// Why a fetch did not finish.
#[derive(Debug)]
pub enum Failure {
    /// The fetching program could not be started or read.
    Start(std::io::Error),
    /// It gave up: no connection, a failed certificate check, an HTTP
    /// status other than success, the server silent too long. Its exit
    /// status, if it had one.
    Network(Option<i32>),
    /// More octets than [`Limits::bytes_in`] or [`Limits::bytes_out`].
    TooLarge,
    /// Longer than [`Limits::total`].
    TooSlow,
    /// Inflated more than [`Limits::ratio`] times over.
    Ratio,
    /// A gzip stream that is damaged or cut short.
    Gzip(GzipError),
    /// It starts like an HTML page, not a list.
    Html,
}

impl Failure {
    /// The reason in a word, for a report.
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Start(_) => "start",
            Self::Network(_) => "network",
            Self::TooLarge => "too-large",
            Self::TooSlow => "too-slow",
            Self::Ratio => "ratio",
            Self::Gzip(_) => "gzip",
            Self::Html => "html",
        }
    }
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Start(error) => write!(f, "the fetching program could not run: {error}"),
            Self::Network(Some(status)) => write!(f, "the fetch failed (status {status})"),
            Self::Network(None) => f.write_str("the fetch failed"),
            Self::TooLarge => f.write_str("larger than a list may be"),
            Self::TooSlow => f.write_str("slower than a list may take"),
            Self::Ratio => f.write_str("compressed more than a list can be"),
            Self::Gzip(error) => write!(f, "a damaged gzip stream ({error:?})"),
            Self::Html => f.write_str("a web page, not a list"),
        }
    }
}

impl core::error::Error for Failure {}

/// Hands a list's bytes to `take` as they arrive.
pub trait Fetcher {
    /// Fetches `url`. `take` may have been handed part of the list when
    /// this fails: whoever reads it throws that part away.
    ///
    /// # Errors
    ///
    /// [`Failure`] says why it did not finish.
    fn fetch(&mut self, url: &str, take: &mut dyn FnMut(&[u8])) -> Result<u64, Failure>;
}

/// The bytes of one fetch, checked against its limits on their way to
/// whoever reads the list.
pub struct Body<'t> {
    /// The time, on a clock of the caller's.
    now: &'t dyn Fn() -> Duration,
    started: Duration,
    total: Duration,
    counts: Counts,
    /// Not known until the first two octets have arrived.
    gunzip: Option<Gunzip>,
    plain: bool,
    /// The first octet, held while it arrives alone.
    first: Option<u8>,
}

/// What has come of a fetch so far, against its limits.
struct Counts {
    limits: Limits,
    bytes_in: u64,
    bytes_out: u64,
    /// True once an octet other than white space has been seen.
    begun: bool,
}

impl Counts {
    /// Counts octets of the list and checks them.
    fn take_out(&mut self, piece: &[u8]) -> Result<(), Failure> {
        if !self.begun
            && let Some(first) = piece.iter().find(|octet| !octet.is_ascii_whitespace())
        {
            self.begun = true;
            if *first == b'<' {
                return Err(Failure::Html);
            }
        }
        let len = u64::try_from(piece.len()).unwrap_or(u64::MAX);
        self.bytes_out = self.bytes_out.saturating_add(len);
        if self.bytes_out > self.limits.bytes_out {
            return Err(Failure::TooLarge);
        }
        if self.bytes_out > self.bytes_in.saturating_mul(self.limits.ratio) {
            return Err(Failure::Ratio);
        }
        Ok(())
    }
}

impl fmt::Debug for Body<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Body")
            .field("bytes_in", &self.counts.bytes_in)
            .field("bytes_out", &self.counts.bytes_out)
            .finish_non_exhaustive()
    }
}

impl<'t> Body<'t> {
    /// A fetch starting now, by `now`'s clock.
    pub fn new(limits: Limits, now: &'t dyn Fn() -> Duration) -> Self {
        Self {
            now,
            started: now(),
            total: limits.total,
            counts: Counts {
                limits,
                bytes_in: 0,
                bytes_out: 0,
                begun: false,
            },
            gunzip: None,
            plain: false,
            first: None,
        }
    }

    /// The next `bytes` off the network.
    ///
    /// # Errors
    ///
    /// The [`Failure`] they bring the fetch to.
    pub fn feed(&mut self, bytes: &[u8], take: &mut dyn FnMut(&[u8])) -> Result<(), Failure> {
        if bytes.is_empty() {
            return Ok(());
        }
        if (self.now)().saturating_sub(self.started) > self.total {
            return Err(Failure::TooSlow);
        }
        let counts = &mut self.counts;
        let len = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
        counts.bytes_in = counts.bytes_in.saturating_add(len);
        if counts.bytes_in > counts.limits.bytes_in {
            return Err(Failure::TooLarge);
        }
        // gzip or not is known from the first two octets, which may come
        // one at a time
        let held = self.first.take();
        if self.gunzip.is_none() && !self.plain {
            let start = match (held, bytes) {
                (None, [only]) => {
                    self.first = Some(*only);
                    return Ok(());
                }
                (None, [one, two, ..]) => [*one, *two],
                (Some(one), _) => [one, bytes.first().copied().unwrap_or(0)],
                (None, []) => return Ok(()),
            };
            if start == MAGIC {
                self.gunzip = Some(Gunzip::new());
            } else {
                self.plain = true;
            }
        }
        // the first octets the limits refuse end what is handed on
        let mut refused = None;
        let mut out = |piece: &[u8]| {
            if refused.is_none() {
                match counts.take_out(piece) {
                    Ok(()) => take(piece),
                    Err(failure) => refused = Some(failure),
                }
            }
        };
        let held = held.map(|one| [one]);
        let held = held.as_ref().map_or(&[][..], <[u8; 1]>::as_slice);
        let read = if let Some(gunzip) = &mut self.gunzip {
            gunzip
                .feed(held, &mut out)
                .and_then(|()| gunzip.feed(bytes, &mut out))
                .map_err(Failure::Gzip)
        } else {
            out(held);
            out(bytes);
            Ok(())
        };
        refused.map_or(read, Err)
    }

    /// The fetch has ended: the list's length, if it arrived whole. A body
    /// of one octet is no list: nothing of it was handed on.
    ///
    /// # Errors
    ///
    /// [`Failure::Gzip`] for a gzip stream cut short.
    pub fn finish(&self) -> Result<u64, Failure> {
        if let Some(gunzip) = &self.gunzip {
            gunzip.finish().map_err(Failure::Gzip)?;
        }
        Ok(self.counts.bytes_out)
    }
}

/// OpenWrt's `uclient-fetch`, run once a list.
pub struct Uclient<'t> {
    program: PathBuf,
    limits: Limits,
    now: &'t dyn Fn() -> Duration,
}

impl fmt::Debug for Uclient<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Uclient")
            .field("program", &self.program)
            .field("limits", &self.limits)
            .finish_non_exhaustive()
    }
}

impl<'t> Uclient<'t> {
    /// Fetches with `program` (`/bin/uclient-fetch` on the router) within
    /// `limits`, timed by `now`.
    pub const fn new(program: PathBuf, limits: Limits, now: &'t dyn Fn() -> Duration) -> Self {
        Self {
            program,
            limits,
            now,
        }
    }
}

/// Octets read off the pipe at a time.
const PIECE: usize = 64 * 1024;

/// Hands all of `out` to `body`.
pub(crate) fn read_all(
    mut out: impl Read,
    body: &mut Body<'_>,
    take: &mut dyn FnMut(&[u8]),
) -> Result<(), Failure> {
    let mut buffer = vec![0_u8; PIECE];
    loop {
        match out.read(&mut buffer) {
            Ok(0) => return Ok(()),
            Ok(count) => body.feed(buffer.get(..count).unwrap_or_default(), take)?,
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(error) => return Err(Failure::Start(error)),
        }
    }
}

impl Fetcher for Uclient<'_> {
    fn fetch(&mut self, url: &str, take: &mut dyn FnMut(&[u8])) -> Result<u64, Failure> {
        let silence = self.limits.silence.as_secs().max(1).to_string();
        let mut child = Command::new(&self.program)
            .args(["-q", "-O", "-", "-T", &silence])
            .arg("--header=Accept-Encoding: gzip")
            .arg(url)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            // its messages name the address, which may hold a key
            .stderr(Stdio::null())
            .spawn()
            .map_err(Failure::Start)?;
        let mut body = Body::new(self.limits, self.now);
        let read = child
            .stdout
            .take()
            .ok_or_else(|| Failure::Start(ErrorKind::BrokenPipe.into()))
            .and_then(|out| read_all(out, &mut body, take));
        if read.is_err() {
            // stopped before its end: it is not waited for to finish
            drop(child.kill());
        }
        let status = child.wait().map_err(Failure::Start)?;
        read?;
        if !status.success() {
            return Err(Failure::Network(status.code()));
        }
        body.finish()
    }
}
