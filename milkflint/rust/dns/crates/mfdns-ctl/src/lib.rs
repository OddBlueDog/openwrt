//! The control protocol of MilkFlint's DNS filter.
//!
//! The front answers devices; everything else talks to the front. The
//! monitor asks whether it is alive, the update tool tells it which index
//! to load, and the page reads its statistics and asks it about a name.
//! All of that goes over one Unix socket, as the messages defined here.
//!
//! A message is a frame: a length, a version, a kind, and that kind's
//! fields ([`Request`] one way, [`Response`] the other). The front's
//! settings ([`Config`]) and who is filtered how ([`Policies`]) are
//! messages too, each kept in a file, so that what is read at a start and
//! what is read again on a change are the same bytes.
//!
//! ```text
//! 4 B  the length of all that follows, little-endian
//! 1 B  the version ([`VERSION`])
//! 1 B  the kind of message
//! ...  its fields: little-endian numbers; byte strings and lists
//!      behind a 16-bit count
//! ```
//!
//! Decoding takes nothing on trust: a field that is cut short, a value
//! that means nothing and an octet left over are each an error. The crate
//! has no dependencies and no `unsafe`, and does no input or output.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;
#[cfg(test)]
extern crate std;

mod codec;

use alloc::vec::Vec;
use core::fmt;

use codec::{In, Out};

/// The version of the protocol: any change to a message is another number.
///
/// 2: the status says what was dropped, and which index was set aside.
/// 3: the counts of each five minutes of the last day, a request of their
/// own.
/// 4: policies, and a request to read them again; a name can be checked as
/// a device or a profile; lookups say whom they were decided for, and may
/// have been asked for under another name.
/// 5: the apps a profile is kept from, their domains, and lookups blocked
/// for being an app's.
pub const VERSION: u8 = 5;

/// The octets of a frame's length.
pub const PREFIX_LEN: usize = 4;

/// The longest a frame may be after its length: a page of recent lookups
/// with names of the longest kind fits with room to spare.
pub const MAX_FRAME: usize = 256 * 1024;

/// Buckets in an hour's time-to-answer histogram.
pub const TOOK_BUCKETS: usize = 12;

/// Why bytes are not a message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CtlError {
    /// The bytes end inside a field.
    Truncated,
    /// Octets are left after the message's last field.
    Trailing,
    /// A length that no frame may have; the length it claims.
    Length(u32),
    /// Another version of the protocol; the one it claims.
    Version(u8),
    /// A kind of message this side does not read; its number.
    Kind(u8),
    /// A field holds a value that means nothing.
    Value,
}

impl fmt::Display for CtlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Truncated => f.write_str("the message ends inside a field"),
            Self::Trailing => f.write_str("bytes are left after the message's last field"),
            Self::Length(length) => write!(f, "a frame of {length} bytes"),
            Self::Version(version) => write!(f, "protocol version {version}, not {VERSION}"),
            Self::Kind(kind) => write!(f, "message kind {kind} is not read here"),
            Self::Value => f.write_str("a field holds a value that means nothing"),
        }
    }
}

impl core::error::Error for CtlError {}

/// Defines an enum that travels as one octet.
macro_rules! octet_enum {
    ($(#[$meta:meta])* $name:ident { $($(#[$about:meta])* $variant:ident = $code:literal,)+ }) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum $name {
            $($(#[$about])* $variant,)+
        }

        impl $name {
            const fn code(self) -> u8 {
                match self {
                    $(Self::$variant => $code,)+
                }
            }

            const fn from_code(code: u8) -> Result<Self, CtlError> {
                match code {
                    $($code => Ok(Self::$variant),)+
                    _ => Err(CtlError::Value),
                }
            }
        }
    };
}

mod policies;

pub use policies::{
    APP_DOMAINS_MAX, AppDomain, CLIENTS_MAX, Client, PROFILE_LISTS_MAX, PROFILES_MAX, Policies,
    Profile, Restrict, SUBNETS_MAX, Subnet,
};

octet_enum! {
    /// A setting that is on or off.
    Flag {
        /// Off.
        Off = 0,
        /// On.
        On = 1,
    }
}

octet_enum! {
    /// What the filter does with a name the rules block.
    Mode {
        /// Answers it as blocked.
        Block = 0,
        /// Passes it on and notes that it would have been blocked.
        Observe = 1,
    }
}

octet_enum! {
    /// What a blocked name gets back.
    BlockedWith {
        /// The null address, or an answer with no records.
        NullAddress = 0,
        /// NXDOMAIN.
        NxDomain = 1,
    }
}

octet_enum! {
    /// A top list.
    TopList {
        /// Names that were blocked, or would have been.
        BlockedNames = 0,
        /// Names that were passed on.
        AllowedNames = 1,
        /// Devices, by their lookups.
        Devices = 2,
    }
}

octet_enum! {
    /// Why the front did not do what it was asked.
    Refusal {
        /// There is no index file where one should be.
        NoIndex = 0,
        /// The file is not a valid index.
        NotAnIndex = 1,
        /// The file is an index, but not the one that was named.
        WrongIndex = 2,
        /// That index made the front fail before, and is not tried again.
        Quarantined = 3,
        /// The settings file is missing or is not one.
        BadConfig = 4,
        /// What was asked about is not a domain name.
        BadName = 5,
        /// The policy file is not one.
        BadPolicies = 6,
    }
}

octet_enum! {
    /// What became of a lookup.
    Outcome {
        /// Answered here for what it is.
        Special = 0,
        /// Answered as blocked.
        Blocked = 1,
        /// Would have been blocked; passed on.
        Observed = 2,
        /// Allowed by a rule; passed on.
        Allowed = 3,
        /// No rule about it; passed on and answered.
        Forwarded = 4,
        /// Passed on because the filter is paused.
        Paused = 5,
        /// Passed on, and no answer came back.
        Failed = 6,
        /// Asked for under another name, for safe results.
        Rewritten = 7,
        /// Answered as blocked for being an app's.
        App = 8,
    }
}

octet_enum! {
    /// What the rules say about a name.
    Verdict {
        /// Answered here for what it is.
        Special = 0,
        /// Blocked.
        Blocked = 1,
        /// Would be blocked; the filter only observes.
        Observed = 2,
        /// Allowed by a rule that says so.
        Allowed = 3,
        /// No rule says anything about it.
        Unlisted = 4,
        /// The filter is paused.
        Paused = 5,
        /// Asked for under another name, for safe results.
        Rewritten = 6,
    }
}

octet_enum! {
    /// Whose rule decided.
    Cause {
        /// No rule did.
        None = 0,
        /// One of the user's own rules.
        OwnRule = 1,
        /// Lists.
        Lists = 2,
        /// The name is an app's that is being kept from the device.
        App = 3,
    }
}

octet_enum! {
    /// What is done with a lookup.
    Action {
        /// Answered here.
        Answer = 0,
        /// Passed to the resolver.
        Forward = 1,
        /// Passed to the resolver, and the CNAME targets of its answer
        /// checked.
        ForwardAndScreen = 2,
    }
}

/// One port the front listens on, and where it passes on what it does not
/// block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Listener {
    /// The port devices are redirected to.
    pub port: u16,
    /// The port on loopback of the resolver behind it.
    pub upstream: u16,
}

/// The front's settings: written by the router's side as a file, read by
/// the front when it starts and when it is told to read them again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    /// Block, or only observe.
    pub mode: Mode,
    /// The answer a blocked name gets.
    pub blocked_with: BlockedWith,
    /// How long, in seconds, an answer made by the front may be cached.
    pub ttl: u32,
    /// Answer the browsers' canary name.
    pub keep_browsers: Flag,
    /// Answer iCloud Private Relay's names.
    pub private_relay_off: Flag,
    /// Keep each hour's counters.
    pub hourly: Flag,
    /// Keep the busiest names and devices.
    pub names: Flag,
    /// Keep the last lookups.
    pub recent: Flag,
    /// Names no list may block: the local domain, the router's own name.
    pub protected: Vec<Vec<u8>>,
    /// The ports to listen on.
    pub listeners: Vec<Listener>,
}

/// Whom a name is checked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Whom {
    /// A device bound to no profile.
    Everyone,
    /// The profile with this tag.
    Profile(u32),
    /// Whatever the device at this address, IPv4 mapped into IPv6, is
    /// bound to.
    Address([u8; 16]),
}

/// What the front is asked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Request {
    /// Are you there, and what are you serving?
    Ping,
    /// Load the index file, which must have this checksum.
    Load {
        /// The checksum of the index that was built.
        checksum: u64,
    },
    /// Read the settings and the user's rules again.
    Reload,
    /// Read the policy file again.
    ReloadPolicies,
    /// Pass everything on for this many seconds; 0 ends a pause.
    Pause {
        /// How long.
        seconds: u32,
    },
    /// The counters of each hour of the last day.
    Hours,
    /// The counts of each five minutes of the last day.
    FiveMinutes,
    /// One of the top lists.
    Top(TopList),
    /// A page of the last lookups, oldest first, after the first `skip`.
    Recent {
        /// How many rows to pass over.
        skip: u32,
    },
    /// Forget the statistics.
    Clear,
    /// What would be done with a lookup of this name and type?
    Explain {
        /// The name, as text.
        name: Vec<u8>,
        /// The record type.
        kind: u16,
        /// Who would be asking.
        whom: Whom,
    },
}

/// What the front is serving.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Status {
    /// Seconds since the front started.
    pub uptime_secs: u64,
    /// The checksum of the index in use, if one is.
    pub index: Option<u64>,
    /// Distinct names with block rules. Excludes ancestor markers and
    /// includes names with only type-restricted rules.
    pub entries: u32,
    /// Lists in that index.
    pub lists: u8,
    /// Lookups since the start.
    pub asked: u64,
    /// Of them, those answered as blocked.
    pub blocked: u64,
    /// Seconds left of a pause; 0 when filtering.
    pub paused_secs: u32,
    /// Lookups waiting for the resolver's answer.
    pub in_flight: u16,
    /// The checksum of an index the front set aside because it stopped
    /// while loading it, if it did.
    pub quarantined: Option<u64>,
    /// What was dropped since the start, and why.
    pub dropped: Dropped,
}

/// What was dropped, and why: none of it reaches the statistics, which
/// are about lookups that got a verdict.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Dropped {
    /// Packets from devices that were not queries the filter reads.
    pub unreadable: u64,
    /// Queries dropped because a cap was reached.
    pub over_a_cap: u64,
    /// Datagrams from the resolver that answered no waiting lookup, or
    /// were not answers at all.
    pub stray_answers: u64,
    /// TCP connections refused or cut: over a cap, too slow, sending what
    /// is not DNS, or not taking what was written to them.
    pub tcp_cut: u64,
    /// Datagrams the system would not send, to a device or to the
    /// resolver.
    pub unsent: u64,
}

/// One hour's counters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hour {
    /// Which hour: whole hours since the front started.
    pub number: u64,
    /// Lookups.
    pub asked: u32,
    /// Answered as blocked.
    pub blocked: u32,
    /// Passed on and answered.
    pub forwarded: u32,
    /// Passed on and never answered.
    pub failed: u32,
    /// How long answers took, bucket by bucket.
    pub took: [u32; TOOK_BUCKETS],
    /// The lists that blocked something, each with how often.
    pub by_list: Vec<(u8, u32)>,
}

/// What was counted in five minutes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FiveMinutes {
    /// Lookups.
    pub asked: u32,
    /// Answered as blocked.
    pub blocked: u32,
}

/// One line of a top list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TopEntry {
    /// The name as text, or the device's 16-octet address.
    pub key: Vec<u8>,
    /// How often it was counted: never less than the truth.
    pub count: u32,
    /// The most the count can be over the truth by.
    pub over: u32,
    /// For a device, how many of its lookups were blocked.
    pub extra: u32,
}

/// One of the last lookups.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    /// When, in seconds since the front started.
    pub at_secs: u32,
    /// The device's address, IPv4 mapped into IPv6.
    pub device: [u8; 16],
    /// The name asked, as text.
    pub name: Vec<u8>,
    /// The record type asked for.
    pub kind: u16,
    /// What became of it.
    pub outcome: Outcome,
    /// The lists that blocked it or would have: a bit a list. For
    /// [`Outcome::App`], the apps it is one of, a bit each.
    pub lists: u64,
    /// How long the answer took, in microseconds.
    pub took_micros: u32,
    /// The tag of the profile it was decided under; 0 for everyone else.
    pub profile: u32,
}

/// What would be done with a lookup, and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Explained {
    /// What the rules say.
    pub verdict: Verdict,
    /// Whose rule decided.
    pub cause: Cause,
    /// The names of the lists that decided, if lists did.
    pub lists: Vec<Vec<u8>>,
    /// How many labels, from the right, of the name the rule is on.
    pub labels: u8,
    /// What is done.
    pub action: Action,
    /// The name asked for instead, as text; empty when the name itself is.
    pub instead: Vec<u8>,
    /// The apps that decided, a bit each, if apps did.
    pub apps: u64,
}

/// What the front answers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Response {
    /// To [`Request::Ping`].
    Status(Status),
    /// It was done.
    Done,
    /// It was not, and why.
    Refused(Refusal),
    /// To [`Request::Hours`]: the hours, oldest first, and the time they
    /// are counted from.
    Hours {
        /// Seconds since the front started, now.
        now_secs: u64,
        /// The hours in which something was counted.
        hours: Vec<Hour>,
    },
    /// To [`Request::FiveMinutes`]: every five minutes of the last day
    /// since the front started, oldest first, those with nothing counted
    /// included; none while the hourly counters are off.
    FiveMinutes {
        /// Seconds since the front started, now.
        now_secs: u64,
        /// How long each lasts, in seconds.
        secs: u32,
        /// The number of the first: how many such lasted before it since
        /// the front started.
        first: u64,
        /// Each one's counts, the first's first.
        counts: Vec<FiveMinutes>,
    },
    /// To [`Request::Top`]: the lines, in no order; a key may come twice,
    /// once for each half of the day.
    Top(Vec<TopEntry>),
    /// To [`Request::Recent`]: a page of rows, and whether there are more
    /// after it.
    Recent {
        /// The rows, oldest first.
        rows: Vec<Row>,
        /// Whether asking again, past these, gives more.
        more: Flag,
    },
    /// To [`Request::Explain`].
    Explained(Explained),
}

/// The length of the frame whose first four octets are `prefix`: how many
/// more octets to read.
///
/// # Errors
///
/// [`CtlError::Length`] for a frame too short to hold a version and a
/// kind, or longer than [`MAX_FRAME`].
pub fn frame_len(prefix: [u8; PREFIX_LEN]) -> Result<usize, CtlError> {
    let length = u32::from_le_bytes(prefix);
    usize::try_from(length)
        .ok()
        .filter(|length| (2..=MAX_FRAME).contains(length))
        .ok_or(CtlError::Length(length))
}

/// What follows the length in a whole frame, such as a file holds: the
/// frame must be exactly as long as it says.
///
/// # Errors
///
/// [`CtlError::Truncated`], [`CtlError::Trailing`] or
/// [`CtlError::Length`] when it is not.
pub fn body(frame: &[u8]) -> Result<&[u8], CtlError> {
    let (prefix, rest) = frame
        .split_first_chunk::<PREFIX_LEN>()
        .ok_or(CtlError::Truncated)?;
    let length = frame_len(*prefix)?;
    match rest.len().cmp(&length) {
        core::cmp::Ordering::Less => Err(CtlError::Truncated),
        core::cmp::Ordering::Greater => Err(CtlError::Trailing),
        core::cmp::Ordering::Equal => Ok(rest),
    }
}

/// Starts a frame of `kind`: room for the length, then the version and
/// the kind.
fn start(kind: u8) -> Out {
    let mut out = Out::default();
    out.u32(0);
    out.u8(VERSION);
    out.u8(kind);
    out
}

/// Ends a frame: its length goes in front.
fn finish(out: Out) -> Vec<u8> {
    let mut frame = out.0;
    let length = u32::try_from(frame.len().saturating_sub(PREFIX_LEN)).unwrap_or(u32::MAX);
    if let Some(prefix) = frame.first_chunk_mut::<PREFIX_LEN>() {
        *prefix = length.to_le_bytes();
    }
    frame
}

/// Reads a frame's version and kind off what follows its length.
fn open(after_length: &[u8]) -> Result<(u8, In<'_>), CtlError> {
    let mut input = In(after_length);
    let version = input.u8()?;
    if version != VERSION {
        return Err(CtlError::Version(version));
    }
    Ok((input.u8()?, input))
}

const KIND_PING: u8 = 1;
const KIND_LOAD: u8 = 2;
const KIND_RELOAD: u8 = 3;
const KIND_PAUSE: u8 = 4;
const KIND_HOURS: u8 = 5;
const KIND_TOP: u8 = 6;
const KIND_RECENT: u8 = 7;
const KIND_CLEAR: u8 = 8;
const KIND_EXPLAIN: u8 = 9;
const KIND_FIVE_MINUTES: u8 = 10;
const KIND_RELOAD_POLICIES: u8 = 11;
const KIND_CONFIG: u8 = 64;
const KIND_POLICIES: u8 = 65;
const KIND_STATUS: u8 = 129;
const KIND_DONE: u8 = 130;
const KIND_REFUSED: u8 = 131;
const KIND_HOURS_ANSWER: u8 = 132;
const KIND_TOP_ANSWER: u8 = 133;
const KIND_RECENT_ANSWER: u8 = 134;
const KIND_EXPLAINED: u8 = 135;
const KIND_FIVE_MINUTES_ANSWER: u8 = 136;

impl Request {
    /// The request as a whole frame, its length in front.
    pub fn encode(&self) -> Vec<u8> {
        let out = match self {
            Self::Ping => start(KIND_PING),
            Self::Load { checksum } => {
                let mut out = start(KIND_LOAD);
                out.u64(*checksum);
                out
            }
            Self::Reload => start(KIND_RELOAD),
            Self::ReloadPolicies => start(KIND_RELOAD_POLICIES),
            Self::Pause { seconds } => {
                let mut out = start(KIND_PAUSE);
                out.u32(*seconds);
                out
            }
            Self::Hours => start(KIND_HOURS),
            Self::FiveMinutes => start(KIND_FIVE_MINUTES),
            Self::Top(which) => {
                let mut out = start(KIND_TOP);
                out.u8(which.code());
                out
            }
            Self::Recent { skip } => {
                let mut out = start(KIND_RECENT);
                out.u32(*skip);
                out
            }
            Self::Clear => start(KIND_CLEAR),
            Self::Explain { name, kind, whom } => {
                let mut out = start(KIND_EXPLAIN);
                out.bytes(name);
                out.u16(*kind);
                whom.encode(&mut out);
                out
            }
        };
        finish(out)
    }

    /// Reads a request from what follows a frame's length.
    ///
    /// # Errors
    ///
    /// [`CtlError`] says why the bytes are not a request.
    pub fn decode(after_length: &[u8]) -> Result<Self, CtlError> {
        let (kind, mut input) = open(after_length)?;
        let request = match kind {
            KIND_PING => Self::Ping,
            KIND_LOAD => Self::Load {
                checksum: input.u64()?,
            },
            KIND_RELOAD => Self::Reload,
            KIND_RELOAD_POLICIES => Self::ReloadPolicies,
            KIND_PAUSE => Self::Pause {
                seconds: input.u32()?,
            },
            KIND_HOURS => Self::Hours,
            KIND_FIVE_MINUTES => Self::FiveMinutes,
            KIND_TOP => Self::Top(TopList::from_code(input.u8()?)?),
            KIND_RECENT => Self::Recent { skip: input.u32()? },
            KIND_CLEAR => Self::Clear,
            KIND_EXPLAIN => Self::Explain {
                name: input.bytes()?.to_vec(),
                kind: input.u16()?,
                whom: Whom::decode(&mut input)?,
            },
            other => return Err(CtlError::Kind(other)),
        };
        input.end()?;
        Ok(request)
    }
}

impl Whom {
    fn encode(self, out: &mut Out) {
        match self {
            Self::Everyone => out.u8(0),
            Self::Profile(tag) => {
                out.u8(1);
                out.u32(tag);
            }
            Self::Address(address) => {
                out.u8(2);
                out.0.extend_from_slice(&address);
            }
        }
    }

    fn decode(input: &mut In<'_>) -> Result<Self, CtlError> {
        match input.u8()? {
            0 => Ok(Self::Everyone),
            1 => Ok(Self::Profile(input.u32()?)),
            2 => Ok(Self::Address(input.take()?)),
            _ => Err(CtlError::Value),
        }
    }
}

impl Hour {
    fn encode(&self, out: &mut Out) {
        out.u64(self.number);
        for count in [self.asked, self.blocked, self.forwarded, self.failed] {
            out.u32(count);
        }
        for count in self.took {
            out.u32(count);
        }
        out.count(self.by_list.len());
        for (list, count) in self.by_list.iter().take(usize::from(u16::MAX)) {
            out.u8(*list);
            out.u32(*count);
        }
    }

    fn decode(input: &mut In<'_>) -> Result<Self, CtlError> {
        let number = input.u64()?;
        let (asked, blocked, forwarded, failed) =
            (input.u32()?, input.u32()?, input.u32()?, input.u32()?);
        let mut took = [0_u32; TOOK_BUCKETS];
        for count in &mut took {
            *count = input.u32()?;
        }
        let by_list = input.list(|item| Ok((item.u8()?, item.u32()?)))?;
        Ok(Self {
            number,
            asked,
            blocked,
            forwarded,
            failed,
            took,
            by_list,
        })
    }
}

impl Row {
    fn encode(&self, out: &mut Out) {
        out.u32(self.at_secs);
        out.0.extend_from_slice(&self.device);
        out.bytes(&self.name);
        out.u16(self.kind);
        out.u8(self.outcome.code());
        out.u64(self.lists);
        out.u32(self.took_micros);
        out.u32(self.profile);
    }

    fn decode(input: &mut In<'_>) -> Result<Self, CtlError> {
        Ok(Self {
            at_secs: input.u32()?,
            device: input.take()?,
            name: input.bytes()?.to_vec(),
            kind: input.u16()?,
            outcome: Outcome::from_code(input.u8()?)?,
            lists: input.u64()?,
            took_micros: input.u32()?,
            profile: input.u32()?,
        })
    }
}

impl Response {
    /// The response as a whole frame, its length in front.
    pub fn encode(&self) -> Vec<u8> {
        let out = match self {
            Self::Status(status) => {
                let mut out = start(KIND_STATUS);
                out.u64(status.uptime_secs);
                out.checksum(status.index);
                out.u32(status.entries);
                out.u8(status.lists);
                out.u64(status.asked);
                out.u64(status.blocked);
                out.u32(status.paused_secs);
                out.u16(status.in_flight);
                out.checksum(status.quarantined);
                let dropped = status.dropped;
                for count in [
                    dropped.unreadable,
                    dropped.over_a_cap,
                    dropped.stray_answers,
                    dropped.tcp_cut,
                    dropped.unsent,
                ] {
                    out.u64(count);
                }
                out
            }
            Self::Done => start(KIND_DONE),
            Self::Refused(why) => {
                let mut out = start(KIND_REFUSED);
                out.u8(why.code());
                out
            }
            Self::Hours { now_secs, hours } => {
                let mut out = start(KIND_HOURS_ANSWER);
                out.u64(*now_secs);
                out.count(hours.len());
                for hour in hours.iter().take(usize::from(u16::MAX)) {
                    hour.encode(&mut out);
                }
                out
            }
            Self::FiveMinutes {
                now_secs,
                secs,
                first,
                counts,
            } => {
                let mut out = start(KIND_FIVE_MINUTES_ANSWER);
                out.u64(*now_secs);
                out.u32(*secs);
                out.u64(*first);
                out.count(counts.len());
                for counted in counts.iter().take(usize::from(u16::MAX)) {
                    out.u32(counted.asked);
                    out.u32(counted.blocked);
                }
                out
            }
            Self::Top(entries) => {
                let mut out = start(KIND_TOP_ANSWER);
                out.count(entries.len());
                for entry in entries.iter().take(usize::from(u16::MAX)) {
                    out.bytes(&entry.key);
                    out.u32(entry.count);
                    out.u32(entry.over);
                    out.u32(entry.extra);
                }
                out
            }
            Self::Recent { rows, more } => {
                let mut out = start(KIND_RECENT_ANSWER);
                out.u8(more.code());
                out.count(rows.len());
                for row in rows.iter().take(usize::from(u16::MAX)) {
                    row.encode(&mut out);
                }
                out
            }
            Self::Explained(explained) => {
                let mut out = start(KIND_EXPLAINED);
                out.u8(explained.verdict.code());
                out.u8(explained.cause.code());
                out.count(explained.lists.len());
                for list in explained.lists.iter().take(usize::from(u16::MAX)) {
                    out.bytes(list);
                }
                out.u8(explained.labels);
                out.u8(explained.action.code());
                out.bytes(&explained.instead);
                out.u64(explained.apps);
                out
            }
        };
        finish(out)
    }

    /// Reads a response from what follows a frame's length.
    ///
    /// # Errors
    ///
    /// [`CtlError`] says why the bytes are not a response.
    pub fn decode(after_length: &[u8]) -> Result<Self, CtlError> {
        let (kind, mut input) = open(after_length)?;
        let response = match kind {
            KIND_STATUS => Self::Status(Status {
                uptime_secs: input.u64()?,
                index: input.checksum()?,
                entries: input.u32()?,
                lists: input.u8()?,
                asked: input.u64()?,
                blocked: input.u64()?,
                paused_secs: input.u32()?,
                in_flight: input.u16()?,
                quarantined: input.checksum()?,
                dropped: Dropped {
                    unreadable: input.u64()?,
                    over_a_cap: input.u64()?,
                    stray_answers: input.u64()?,
                    tcp_cut: input.u64()?,
                    unsent: input.u64()?,
                },
            }),
            KIND_DONE => Self::Done,
            KIND_REFUSED => Self::Refused(Refusal::from_code(input.u8()?)?),
            KIND_HOURS_ANSWER => Self::Hours {
                now_secs: input.u64()?,
                hours: input.list(Hour::decode)?,
            },
            KIND_FIVE_MINUTES_ANSWER => Self::FiveMinutes {
                now_secs: input.u64()?,
                secs: input.u32()?,
                first: input.u64()?,
                counts: input.list(|item| {
                    Ok(FiveMinutes {
                        asked: item.u32()?,
                        blocked: item.u32()?,
                    })
                })?,
            },
            KIND_TOP_ANSWER => Self::Top(input.list(|item| {
                Ok(TopEntry {
                    key: item.bytes()?.to_vec(),
                    count: item.u32()?,
                    over: item.u32()?,
                    extra: item.u32()?,
                })
            })?),
            KIND_RECENT_ANSWER => {
                let more = Flag::from_code(input.u8()?)?;
                Self::Recent {
                    rows: input.list(Row::decode)?,
                    more,
                }
            }
            KIND_EXPLAINED => Self::Explained(Explained {
                verdict: Verdict::from_code(input.u8()?)?,
                cause: Cause::from_code(input.u8()?)?,
                lists: input.list(|item| Ok(item.bytes()?.to_vec()))?,
                labels: input.u8()?,
                action: Action::from_code(input.u8()?)?,
                instead: input.bytes()?.to_vec(),
                apps: input.u64()?,
            }),
            other => return Err(CtlError::Kind(other)),
        };
        input.end()?;
        Ok(response)
    }
}

impl Config {
    /// The settings as a whole frame, its length in front: the bytes of
    /// the settings file.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = start(KIND_CONFIG);
        out.u8(self.mode.code());
        out.u8(self.blocked_with.code());
        out.u32(self.ttl);
        for flag in [
            self.keep_browsers,
            self.private_relay_off,
            self.hourly,
            self.names,
            self.recent,
        ] {
            out.u8(flag.code());
        }
        out.count(self.protected.len());
        for name in self.protected.iter().take(usize::from(u16::MAX)) {
            out.bytes(name);
        }
        out.count(self.listeners.len());
        for listener in self.listeners.iter().take(usize::from(u16::MAX)) {
            out.u16(listener.port);
            out.u16(listener.upstream);
        }
        finish(out)
    }

    /// Reads the settings from what follows a frame's length.
    ///
    /// # Errors
    ///
    /// [`CtlError`] says why the bytes are not settings.
    pub fn decode(after_length: &[u8]) -> Result<Self, CtlError> {
        let (kind, mut input) = open(after_length)?;
        if kind != KIND_CONFIG {
            return Err(CtlError::Kind(kind));
        }
        let config = Self {
            mode: Mode::from_code(input.u8()?)?,
            blocked_with: BlockedWith::from_code(input.u8()?)?,
            ttl: input.u32()?,
            keep_browsers: Flag::from_code(input.u8()?)?,
            private_relay_off: Flag::from_code(input.u8()?)?,
            hourly: Flag::from_code(input.u8()?)?,
            names: Flag::from_code(input.u8()?)?,
            recent: Flag::from_code(input.u8()?)?,
            protected: input.list(|item| Ok(item.bytes()?.to_vec()))?,
            listeners: input.list(|item| {
                Ok(Listener {
                    port: item.u16()?,
                    upstream: item.u16()?,
                })
            })?,
        };
        input.end()?;
        Ok(config)
    }
}

#[cfg(test)]
mod tests;

// used by the unit tests
#[cfg(test)]
use proptest as _;
