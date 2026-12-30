//! Keep the framing valid while mutating binary labels. Both a lookup
//! and a CNAME must match the original label boundaries, even when the
//! text of a label looks like more labels or part of a personal rule.
#![no_main]

#[expect(dead_code, reason = "shared DNS test fixtures")]
#[path = "../../crates/mfdns-front/src/tests/support.rs"]
mod support;

use std::fmt::Write;
use std::sync::LazyLock;

use libfuzzer_sys::fuzz_target;
use mfdns_front::Peer;
use mfdns_policy::{Action, KEY_TEXT_MAX, Policy, Profile, Screen, Switch, Verdict, key_text};
use mfdns_wire::{MAX_NAME, Name, Query, REPLY_MAX, Response};
use support::{A, World, wire_name};

static WORLD: LazyLock<World> = LazyLock::new(World::new);
static POLICY: LazyLock<Policy<'static>> = LazyLock::new(|| {
    let mut policy = WORLD.policy();
    policy.settings.keep_browsers = Switch::Off;
    policy
});

/// Independently check the bounded, single-line spelling used in both
/// recent lookups and the most frequently requested names.
fn check_text(name: &Name) {
    let mut text = String::new();
    for label in name.labels() {
        if !text.is_empty() {
            text.push('.');
        }
        for &byte in label {
            match byte {
                b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' => {
                    text.push(char::from(byte).to_ascii_lowercase());
                }
                _ => write!(text, "\\{byte:03}").unwrap(),
            }
        }
    }
    let mut buf = [0xFF; KEY_TEXT_MAX];
    let expected = (1..=KEY_TEXT_MAX)
        .contains(&text.len())
        .then_some(text.as_bytes());
    assert_eq!(key_text(name, &mut buf), expected);
}

fn check_packet(packet: &[u8]) {
    let query = Query::parse(packet).expect("constructed a valid query");
    let name = query.name();
    check_text(name);
    // Match World::new by labels, without flattening or using the index.
    let labels: Vec<_> = name.labels().collect();
    let ends_in = |suffix: &[&[u8]]| {
        labels.len() >= suffix.len()
            && labels
                .iter()
                .rev()
                .zip(suffix.iter().rev())
                .all(|(a, b)| a.eq_ignore_ascii_case(b))
    };
    let allowed = ends_in(&[b"ok", b"tracker", b"net"]);
    let blocked = !allowed
        && (ends_in(&[b"tracker", b"net"])
            || ends_in(&[b"ads", b"example", b"com"])
            || ends_in(&[b"mine", b"example"]));
    let decision = POLICY.decide(&query, &Profile::EVERYONE);
    assert_eq!(matches!(decision.verdict, Verdict::Allowed(_)), allowed);
    assert_eq!(matches!(decision.verdict, Verdict::Blocked(_)), blocked);
    assert_eq!(
        matches!(decision.verdict, Verdict::Unlisted),
        !allowed && !blocked
    );
    if let Action::Answer(reply) = decision.action {
        let mut buffer = [0; REPLY_MAX];
        let len = reply.write(&query.asked(), &mut buffer).unwrap();
        let answer = Response::parse(&buffer[..len]).unwrap();
        assert_eq!(answer.question(), query.question());
    }

    // One CNAME from an unrelated, unlisted name to this exact wire name.
    let mut answer = vec![0, 1, 0x81, 0x80, 0, 1, 0, 1, 0, 0, 0, 0];
    answer.extend(wire_name("query.example"));
    answer.extend([0, 1, 0, 1, 0xC0, 12, 0, 5, 0, 1, 0, 0, 0, 60, 0]);
    answer.push(u8::try_from(name.as_wire().len()).unwrap());
    answer.extend_from_slice(name.as_wire());
    let response = Response::parse(&answer).unwrap();
    assert_eq!(response.aliases().next().unwrap().as_wire(), name.as_wire());
    let screened = POLICY.screen(&response, &Profile::EVERYONE, Screen::Aliases);
    assert_eq!(screened.is_some(), blocked);
    assert_eq!(
        matches!(
            POLICY.review(&response, &Profile::EVERYONE).verdict,
            Verdict::Blocked(_)
        ),
        blocked
    );
}

fuzz_target!(|data: &[u8]| {
    let Some((&mode, bytes)) = data.split_first() else {
        return;
    };
    let suffixes = [
        "tracker.net",
        "net",
        "ok.tracker.net",
        "example.com",
        "example",
        "com",
    ];
    let suffix = wire_name(suffixes[usize::from(mode) % suffixes.len()]);
    let mut packet = vec![0, 1, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0];
    let mut space = MAX_NAME - suffix.len();
    for part in bytes.chunks(63) {
        if space < 2 {
            break;
        }
        let len = part.len().min(space - 1);
        packet.push(u8::try_from(len).unwrap());
        packet.extend_from_slice(&part[..len]);
        space -= len + 1;
    }
    packet.extend(suffix);
    packet.extend(A.to_be_bytes());
    packet.extend([0, 1]);
    check_packet(&packet);
});
