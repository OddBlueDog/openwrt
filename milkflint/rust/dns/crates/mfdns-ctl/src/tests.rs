//! Every message there and back, and every way bytes fail to be one.

use std::string::{String, ToString};
use std::vec;
use std::vec::Vec;

use proptest::prelude::*;

use crate::{
    APP_DOMAINS_MAX, Action, AppDomain, BlockedWith, CLIENTS_MAX, Cause, Client, Config, CtlError,
    Dropped, Explained, FiveMinutes, Flag, Hour, Listener, MAX_FRAME, Mode, Outcome,
    PROFILE_LISTS_MAX, PROFILES_MAX, Policies, Profile, Refusal, Request, Response, Restrict, Row,
    SUBNETS_MAX, Status, Subnet, TopEntry, TopList, Verdict, Whom, body, frame_len,
};

fn any_flag() -> impl Strategy<Value = Flag> {
    prop_oneof![Just(Flag::On), Just(Flag::Off)]
}

fn any_bytes(longest: usize) -> impl Strategy<Value = Vec<u8>> {
    proptest::collection::vec(any::<u8>(), 0..=longest)
}

fn any_request() -> impl Strategy<Value = Request> {
    let top = prop_oneof![
        Just(TopList::BlockedNames),
        Just(TopList::AllowedNames),
        Just(TopList::Devices)
    ];
    prop_oneof![
        Just(Request::Ping),
        any::<u64>().prop_map(|checksum| Request::Load { checksum }),
        Just(Request::Reload),
        Just(Request::ReloadPolicies),
        any::<u32>().prop_map(|seconds| Request::Pause { seconds }),
        Just(Request::Hours),
        Just(Request::FiveMinutes),
        top.prop_map(Request::Top),
        any::<u32>().prop_map(|skip| Request::Recent { skip }),
        Just(Request::Clear),
        (any_bytes(300), any::<u16>(), any_whom())
            .prop_map(|(name, kind, whom)| Request::Explain { name, kind, whom }),
    ]
}

fn any_whom() -> impl Strategy<Value = Whom> {
    prop_oneof![
        Just(Whom::Everyone),
        any::<u32>().prop_map(Whom::Profile),
        any::<[u8; 16]>().prop_map(Whom::Address),
    ]
}

fn any_hour() -> impl Strategy<Value = Hour> {
    (
        any::<u64>(),
        any::<[u32; 4]>(),
        any::<[u32; 12]>(),
        proptest::collection::vec((0_u8..64, any::<u32>()), 0..5),
    )
        .prop_map(
            |(number, [asked, blocked, forwarded, failed], took, by_list)| Hour {
                number,
                asked,
                blocked,
                forwarded,
                failed,
                took,
                by_list,
            },
        )
}

fn any_row() -> impl Strategy<Value = Row> {
    let outcome = prop_oneof![
        Just(Outcome::Special),
        Just(Outcome::Blocked),
        Just(Outcome::Observed),
        Just(Outcome::Allowed),
        Just(Outcome::Forwarded),
        Just(Outcome::Paused),
        Just(Outcome::Failed),
        Just(Outcome::Rewritten),
        Just(Outcome::App),
    ];
    (
        any::<u32>(),
        any::<[u8; 16]>(),
        any_bytes(260),
        any::<u16>(),
        outcome,
        any::<u64>(),
        any::<u32>(),
        any::<u32>(),
    )
        .prop_map(
            |(at_secs, device, name, kind, outcome, lists, took_micros, profile)| Row {
                at_secs,
                device,
                name,
                kind,
                outcome,
                lists,
                took_micros,
                profile,
            },
        )
}

fn any_explained() -> impl Strategy<Value = Explained> {
    let verdict = prop_oneof![
        Just(Verdict::Special),
        Just(Verdict::Blocked),
        Just(Verdict::Observed),
        Just(Verdict::Allowed),
        Just(Verdict::Unlisted),
        Just(Verdict::Paused),
        Just(Verdict::Rewritten),
    ];
    let cause = prop_oneof![
        Just(Cause::None),
        Just(Cause::OwnRule),
        Just(Cause::Lists),
        Just(Cause::App)
    ];
    let action = prop_oneof![
        Just(Action::Answer),
        Just(Action::Forward),
        Just(Action::ForwardAndScreen)
    ];
    (
        verdict,
        cause,
        proptest::collection::vec(any_bytes(40), 0..4),
        any::<u8>(),
        action,
        any_bytes(40),
        any::<u64>(),
    )
        .prop_map(
            |(verdict, cause, lists, labels, action, instead, apps)| Explained {
                verdict,
                cause,
                lists,
                labels,
                action,
                instead,
                apps,
            },
        )
}

fn any_response() -> impl Strategy<Value = Response> {
    let dropped =
        any::<[u64; 5]>().prop_map(|[unreadable, over_a_cap, stray_answers, tcp_cut, unsent]| {
            Dropped {
                unreadable,
                over_a_cap,
                stray_answers,
                tcp_cut,
                unsent,
            }
        });
    let status = (
        any::<[u64; 3]>(),
        proptest::option::of(any::<u64>()),
        any::<[u32; 2]>(),
        any::<u8>(),
        any::<u16>(),
        (proptest::option::of(any::<u64>()), dropped),
    )
        .prop_map(
            |(
                [uptime_secs, asked, blocked],
                index,
                [entries, paused_secs],
                lists,
                in_flight,
                (quarantined, dropped),
            )| {
                Status {
                    uptime_secs,
                    index,
                    entries,
                    lists,
                    asked,
                    blocked,
                    paused_secs,
                    in_flight,
                    quarantined,
                    dropped,
                }
            },
        );
    let refusal = prop_oneof![
        Just(Refusal::NoIndex),
        Just(Refusal::NotAnIndex),
        Just(Refusal::WrongIndex),
        Just(Refusal::Quarantined),
        Just(Refusal::BadConfig),
        Just(Refusal::BadName),
    ];
    let entry =
        (any_bytes(70), any::<[u32; 3]>()).prop_map(|(key, [count, over, extra])| TopEntry {
            key,
            count,
            over,
            extra,
        });
    prop_oneof![
        status.prop_map(Response::Status),
        Just(Response::Done),
        refusal.prop_map(Response::Refused),
        (any::<u64>(), proptest::collection::vec(any_hour(), 0..4))
            .prop_map(|(now_secs, hours)| Response::Hours { now_secs, hours }),
        (
            any::<u64>(),
            any::<u32>(),
            any::<u64>(),
            proptest::collection::vec(any::<[u32; 2]>(), 0..6),
        )
            .prop_map(|(now_secs, secs, first, counts)| Response::FiveMinutes {
                now_secs,
                secs,
                first,
                counts: counts
                    .into_iter()
                    .map(|[asked, blocked]| FiveMinutes { asked, blocked })
                    .collect(),
            }),
        proptest::collection::vec(entry, 0..6).prop_map(Response::Top),
        (proptest::collection::vec(any_row(), 0..5), any_flag())
            .prop_map(|(rows, more)| Response::Recent { rows, more }),
        any_explained().prop_map(Response::Explained),
    ]
}

fn any_config() -> impl Strategy<Value = Config> {
    (
        prop_oneof![Just(Mode::Block), Just(Mode::Observe)],
        prop_oneof![Just(BlockedWith::NullAddress), Just(BlockedWith::NxDomain)],
        any::<u32>(),
        proptest::collection::vec(any_flag(), 5),
        proptest::collection::vec(any_bytes(30), 0..4),
        proptest::collection::vec(any::<(u16, u16)>(), 0..17),
    )
        .prop_map(
            |(mode, blocked_with, ttl, flags, protected, listeners)| Config {
                mode,
                blocked_with,
                ttl,
                keep_browsers: flags[0],
                private_relay_off: flags[1],
                hourly: flags[2],
                names: flags[3],
                recent: flags[4],
                protected,
                listeners: listeners
                    .into_iter()
                    .map(|(port, upstream)| Listener { port, upstream })
                    .collect(),
            },
        )
}

/// What follows the length of `frame`, after checking that the length in
/// front is the frame's own.
fn opened(frame: &[u8]) -> &[u8] {
    let after = body(frame).unwrap();
    assert_eq!(frame_len(frame[..4].try_into().unwrap()), Ok(after.len()));
    after
}

#[test]
fn frames_octet_by_octet() {
    assert_eq!(Request::Ping.encode(), [2, 0, 0, 0, 5, 1]);
    assert_eq!(
        Request::Load {
            checksum: 0x0102_0304_0506_0708
        }
        .encode(),
        [10, 0, 0, 0, 5, 2, 8, 7, 6, 5, 4, 3, 2, 1]
    );
    assert_eq!(
        Request::Pause { seconds: 600 }.encode(),
        [6, 0, 0, 0, 5, 4, 0x58, 2, 0, 0]
    );
    assert_eq!(
        Request::Top(TopList::Devices).encode(),
        [3, 0, 0, 0, 5, 6, 2]
    );
    assert_eq!(
        Request::Explain {
            name: b"a.b".to_vec(),
            kind: 28,
            whom: Whom::Profile(5),
        }
        .encode(),
        [
            14, 0, 0, 0, 5, 9, 3, 0, b'a', b'.', b'b', 28, 0, 1, 5, 0, 0, 0
        ]
    );
    assert_eq!(Response::Done.encode(), [2, 0, 0, 0, 5, 130]);
    assert_eq!(
        Response::Refused(Refusal::Quarantined).encode(),
        [3, 0, 0, 0, 5, 131, 3]
    );
    assert_eq!(Request::FiveMinutes.encode(), [2, 0, 0, 0, 5, 10]);
    let counted = |asked, blocked| FiveMinutes { asked, blocked };
    assert_eq!(
        Response::FiveMinutes {
            now_secs: 650,
            secs: 300,
            first: 0,
            counts: std::vec![counted(2, 1), counted(1, 0), counted(0, 0)],
        }
        .encode(),
        [
            48, 0, 0, 0, 5, 136, 0x8A, 2, 0, 0, 0, 0, 0, 0, 0x2C, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
            3, 0, 2, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0
        ]
    );
}

#[test]
fn a_frame_has_a_length_within_bounds() {
    assert_eq!(frame_len([2, 0, 0, 0]), Ok(2));
    assert_eq!(
        frame_len(u32::try_from(MAX_FRAME).unwrap().to_le_bytes()),
        Ok(MAX_FRAME)
    );
    for length in [0_u32, 1, u32::try_from(MAX_FRAME).unwrap() + 1, u32::MAX] {
        assert_eq!(
            frame_len(length.to_le_bytes()),
            Err(CtlError::Length(length))
        );
    }
    let frame = Request::Reload.encode();
    assert_eq!(body(&frame), Ok(&[5_u8, 3][..]));
    assert_eq!(body(&frame[..5]), Err(CtlError::Truncated));
    assert_eq!(body(&frame[..3]), Err(CtlError::Truncated));
    assert_eq!(body(&[]), Err(CtlError::Truncated));
    assert_eq!(
        body(&[frame.as_slice(), &[0]].concat()),
        Err(CtlError::Trailing)
    );
    assert_eq!(body(&[1, 0, 0, 0, 1]), Err(CtlError::Length(1)));
}

#[test]
fn what_is_not_a_message() {
    // another version, and kinds that are another direction's or nobody's
    assert_eq!(Request::decode(&[1, 1]), Err(CtlError::Version(1)));
    // the version before this one, as a front not yet replaced speaks it
    assert_eq!(Request::decode(&[4, 1]), Err(CtlError::Version(4)));
    assert_eq!(Response::decode(&[4, 130]), Err(CtlError::Version(4)));
    assert_eq!(Response::decode(&[0, 130]), Err(CtlError::Version(0)));
    assert_eq!(Request::decode(&[5, 130]), Err(CtlError::Kind(130)));
    assert_eq!(Response::decode(&[5, 1]), Err(CtlError::Kind(1)));
    assert_eq!(Request::decode(&[5, 0]), Err(CtlError::Kind(0)));
    assert_eq!(Request::decode(&[5, 64]), Err(CtlError::Kind(64)));
    assert_eq!(Config::decode(&[5, 1]), Err(CtlError::Kind(1)));
    assert_eq!(Request::decode(&[]), Err(CtlError::Truncated));
    assert_eq!(Request::decode(&[5]), Err(CtlError::Truncated));
    // an octet too many, and values that mean nothing
    assert_eq!(Request::decode(&[5, 1, 0]), Err(CtlError::Trailing));
    assert_eq!(Request::decode(&[5, 6, 3]), Err(CtlError::Value));
    assert_eq!(Response::decode(&[5, 131, 7]), Err(CtlError::Value));
    // a list that says it has more items than there are bytes
    assert_eq!(
        Response::decode(&[5, 133, 0xFF, 0xFF]),
        Err(CtlError::Truncated)
    );
    // "no index" with a checksum all the same, and a flag that is neither
    let none = Status {
        uptime_secs: 1,
        index: None,
        entries: 0,
        lists: 0,
        asked: 0,
        blocked: 0,
        paused_secs: 0,
        in_flight: 0,
        quarantined: None,
        dropped: Dropped::default(),
    };
    let status = Response::Status(none).encode();
    // the index's flag, then the quarantined index's
    for flag in [4 + 2 + 8, 4 + 2 + 8 + 9 + 4 + 1 + 8 + 8 + 4 + 2] {
        let mut checksum = status.clone();
        checksum[flag + 1] = 9;
        assert_eq!(Response::decode(&checksum[4..]), Err(CtlError::Value));
        let mut neither = status.clone();
        neither[flag] = 2;
        assert_eq!(Response::decode(&neither[4..]), Err(CtlError::Value));
        let mut some = status.clone();
        some[flag] = 1;
        assert!(Response::decode(&some[4..]).is_ok());
    }
    assert_eq!(Response::decode(&status[4..]), Ok(Response::Status(none)));
}

#[test]
fn errors_say_what_is_wrong() {
    let all = [
        CtlError::Truncated,
        CtlError::Trailing,
        CtlError::Length(7),
        CtlError::Version(9),
        CtlError::Kind(200),
        CtlError::Value,
    ];
    let said: std::collections::BTreeSet<String> = all.iter().map(ToString::to_string).collect();
    assert_eq!(said.len(), all.len(), "each its own sentence");
    assert!(said.contains("protocol version 9, not 5"));
    assert!(said.contains("a frame of 7 bytes"));
    assert!(said.contains("message kind 200 is not read here"));
}

proptest! {
    #[test]
    fn a_request_reads_back(request in any_request()) {
        let frame = request.encode();
        prop_assert_eq!(Request::decode(opened(&frame)), Ok(request));
        // and is no response and no settings
        prop_assert!(Response::decode(opened(&frame)).is_err());
        prop_assert!(Config::decode(opened(&frame)).is_err());
    }

    #[test]
    fn a_response_reads_back(response in any_response()) {
        let frame = response.encode();
        prop_assert_eq!(Response::decode(opened(&frame)), Ok(response));
        prop_assert!(Request::decode(opened(&frame)).is_err());
    }

    #[test]
    fn settings_read_back(config in any_config()) {
        let frame = config.encode();
        prop_assert_eq!(Config::decode(opened(&frame)), Ok(config));
        prop_assert!(Request::decode(opened(&frame)).is_err());
    }

    /// Cut anywhere, or with an octet more, a message is refused.
    #[test]
    fn a_message_cut_short_or_run_long_is_refused(
        frame in prop_oneof![
            any_request().prop_map(|request| request.encode()),
            any_response().prop_map(|response| response.encode()),
            any_config().prop_map(|config| config.encode()),
        ],
        extra in any::<u8>(),
    ) {
        let after = opened(&frame);
        let decodes = |bytes: &[u8]| {
            Request::decode(bytes).is_ok() || Response::decode(bytes).is_ok() || Config::decode(bytes).is_ok()
        };
        prop_assert!(decodes(after));
        for cut in 0..after.len() {
            prop_assert!(!decodes(&after[..cut]), "cut to {} of {}", cut, after.len());
        }
        prop_assert!(!decodes(&[after, &[extra]].concat()));
    }

    /// Whatever the bytes, decoding returns; and what decodes encodes
    /// back to the same bytes, so a message has one form.
    #[test]
    fn any_bytes_are_a_message_or_an_error(bytes in proptest::collection::vec(any::<u8>(), 0..120)) {
        if let Ok(request) = Request::decode(&bytes) {
            let again = request.encode();
            prop_assert_eq!(opened(&again), bytes.as_slice());
        }
        if let Ok(response) = Response::decode(&bytes) {
            let again = response.encode();
            prop_assert_eq!(opened(&again), bytes.as_slice());
        }
        if let Ok(config) = Config::decode(&bytes) {
            let again = config.encode();
            prop_assert_eq!(opened(&again), bytes.as_slice());
        }
    }
}

fn any_policies() -> impl Strategy<Value = Policies> {
    let restrict = prop_oneof![
        Just(Restrict::Off),
        Just(Restrict::Moderate),
        Just(Restrict::Strict)
    ];
    let flag = prop_oneof![Just(Flag::Off), Just(Flag::On)];
    let profile = (
        any::<u32>(),
        flag.clone(),
        any::<u64>(),
        flag.clone(),
        flag,
        restrict,
        any::<[u64; 4]>(),
    )
        .prop_map(
            |(
                tag,
                own_filtering,
                skip,
                blocking,
                safe_search,
                youtube,
                [apps, allowed, soon, soon_at],
            )| Profile {
                tag,
                own_filtering,
                skip,
                blocking,
                safe_search,
                youtube,
                apps,
                allowed,
                soon,
                soon_at,
            },
        );
    (
        proptest::collection::vec(any_bytes(20), 0..4),
        proptest::collection::vec(profile, 1..4),
        proptest::collection::vec(any::<([u8; 16], u8)>(), 0..4),
        proptest::collection::vec(
            (any::<[u8; 16]>(), 0_u8..=128, any::<u32>(), any::<u8>()),
            0..4,
        ),
        proptest::collection::vec((any_bytes(20), any::<u64>()), 0..4),
    )
        .prop_map(|(lists, profiles, clients, subnets, apps)| {
            let count = u8::try_from(profiles.len()).unwrap();
            Policies {
                lists,
                clients: clients
                    .into_iter()
                    .map(|(address, place)| Client {
                        address,
                        profile: place.checked_rem(count).unwrap(),
                    })
                    .collect(),
                subnets: subnets
                    .into_iter()
                    .map(|(address, bits, interface, place)| Subnet {
                        address,
                        bits,
                        interface,
                        profile: place.checked_rem(count).unwrap(),
                    })
                    .collect(),
                profiles,
                apps: apps
                    .into_iter()
                    .map(|(domain, apps)| AppDomain { domain, apps })
                    .collect(),
            }
        })
}

/// What the front would make of `policies` written out.
fn read(policies: &Policies) -> Result<Policies, CtlError> {
    Policies::decode(opened(&policies.encode()))
}

#[test]
fn policies_past_their_bounds_are_refused() {
    let profile = Profile {
        tag: 0,
        own_filtering: Flag::On,
        skip: 0,
        blocking: Flag::On,
        safe_search: Flag::Off,
        youtube: Restrict::Off,
        apps: 0,
        allowed: 0,
        soon: 0,
        soon_at: 0,
    };
    let client = Client {
        address: [1; 16],
        profile: 0,
    };
    let subnet = Subnet {
        address: [1; 16],
        bits: 128,
        interface: 0,
        profile: 0,
    };
    let app = AppDomain {
        domain: b"a.example".to_vec(),
        apps: 1,
    };
    let full = Policies {
        lists: std::vec![b"a".to_vec(); PROFILE_LISTS_MAX],
        profiles: std::vec![profile; PROFILES_MAX],
        clients: std::vec![client; CLIENTS_MAX],
        subnets: std::vec![subnet; SUBNETS_MAX],
        apps: std::vec![app.clone(); APP_DOMAINS_MAX],
    };
    assert_eq!(read(&full).as_ref(), Ok(&full));
    let mut cases = std::vec![full; 5];
    cases[0].lists.push(b"a".to_vec());
    cases[1].profiles.push(profile);
    cases[2].clients.push(client);
    cases[3].subnets.push(subnet);
    cases[4].apps.push(app);
    for over in &cases {
        assert_eq!(read(over), Err(CtlError::Value));
    }
    // a binding to a profile there is not, and a prefix longer than an
    // address
    let one = Policies {
        profiles: std::vec![profile],
        ..Policies::default()
    };
    let unknown = Policies {
        clients: std::vec![Client {
            profile: 1,
            ..client
        }],
        ..one.clone()
    };
    assert_eq!(read(&unknown), Err(CtlError::Value));
    let elsewhere = Policies {
        subnets: std::vec![Subnet {
            profile: 1,
            ..subnet
        }],
        ..one.clone()
    };
    assert_eq!(read(&elsewhere), Err(CtlError::Value));
    let long = Policies {
        subnets: std::vec![Subnet {
            bits: 129,
            ..subnet
        }],
        ..one
    };
    assert_eq!(read(&long), Err(CtlError::Value));
}

proptest! {
    #[test]
    fn policies_read_back(policies in any_policies()) {
        let frame = policies.encode();
        prop_assert_eq!(Policies::decode(opened(&frame)), Ok(policies));
        // and are no request, response or settings
        prop_assert!(Request::decode(opened(&frame)).is_err());
        prop_assert!(Response::decode(opened(&frame)).is_err());
        prop_assert!(Config::decode(opened(&frame)).is_err());
    }
}
