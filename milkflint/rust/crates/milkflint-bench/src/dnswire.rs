//! DNS on the wire, as `bench-dns` asked and read it.
//!
//! An `A` question with recursion desired, and from a reply its rcode, how
//! many `A` answers it has and the lowest TTL.

use milkflint_sys::resolv;

/// An `A` question for `name` (a dot at its end adds nothing), recursion
/// desired.
pub fn packet(id: u16, name: &str) -> Vec<u8> {
    let [hi, lo] = id.to_be_bytes();
    let mut q = vec![hi, lo, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0];
    for label in name.split('.').filter(|l| !l.is_empty()) {
        q.push(u8::try_from(label.len()).unwrap_or(u8::MAX));
        q.extend_from_slice(label.as_bytes());
    }
    q.extend_from_slice(&[0, 0, 1, 0, 1]);
    q
}

fn byte(d: &[u8], i: usize) -> usize {
    usize::from(d.get(i).copied().unwrap_or(0))
}

fn u16_at(d: &[u8], i: usize) -> usize {
    (byte(d, i) << 8) | byte(d, i.saturating_add(1))
}

fn u32_at(d: &[u8], i: usize) -> i64 {
    let b = |k: usize| i64::try_from(byte(d, i.saturating_add(k))).unwrap_or(0);
    (b(0) << 24) | (b(1) << 16) | (b(2) << 8) | b(3)
}

/// What a reply said.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Answer {
    /// Its rcode.
    pub rc: u8,
    /// Its `A` answers.
    pub n: i64,
    /// The lowest TTL of its answers.
    pub ttl: Option<i64>,
}

/// A reply's rcode, `A` answers and lowest TTL; `None` if it isn't the
/// reply to `id`, or its question can't be read.
pub fn parse(d: &[u8], id: u16) -> Option<Answer> {
    if d.len() < 12 || u16_at(d, 0) != usize::from(id) || byte(d, 2) & 0x80 == 0 {
        return None;
    }
    let mut out = Answer {
        rc: u8::try_from(byte(d, 3) & 15).unwrap_or(0),
        n: 0,
        ttl: None,
    };
    let mut i = resolv::answer_offset(d)?;
    // as many answers as are whole
    for _ in 0..u16_at(d, 6) {
        let Some(at) =
            resolv::walk_name(d, i, |_| {}).filter(|at| at.saturating_add(10) <= d.len())
        else {
            break;
        };
        let len = u16_at(d, at.saturating_add(8));
        i = at.saturating_add(10).saturating_add(len);
        if i > d.len() {
            break;
        }
        if u16_at(d, at) == 1 {
            if len != 4 {
                continue;
            }
            out.n = out.n.saturating_add(1);
        }
        let ttl = u32_at(d, at.saturating_add(4));
        out.ttl = Some(out.ttl.map_or(ttl, |t| t.min(ttl)));
    }
    Some(out)
}

#[cfg(test)]
#[allow(
    clippy::panic_in_result_fn,
    clippy::let_underscore_must_use,
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    clippy::unwrap_used,
    reason = "tests"
)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn reply(id: u16, answers: &[(u16, u32, &[u8])]) -> Vec<u8> {
        let mut d = packet(id, "www.example.com");
        d[2] |= 0x80;
        d[7] = u8::try_from(answers.len()).unwrap();
        for (ty, ttl, data) in answers {
            d.extend_from_slice(&[0xc0, 12]);
            d.extend_from_slice(&ty.to_be_bytes());
            d.extend_from_slice(&[0, 1]);
            d.extend_from_slice(&ttl.to_be_bytes());
            d.extend_from_slice(&u16::try_from(data.len()).unwrap().to_be_bytes());
            d.extend_from_slice(data);
        }
        d
    }

    #[test]
    fn reply_questions_must_be_whole_and_no_longer_than_255_bytes() {
        let mut d = packet(7, "a.".repeat(127).trim_end_matches('.'));
        d[2] |= 0x80;
        assert!(parse(&d, 7).is_some());
        for missing in 1..=4 {
            assert_eq!(parse(&d[..d.len() - missing], 7), None);
        }
        drop(d.splice(12..12, [1, b'b']));
        assert_eq!(parse(&d, 7), None);
    }

    #[test]
    fn a_name_ends_once() {
        let root = [0, 0, 1, 0, 1];
        assert_eq!(packet(7, "a.bc.")[12..], packet(7, "a.bc")[12..]);
        assert_eq!(
            packet(7, "a.bc.")[12..],
            [b"\x01a\x02bc", &root[..]].concat()
        );
        assert_eq!(packet(7, ".")[12..], root);
    }

    #[test]
    fn incomplete_address_does_not_count_or_lower_the_ttl() {
        let d = reply(7, &[(1, 60, &[1, 2, 3, 4]), (1, 5, &[5, 6, 7, 8])]);
        assert_eq!(
            parse(&d, 7),
            Some(Answer {
                rc: 0,
                n: 2,
                ttl: Some(5)
            })
        );
        for missing in 1..=4 {
            assert_eq!(
                parse(&d[..d.len() - missing], 7),
                Some(Answer {
                    rc: 0,
                    n: 1,
                    ttl: Some(60)
                })
            );
        }
    }

    #[test]
    fn a_short_address_between_two_good_records_is_ignored() {
        let d = reply(
            7,
            &[
                (1, 60, &[1, 2, 3, 4]),
                (1, 5, &[5, 6, 7]),
                (1, 30, &[8, 9, 10, 11]),
            ],
        );
        assert_eq!(
            parse(&d, 7),
            Some(Answer {
                rc: 0,
                n: 2,
                ttl: Some(30)
            })
        );
    }

    #[test]
    fn questions_and_answers() {
        let q = packet(0x1234, "a.bc");
        assert_eq!(
            q,
            [
                0x12, 0x34, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0, 1, b'a', 2, b'b', b'c', 0, 0, 1, 0, 1
            ]
        );
        let d = reply(
            7,
            &[
                (5, 300, b"\x03www\xc0\x10"),
                (1, 60, &[1, 2, 3, 4]),
                (1, 4_000_000_000, &[5, 6, 7, 8]),
            ],
        );
        assert_eq!(
            parse(&d, 7),
            Some(Answer {
                rc: 0,
                n: 2,
                ttl: Some(60)
            })
        );
        assert_eq!(parse(&d, 8), None);
        assert_eq!(parse(&q, 0x1234), None);
        // its question cut short
        assert_eq!(parse(&d[..14], 7), None);
        // a truncated answer: as many as are whole
        assert_eq!(
            parse(&d[..d.len() - 5], 7),
            Some(Answer {
                rc: 0,
                n: 1,
                ttl: Some(60)
            })
        );
    }

    proptest! {
        #[test]
        fn any_reply_never_panics(d in prop::collection::vec(any::<u8>(), 0..300), id in any::<u16>()) {
            let _ = parse(&d, id);
        }
    }
}
