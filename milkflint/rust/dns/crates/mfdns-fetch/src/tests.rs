//! gzip streams and the limits of a fetch, fed in any pieces.

use core::cell::Cell;
use core::time::Duration;

use miniz_oxide::deflate::compress_to_vec;
use proptest::prelude::*;

use crate::gzip::crc32;
use crate::{Body, Failure, GzipError, Limits, Uclient, read_all};

/// `data` as gzip, with `header`'s flags and fields in place of the
/// plain header's.
fn gzipped_with(data: &[u8], flags: u8, fields: &[u8]) -> Vec<u8> {
    let mut stream = vec![0x1F, 0x8B, 8, flags, 0, 0, 0, 0, 0, 3];
    stream.extend_from_slice(fields);
    stream.extend(compress_to_vec(data, 6));
    stream.extend(crc32(0, data).to_le_bytes());
    stream.extend(u32::try_from(data.len()).unwrap().to_le_bytes());
    stream
}

fn gzipped(data: &[u8]) -> Vec<u8> {
    gzipped_with(data, 0, &[])
}

/// What a body with `limits` makes of `stream` fed in pieces cut at
/// `cuts`, on a clock that never moves: the list's bytes, or the failure.
fn fed(stream: &[u8], cuts: &[usize], limits: Limits) -> Result<Vec<u8>, Failure> {
    let now = || Duration::ZERO;
    let mut body = Body::new(limits, &now);
    let mut list = Vec::new();
    let mut rest = stream;
    for cut in cuts {
        let (piece, after) = rest.split_at((*cut).min(rest.len()));
        body.feed(piece, &mut |out| list.extend_from_slice(out))?;
        rest = after;
    }
    body.feed(rest, &mut |out| list.extend_from_slice(out))?;
    let len = body.finish()?;
    // what it counted is what it handed on
    if usize::try_from(len).ok() == Some(list.len()) {
        Ok(list)
    } else {
        Err(Failure::Network(None))
    }
}

fn reason(result: Result<Vec<u8>, Failure>) -> String {
    match result {
        Ok(list) => format!("ok {}", list.len()),
        Err(Failure::Gzip(error)) => format!("gzip {error:?}"),
        Err(failure) => failure.as_str().to_owned(),
    }
}

const LIST: &[u8] = b"! Title: a list\n||ads.example.com^\n||tracker.net^\n";

#[test]
fn the_crc_of_the_standard_check_string() {
    assert_eq!(crc32(0, b"123456789"), 0xCBF4_3926);
    assert_eq!(crc32(0, b""), 0);
    // carried on over pieces, the same as over the whole
    assert_eq!(crc32(crc32(0, b"1234"), b"56789"), 0xCBF4_3926);
}

/// CRC-32 a bit at a time, as RFC 1952 defines it.
fn crc32_by_bits(crc: u32, bytes: &[u8]) -> u32 {
    let mut c = !crc;
    for octet in bytes {
        c ^= u32::from(*octet);
        for _ in 0..8 {
            c = if c & 1 == 1 {
                0xEDB8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
        }
    }
    !c
}

proptest::proptest! {
    /// Eight octets at a time, and the octets left over one at a time,
    /// in pieces of any size: the same CRC as a bit at a time.
    #[test]
    fn the_crc_eight_octets_at_a_time_is_the_crc(
        bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..100),
        cut in 0_usize..100,
    ) {
        let (first, second) = bytes.split_at(cut.min(bytes.len()));
        proptest::prop_assert_eq!(crc32(0, &bytes), crc32_by_bits(0, &bytes));
        proptest::prop_assert_eq!(crc32(crc32(0, first), second), crc32_by_bits(0, &bytes));
    }
}

#[test]
fn a_list_plain_or_gzipped_comes_out_the_same() {
    assert_eq!(fed(LIST, &[], Limits::DEFAULT).unwrap(), LIST);
    assert_eq!(fed(&gzipped(LIST), &[], Limits::DEFAULT).unwrap(), LIST);
    // a header with every optional field: extra, name, comment, its CRC
    let fields = [
        &[3, 0, b'a', b'b', b'c'][..],
        b"list.txt\0",
        b"a comment\0",
        &[0x12, 0x34],
    ]
    .concat();
    let all = gzipped_with(LIST, 0x02 | 0x04 | 0x08 | 0x10, &fields);
    assert_eq!(fed(&all, &[], Limits::DEFAULT).unwrap(), LIST);
    // a byte at a time, the header and the trailer cut too
    let cuts = vec![1; all.len()];
    assert_eq!(fed(&all, &cuts, Limits::DEFAULT).unwrap(), LIST);
    // an empty list is an empty list
    assert_eq!(fed(&gzipped(b""), &[], Limits::DEFAULT).unwrap(), b"");
    assert_eq!(fed(b"", &[], Limits::DEFAULT).unwrap(), b"");
}

#[test]
fn a_damaged_gzip_stream_is_refused() {
    let stream = gzipped(LIST);
    let cases: [(Vec<u8>, &str); 7] = [
        // another method, and a reserved flag
        ([&stream[..2], &[9], &stream[3..]].concat(), "gzip Header"),
        (
            [&stream[..3], &[0x20], &stream[4..]].concat(),
            "gzip Header",
        ),
        // the data damaged
        (
            [&stream[..10], &[0xFF; 8], &stream[18..]].concat(),
            "gzip Data",
        ),
        // the trailer's CRC and its length
        (
            {
                let mut damaged = stream.clone();
                let crc = damaged.len() - 8;
                damaged[crc] ^= 1;
                damaged
            },
            "gzip Trailer",
        ),
        (
            {
                let mut damaged = stream.clone();
                let len = damaged.len() - 1;
                damaged[len] ^= 1;
                damaged
            },
            "gzip Trailer",
        ),
        // cut short, and run long
        (stream[..stream.len() - 3].to_vec(), "gzip Truncated"),
        ([&stream[..], b"x"].concat(), "gzip Trailing"),
    ];
    for (bytes, expected) in cases {
        assert_eq!(reason(fed(&bytes, &[], Limits::DEFAULT)), expected);
    }
    // a header whose name never ends is refused once it is longer than any
    let endless = [
        &[0x1F, 0x8B, 8, 0x08, 0, 0, 0, 0, 0, 3][..],
        &vec![b'n'; 70_000],
    ]
    .concat();
    assert_eq!(reason(fed(&endless, &[], Limits::DEFAULT)), "gzip Header");
    // and a stream that is only the start of a header is cut short
    assert_eq!(
        reason(fed(&stream[..5], &[], Limits::DEFAULT)),
        "gzip Truncated"
    );
}

#[test]
fn what_starts_like_a_web_page_is_no_list() {
    for page in [
        &b"<!DOCTYPE html><html>"[..],
        b"\n  \r\n<html><body>Sign in to the network</body></html>",
        b"<?xml version=\"1.0\"?>",
    ] {
        assert_eq!(reason(fed(page, &[], Limits::DEFAULT)), "html");
        assert_eq!(reason(fed(&gzipped(page), &[], Limits::DEFAULT)), "html");
        // however it is cut
        assert_eq!(reason(fed(page, &[1, 1, 1], Limits::DEFAULT)), "html");
    }
    // a list that has a < further on is a list
    assert!(fed(b"||a.example^\n# <b>\n", &[], Limits::DEFAULT).is_ok());
}

#[test]
fn a_fetch_stays_within_its_limits() {
    let small = Limits {
        bytes_in: 100,
        bytes_out: 200,
        ratio: 30,
        ..Limits::DEFAULT
    };
    assert!(fed(&[b'a'; 100], &[], small).is_ok());
    assert_eq!(reason(fed(&[b'a'; 101], &[], small)), "too-large");
    // under the limit in, over it out
    let zeros = gzipped(&[b'0'; 201]);
    assert!(zeros.len() <= 100);
    assert_eq!(reason(fed(&zeros, &[], small)), "too-large");
    // inflated more than the ratio allows, wherever it is cut
    let bomb = gzipped(&vec![b'0'; 100_000]);
    assert_eq!(reason(fed(&bomb, &[], Limits::DEFAULT)), "ratio");
    assert_eq!(reason(fed(&bomb, &[7, 30, 3], Limits::DEFAULT)), "ratio");
    let generous = Limits {
        ratio: 1000,
        ..Limits::DEFAULT
    };
    assert!(fed(&bomb, &[], generous).is_ok());
}

#[test]
fn a_fetch_that_takes_too_long_is_stopped() {
    let now = Cell::new(Duration::ZERO);
    let clock = || now.get();
    let limits = Limits {
        total: Duration::from_secs(10),
        ..Limits::DEFAULT
    };
    let mut body = Body::new(limits, &clock);
    let mut list = Vec::new();
    body.feed(b"||a.example^\n", &mut |out| list.extend_from_slice(out))
        .unwrap();
    now.set(Duration::from_secs(10));
    body.feed(b"||b.example^\n", &mut |out| list.extend_from_slice(out))
        .unwrap();
    now.set(Duration::from_secs(11));
    let late = body.feed(b"||c.example^\n", &mut |out| list.extend_from_slice(out));
    assert!(matches!(late, Err(Failure::TooSlow)), "{late:?}");
    assert_eq!(list, b"||a.example^\n||b.example^\n");
    // the reasons each have a word and a sentence
    for failure in [
        Failure::Network(Some(4)),
        Failure::Network(None),
        Failure::TooLarge,
        Failure::TooSlow,
        Failure::Ratio,
        Failure::Gzip(GzipError::Data),
        Failure::Html,
        Failure::Start(std::io::Error::other("x")),
    ] {
        assert_ne!(failure.as_str(), "");
        assert_ne!(failure.to_string(), "");
    }
}

proptest! {
    /// Any bytes, gzipped and cut anywhere, come out as they went in.
    #[test]
    fn gzip_cut_anywhere_reads_back(
        data in proptest::collection::vec(any::<u8>(), 0..20_000),
        cuts in proptest::collection::vec(0_usize..3000, 0..12),
    ) {
        // data that may start like a web page is another test's
        let data: Vec<u8> = data.into_iter().map(|octet| if octet == b'<' { b'>' } else { octet }).collect();
        let generous = Limits { ratio: 10_000, ..Limits::DEFAULT };
        prop_assert_eq!(fed(&gzipped(&data), &cuts, generous).unwrap(), data);
    }

    /// Bytes that are not a gzip stream, past a gzip header, are refused
    /// or read; never a panic, and never more out than the limits.
    #[test]
    fn any_bytes_after_a_header(tail in proptest::collection::vec(any::<u8>(), 0..2000)) {
        let stream = [&[0x1F, 0x8B, 8, 0, 0, 0, 0, 0, 0, 3][..], &tail].concat();
        let small = Limits { bytes_out: 4096, ..Limits::DEFAULT };
        if let Ok(list) = fed(&stream, &[], small) {
            prop_assert!(list.len() <= 4096);
        }
    }
}

/// A pipe that gives what it has a turn at a time.
struct Turns(Vec<std::io::Result<&'static [u8]>>);

impl std::io::Read for Turns {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let Some(turn) = self.0.pop() else {
            return Ok(0);
        };
        let piece = turn?;
        buffer[..piece.len()].copy_from_slice(piece);
        Ok(piece.len())
    }
}

#[test]
fn a_read_that_is_interrupted_goes_on_and_one_that_fails_ends() {
    use std::io::ErrorKind::{BrokenPipe, Interrupted};
    let now = || Duration::ZERO;
    let read = |turns| {
        let mut body = Body::new(Limits::DEFAULT, &now);
        let mut list = Vec::new();
        let ended = read_all(Turns(turns), &mut body, &mut |piece| {
            list.extend_from_slice(piece);
        });
        (ended.is_ok(), list)
    };
    // (the last is the first turn)
    let whole = vec![Ok(&b"net"[..]), Err(Interrupted.into()), Ok(&b"ads."[..])];
    assert_eq!(read(whole), (true, b"ads.net".to_vec()));
    let broken = vec![Ok(&b"net"[..]), Err(BrokenPipe.into()), Ok(&b"ads."[..])];
    assert_eq!(read(broken), (false, b"ads.".to_vec()));
}

/// Debug output ends up in logs: counts, never what was fetched.
#[test]
fn debug_output_shows_no_list() {
    let now = || Duration::ZERO;
    let mut body = Body::new(Limits::DEFAULT, &now);
    body.feed(b"", &mut |_| {}).unwrap();
    body.feed(LIST, &mut |_| {}).unwrap();
    let shown = format!("{body:?}");
    assert_eq!(shown, "Body { bytes_in: 50, bytes_out: 50, .. }");
    let fetcher = Uclient::new("/bin/uclient-fetch".into(), Limits::DEFAULT, &now);
    assert!(format!("{fetcher:?}").contains("uclient-fetch"));
}
