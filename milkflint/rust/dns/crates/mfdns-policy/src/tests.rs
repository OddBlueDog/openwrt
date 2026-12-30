//! Decision tables for the order of precedence, what a blocked name gets
//! back and the special names, a row a case, and the rules against a model
//! that reads them as they are written.

use core::time::Duration;
use std::borrow::ToOwned;
use std::format;
use std::string::String;
use std::vec::Vec;

use mfdns_build::{Builder, Dialect, Limits, ListSpec, Role, TopLevel};
use mfdns_index::{Domain, Exact, Index, Kind, ListSet, Record, Scope, SipKey};
use mfdns_wire::{
    Answer, Authority, ExtendedError, Name, Query, QueryError, Rcode, RecordType, Reply, Response,
    Ttl,
};
use proptest::prelude::*;

use crate::{
    APPROACH, Action, AppDomain, Apps, BlockedWith, Cause, Client, Decision, Filtering,
    HEALTH_NAME, Match, Mode, Policy, Profile, Profiles, Restrict, Rewrite, Screen, Settings,
    Special, Subnet, Switch, TEST_NAME, Through, Verdict, refusal_for,
};

const A: u16 = 1;
const NS: u16 = 2;
const CNAME: u16 = 5;
const MX: u16 = 15;
const TXT: u16 = 16;
const AAAA: u16 = 28;
const SVCB: u16 = 64;
const HTTPS: u16 = 65;
const ANY: u16 = 255;
const IN: u16 = 1;
const CHAOS: u16 = 3;

/// The settings a router starts with.
const DEFAULTS: Settings<'static> = Settings {
    mode: Mode::Block,
    filtering: Filtering::On,
    blocked_with: BlockedWith::NullAddress,
    ttl: Ttl::from_secs(10),
    keep_browsers: Switch::On,
    private_relay_off: Switch::On,
    protected: &[],
};

/// The index of `lists`, each a name, a role and its text.
fn index_of(lists: &[(&str, Role, &str)]) -> Vec<u8> {
    let dialect = Dialect {
        plain: mfdns_rules::Scope::Host,
        top_level: TopLevel::Refuse,
    };
    let specs = lists
        .iter()
        .map(|(name, role, _)| ListSpec {
            name: (*name).to_owned(),
            role: *role,
            dialect,
        })
        .collect();
    let key = SipKey::new(0x0123_4567_89AB_CDEF, 0x0F1E_2D3C_4B5A_6978);
    let mut builder = Builder::new(key, specs, &[], Limits::DEFAULT).unwrap();
    for (number, (_, _, text)) in lists.iter().enumerate() {
        let mut reader = builder.read(number).unwrap();
        reader.feed(text.as_bytes());
        let _: mfdns_build::ListReport = reader.finish();
    }
    builder.finish().unwrap().file
}

/// A table of the user's own rules.
fn own_rules(rules: &[(&str, Kind, Scope)]) -> Vec<u8> {
    let mut records: Vec<Record<'_>> = rules
        .iter()
        .map(|(name, kind, scope)| Record {
            types: mfdns_index::Types::ALL,
            domain: Domain::new(name.as_bytes()).unwrap(),
            kind: *kind,
            scope: *scope,
            lists: ListSet::EMPTY,
        })
        .collect();
    records.sort();
    records.dedup();
    let mut table = std::vec![0_u8; Exact::encoded_len(&records)];
    assert_eq!(Exact::encode(&records, &mut table), Ok(table.len()));
    table
}

fn wire_name(name: &str) -> Vec<u8> {
    let mut wire = Vec::new();
    for label in name.split('.').filter(|label| !label.is_empty()) {
        wire.push(u8::try_from(label.len()).unwrap());
        wire.extend_from_slice(label.as_bytes());
    }
    wire.push(0);
    wire
}

/// A query for `name`, as a device sends it.
fn query(name: &str, kind: u16, class: u16) -> Vec<u8> {
    let mut packet = std::vec![0x12, 0x34, 0x01, 0x00, 0, 1, 0, 0, 0, 0, 0, 0];
    packet.extend(wire_name(name));
    packet.extend([kind.to_be_bytes(), class.to_be_bytes()].concat());
    packet
}

/// The resolver's answer to a query for `name`: a CNAME record for each
/// of `aliases`, in order.
fn response(name: &str, kind: u16, class: u16, aliases: &[&str]) -> Vec<u8> {
    let answers = u8::try_from(aliases.len()).unwrap();
    let mut packet = std::vec![0x12, 0x34, 0x81, 0x80, 0, 1, 0, answers, 0, 0, 0, 0];
    packet.extend(wire_name(name));
    packet.extend([kind.to_be_bytes(), class.to_be_bytes()].concat());
    for alias in aliases {
        let target = wire_name(alias);
        packet.extend([
            0xC0,
            0x0C,
            0,
            5,
            0,
            1,
            0,
            0,
            0,
            60,
            0,
            u8::try_from(target.len()).unwrap(),
        ]);
        packet.extend(target);
    }
    packet
}

fn decide(policy: &Policy<'_>, name: &str, kind: u16, class: u16) -> Decision {
    let packet = query(name, kind, class);
    policy.decide(&Query::parse(&packet).unwrap(), &Profile::EVERYONE)
}

/// A match, as "whose/labels", with "/alias" when it came through one.
fn matched(found: Match) -> String {
    let cause = match found.cause {
        Cause::Apps(apps) => format!("apps={apps:#b}"),
        Cause::OwnRule => "own".to_owned(),
        Cause::Lists(lists) => format!("lists={:#b}", lists.bits()),
    };
    let through = match found.through {
        Through::Name => "",
        Through::Alias => "/alias",
    };
    format!("{cause}/{}{through}", found.labels)
}

/// A decision on one line: the verdict, an arrow, what is done.
fn shown(decision: Decision) -> String {
    let verdict = match decision.verdict {
        Verdict::Special(special) => format!("special {special:?}"),
        Verdict::Blocked(found) => format!("blocked {}", matched(found)),
        Verdict::Observed(found) => format!("observed {}", matched(found)),
        Verdict::Allowed(found) => format!("allowed {}", matched(found)),
        Verdict::Unlisted => "unlisted".to_owned(),
        Verdict::Paused => "paused".to_owned(),
        Verdict::Rewritten(rewrite) => format!("rewritten {rewrite:?}"),
    };
    let action = match decision.action {
        Action::Forward(Screen::Aliases) => "forward and screen".to_owned(),
        Action::Forward(Screen::Apps) => "forward and screen for apps".to_owned(),
        Action::Forward(Screen::Nothing) => "forward".to_owned(),
        Action::Rewrite(_) => "rewrite".to_owned(),
        Action::Answer(reply) => {
            let code = match reply.rcode {
                Rcode::NOERROR => "",
                Rcode::NXDOMAIN => "nxdomain ",
                other => panic!("{other:?} is never answered"),
            };
            let answer = match reply.answer {
                Answer::Empty => "empty",
                Answer::A([0, 0, 0, 0]) => "null A",
                Answer::Aaaa(address) if address == [0; 16] => "null AAAA",
                Answer::Hinfo => "hinfo",
                other => panic!("{other:?} is never answered"),
            };
            let soa = match reply.authority {
                Authority::Soa => " with soa",
                Authority::Empty => "",
            };
            format!("{code}{answer}{soa}")
        }
    };
    format!("{verdict} -> {action}")
}

/// Two blocklists and an allowlist, written to show each rule of 6.2.
fn lists() -> Vec<u8> {
    let ads = "||ads.example.com^\n\
               ||tracker.net^\n\
               @@||cdn.tracker.net^\n\
               0.0.0.0 host.example.org\n\
               ||strict.example^$important\n\
               @@||strict.example^\n\
               ||soft.example^$important\n\
               @@||soft.example^$important\n\
               ||shared.example^\n\
               @@||shared.example^\n\
               ||allowed.example^\n\
               ||own-block.example^\n\
               ||printer.lan^\n\
               ||thing.local^\n\
               ||7.2.0.192.in-addr.arpa^\n\
               ||router.example^\n\
               ||a.notlan^\n";
    let malware = "||tracker.net^\n||shared.other.example^\n@@||ads.example.com^\n";
    let mine = "partner.tracker.net\n||allowed.example^\nown-block.example\nclick.shop.example\n";
    index_of(&[
        ("ads", Role::Block, ads),
        ("malware", Role::Block, malware),
        ("mine", Role::Allow, mine),
    ])
}

fn own() -> Vec<u8> {
    own_rules(&[
        ("good.tracker.net", Kind::Allow, Scope::Subtree),
        ("ads.example.com", Kind::Allow, Scope::Host),
        ("own-block.example", Kind::Block, Scope::Subtree),
        ("exact.example", Kind::Block, Scope::Host),
        ("both.example", Kind::Allow, Scope::Subtree),
        ("both.example", Kind::Block, Scope::Subtree),
        ("deep.both.example", Kind::Block, Scope::Subtree),
        ("deep.own-block.example", Kind::Block, Scope::Subtree),
        // kinds that are a list's, not the user's: passed over
        ("unlisted.example", Kind::Exception, Scope::Subtree),
        ("unlisted.example", Kind::Important, Scope::Subtree),
        ("unlisted.example", Kind::ImportantException, Scope::Subtree),
        ("printer.lan", Kind::Block, Scope::Host),
    ])
}

/// Checks a table of names, each with the decision an A query for it
/// must get.
fn check(policy: &Policy<'_>, cases: &[(&str, &str)]) {
    for (name, expected) in cases {
        assert_eq!(shown(decide(policy, name, A, IN)), *expected, "{name}");
    }
}

#[test]
fn precedence() {
    let (index, own) = (lists(), own());
    let policy = Policy {
        settings: DEFAULTS,
        own: Exact::validate(&own, 0).unwrap(),
        index: Some(Index::validate(&index).unwrap()),
        profiles: Profiles::default(),
        apps: Apps::default(),
    };
    check(
        &policy,
        &[
            ("unlisted.example", "unlisted -> forward and screen"),
            ("example.com", "unlisted -> forward and screen"),
            // 3: the user's allow rule wins over everything, as far as it reaches
            ("ads.example.com", "allowed own/3 -> forward"),
            ("x.ads.example.com", "allowed lists=0b10/3 -> forward"),
            ("good.tracker.net", "allowed own/3 -> forward"),
            ("a.b.good.tracker.net", "allowed own/3 -> forward"),
            ("both.example", "allowed own/2 -> forward"),
            ("deep.both.example", "allowed own/2 -> forward"),
            // 4: the user's block rule, over an allowlist too
            ("own-block.example", "blocked own/2 -> null A"),
            ("x.own-block.example", "blocked own/2 -> null A"),
            // the rule nearest the top is the one named
            ("deep.own-block.example", "blocked own/2 -> null A"),
            ("exact.example", "blocked own/2 -> null A"),
            ("x.exact.example", "unlisted -> forward and screen"),
            // 5: an allowlist allows across every list
            ("allowed.example", "allowed lists=0b100/2 -> forward"),
            ("x.allowed.example", "allowed lists=0b100/2 -> forward"),
            ("partner.tracker.net", "allowed lists=0b100/3 -> forward"),
            ("x.partner.tracker.net", "blocked lists=0b11/2 -> null A"),
            // and decides for a name no list blocks: passed on, its CNAME
            // targets not screened (step 7 is for names left undecided)
            ("click.shop.example", "allowed lists=0b100/3 -> forward"),
            ("x.click.shop.example", "unlisted -> forward and screen"),
            // 6: ordinary exceptions override ordinary blocks across lists
            ("tracker.net", "blocked lists=0b11/2 -> null A"),
            ("x.tracker.net", "blocked lists=0b11/2 -> null A"),
            ("cdn.tracker.net", "allowed lists=0b1/3 -> forward"),
            ("a.cdn.tracker.net", "allowed lists=0b1/3 -> forward"),
            ("host.example.org", "blocked lists=0b1/3 -> null A"),
            ("x.host.example.org", "unlisted -> forward and screen"),
            ("shared.example", "allowed lists=0b1/2 -> forward"),
            // even an exception in a list without a block of its own
            ("y.x.ads.example.com", "allowed lists=0b10/3 -> forward"),
            // `$important` stands over the list's own exception, and an
            // `$important` exception over that
            ("strict.example", "blocked lists=0b1/2 -> null A"),
            ("soft.example", "allowed lists=0b1/2 -> forward"),
            // names are compared without regard to case
            ("X.Tracker.NET", "blocked lists=0b11/2 -> null A"),
            ("ADS.Example.Com", "allowed own/3 -> forward"),
        ],
    );
}

#[test]
fn wire_label_contents_cannot_create_or_erase_a_matching_suffix() {
    let index = lists();
    let policy = Policy {
        settings: DEFAULTS,
        own: Exact::EMPTY,
        index: Some(Index::validate(&index).unwrap()),
        profiles: Profiles::default(),
        apps: Apps::default(),
    };
    let examine = |wire: &[u8]| {
        let (name, _) = Name::read(wire, 0).unwrap();
        shown(policy.examine(&name, RecordType::A, &Profile::EVERYONE))
    };
    // odd octets in a label under a blocked name: blocked all the same
    assert_eq!(
        examine(b"\x04we!\x00\x07tracker\x03net\x00"),
        "blocked lists=0b11/2 -> null A"
    );
    // The same dotted text with different wire boundaries is a different name.
    assert_eq!(
        examine(b"\x03ads\x07example\x03com\x00"),
        "allowed lists=0b10/3 -> forward"
    );
    for wire in [
        b"\x0bads.example\x03com\x00".as_slice(),
        b"\x0btracker.net\x00",
        b"\x0dresolver.arpa\x00",
    ] {
        assert_eq!(examine(wire), "unlisted -> forward and screen");
    }
    // Only an actual cdn label gets the exception. An odd descendant
    // still belongs to tracker.net even when its label ends in a dot.
    for wire in [
        b"\x05x.cdn\x07tracker\x03net\x00".as_slice(),
        b"\x04cdn.\x07tracker\x03net\x00",
        b"\x01.\x07tracker\x03net\x00",
    ] {
        assert_eq!(examine(wire), "blocked lists=0b11/2 -> null A");
    }
    assert_eq!(
        examine(b"\x01.\x03cdn\x07tracker\x03net\x00"),
        "allowed lists=0b1/3 -> forward"
    );
    assert_eq!(examine(b"\x00"), "unlisted -> forward and screen");
    assert_eq!(
        examine(b"\x08tracker.\x03net\x00"),
        "unlisted -> forward and screen"
    );
}

#[test]
fn special_names_and_protocol_rules() {
    let index = index_of(&[(
        "hostile",
        Role::Block,
        "||use-application-dns.net^\n||mask.icloud.com^\n||example.com^\n",
    )]);
    let policy = Policy {
        settings: DEFAULTS,
        own: Exact::EMPTY,
        index: Some(Index::validate(&index).unwrap()),
        profiles: Profiles::default(),
        apps: Apps::default(),
    };
    let cases = [
        // discovery of designated resolvers: nothing under it leaves the router
        (
            "_dns.resolver.arpa",
            SVCB,
            "special Discovery -> empty with soa",
        ),
        ("resolver.arpa", A, "special Discovery -> empty with soa"),
        (
            "a.b.Resolver.ARPA",
            TXT,
            "special Discovery -> empty with soa",
        ),
        ("notresolver.arpa", A, "unlisted -> forward and screen"),
        ("resolver.arpa.example", A, "unlisted -> forward and screen"),
        // the browsers' canary: A and AAAA of the name itself
        (
            "use-application-dns.net",
            A,
            "special BrowserCanary -> nxdomain empty with soa",
        ),
        (
            "Use-Application-DNS.net",
            AAAA,
            "special BrowserCanary -> nxdomain empty with soa",
        ),
        (
            "use-application-dns.net",
            TXT,
            "blocked lists=0b1/2 -> empty with soa",
        ),
        (
            "www.use-application-dns.net",
            A,
            "blocked lists=0b1/2 -> null A",
        ),
        // iCloud Private Relay: its two names, whatever the type
        (
            "mask.icloud.com",
            A,
            "special PrivateRelay -> nxdomain empty with soa",
        ),
        (
            "mask-h2.icloud.com",
            HTTPS,
            "special PrivateRelay -> nxdomain empty with soa",
        ),
        (
            "Mask.iCloud.com",
            AAAA,
            "special PrivateRelay -> nxdomain empty with soa",
        ),
        ("x.mask.icloud.com", A, "blocked lists=0b1/3 -> null A"),
        ("mask-h3.icloud.com", A, "unlisted -> forward and screen"),
        // ANY: the stand-in record, for any name at all
        ("example.com", ANY, "special Any -> hinfo"),
        ("unlisted.example", ANY, "special Any -> hinfo"),
        ("", ANY, "special Any -> hinfo"),
        // the monitor's two names
        (HEALTH_NAME, A, "special Health -> empty with soa"),
        (HEALTH_NAME, AAAA, "special Health -> empty with soa"),
        (TEST_NAME, A, "special Test -> null A"),
        (TEST_NAME, AAAA, "special Test -> null AAAA"),
        (TEST_NAME, TXT, "special Test -> empty with soa"),
        (
            "x.blocked.dnsfilter.milkflint.invalid",
            A,
            "unlisted -> forward and screen",
        ),
        // the root is asked about like any name
        ("", A, "unlisted -> forward and screen"),
    ];
    for (name, kind, expected) in cases {
        assert_eq!(
            shown(decide(&policy, name, kind, IN)),
            expected,
            "{name} {kind}"
        );
    }
}

#[test]
fn special_names_follow_their_switches_and_the_class() {
    let index = index_of(&[(
        "hostile",
        Role::Block,
        "||use-application-dns.net^\n||mask.icloud.com^\n||example.com^\n",
    )]);
    let policy = Policy {
        settings: DEFAULTS,
        own: Exact::EMPTY,
        index: Some(Index::validate(&index).unwrap()),
        profiles: Profiles::default(),
        apps: Apps::default(),
    };
    // with the two switches off, those names are names like any other
    let settings = Settings {
        keep_browsers: Switch::Off,
        private_relay_off: Switch::Off,
        ..DEFAULTS
    };
    let plain = Policy { settings, ..policy };
    assert_eq!(
        shown(decide(&plain, "use-application-dns.net", A, IN)),
        "blocked lists=0b1/2 -> null A"
    );
    assert_eq!(
        shown(decide(&plain, "mask.icloud.com", A, IN)),
        "blocked lists=0b1/3 -> null A"
    );
    assert_eq!(
        shown(decide(&plain, "resolver.arpa", A, IN)),
        "special Discovery -> empty with soa"
    );

    // another class than the Internet's is the resolver's business, unseen
    for (name, kind) in [
        ("version.bind", TXT),
        ("example.com", A),
        ("resolver.arpa", A),
        ("x", ANY),
    ] {
        assert_eq!(
            shown(decide(&policy, name, kind, CHAOS)),
            "unlisted -> forward",
            "{name}"
        );
    }
}

#[test]
fn what_a_blocked_name_gets_back() {
    let index = index_of(&[("ads", Role::Block, "||ads.example.com^\n")]);
    let policy = Policy {
        settings: DEFAULTS,
        own: Exact::EMPTY,
        index: Some(Index::validate(&index).unwrap()),
        profiles: Profiles::default(),
        apps: Apps::default(),
    };
    let reply =
        |with: &Policy<'_>, kind: u16| match decide(with, "ads.example.com", kind, IN).action {
            Action::Answer(reply) => reply,
            Action::Forward(_) | Action::Rewrite(_) => panic!("a blocked name is answered here"),
        };
    let empty = Reply {
        rcode: Rcode::NOERROR,
        answer: Answer::Empty,
        authority: Authority::Soa,
        ttl: Ttl::from_secs(10),
        extended_error: Some(ExtendedError::BLOCKED),
    };
    // the null address, and for every other type an answer with no
    // records that a SOA makes cacheable; always with the reason
    assert_eq!(
        reply(&policy, A),
        Reply {
            answer: Answer::A([0; 4]),
            authority: Authority::Empty,
            ..empty
        }
    );
    assert_eq!(
        reply(&policy, AAAA),
        Reply {
            answer: Answer::Aaaa([0; 16]),
            authority: Authority::Empty,
            ..empty
        }
    );
    for kind in [NS, CNAME, MX, TXT, SVCB, HTTPS, 0, 0xFFFE] {
        assert_eq!(reply(&policy, kind), empty, "{kind}");
    }

    // NXDOMAIN for everything, when that is chosen
    let nxdomain = Policy {
        settings: Settings {
            blocked_with: BlockedWith::NxDomain,
            ..DEFAULTS
        },
        ..policy
    };
    for kind in [A, AAAA, TXT, HTTPS] {
        assert_eq!(
            reply(&nxdomain, kind),
            Reply {
                rcode: Rcode::NXDOMAIN,
                ..empty
            },
            "{kind}"
        );
    }

    // the time to live is the setting, on blocked and special answers alike
    for seconds in [0, 1, 3600] {
        let ttl = Ttl::from_secs(seconds);
        let timed = Policy {
            settings: Settings { ttl, ..DEFAULTS },
            ..policy
        };
        assert_eq!(reply(&timed, A).ttl, ttl);
        assert_eq!(reply(&timed, TXT).ttl, ttl);
        for name in [HEALTH_NAME, TEST_NAME, "mask.icloud.com", "resolver.arpa"] {
            let Action::Answer(special) = decide(&timed, name, A, IN).action else {
                panic!("{name} is answered here");
            };
            assert_eq!(special.ttl, ttl, "{name}");
        }
    }

    // a special name is not a block: it carries no reason, but the test name does
    let reason = |name: &str, kind: u16| match decide(&policy, name, kind, IN).action {
        Action::Answer(special) => special.extended_error,
        Action::Forward(_) | Action::Rewrite(_) => panic!("{name} is answered here"),
    };
    assert_eq!(reason(TEST_NAME, A), Some(ExtendedError::BLOCKED));
    for (name, kind) in [
        (HEALTH_NAME, A),
        ("mask.icloud.com", A),
        ("resolver.arpa", A),
        ("x.example", ANY),
    ] {
        assert_eq!(reason(name, kind), None, "{name}");
    }
}

#[test]
fn observing_and_pausing() {
    let (index, own) = (lists(), own());
    let policy = Policy {
        settings: DEFAULTS,
        own: Exact::validate(&own, 0).unwrap(),
        index: Some(Index::validate(&index).unwrap()),
        profiles: Profiles::default(),
        apps: Apps::default(),
    };
    // observing: what would be blocked is passed on and noted, the rest unchanged
    let observing = Policy {
        settings: Settings {
            mode: Mode::Observe,
            ..DEFAULTS
        },
        ..policy
    };
    check(
        &observing,
        &[
            ("tracker.net", "observed lists=0b11/2 -> forward"),
            ("own-block.example", "observed own/2 -> forward"),
            ("good.tracker.net", "allowed own/3 -> forward"),
            ("unlisted.example", "unlisted -> forward and screen"),
            (
                "mask.icloud.com",
                "special PrivateRelay -> nxdomain empty with soa",
            ),
            (TEST_NAME, "special Test -> null A"),
        ],
    );
    // paused: the rules are not asked; what is special stays so
    let paused = Policy {
        settings: Settings {
            filtering: Filtering::Paused,
            ..DEFAULTS
        },
        ..policy
    };
    check(
        &paused,
        &[
            ("tracker.net", "paused -> forward"),
            ("own-block.example", "paused -> forward"),
            ("good.tracker.net", "paused -> forward"),
            ("unlisted.example", "paused -> forward"),
            ("resolver.arpa", "special Discovery -> empty with soa"),
            (HEALTH_NAME, "special Health -> empty with soa"),
        ],
    );
    // before the first index is built: the user's rules, and nothing else
    let starting = Policy {
        index: None,
        ..policy
    };
    check(
        &starting,
        &[
            ("tracker.net", "unlisted -> forward and screen"),
            ("own-block.example", "blocked own/2 -> null A"),
            ("good.tracker.net", "allowed own/3 -> forward"),
            (TEST_NAME, "special Test -> null A"),
        ],
    );
}

#[test]
fn no_list_blocks_a_protected_name() {
    let (index, own) = (lists(), own());
    let protected = [
        Domain::new(b"lan").unwrap(),
        Domain::new(b"router.example").unwrap(),
    ];
    let policy = Policy {
        settings: Settings {
            protected: &protected,
            ..DEFAULTS
        },
        own: Exact::validate(&own, 0).unwrap(),
        index: Some(Index::validate(&index).unwrap()),
        profiles: Profiles::default(),
        apps: Apps::default(),
    };
    check(
        &policy,
        &[
            // the lists have all of these
            ("x.printer.lan", "unlisted -> forward and screen"),
            ("thing.local", "unlisted -> forward and screen"),
            ("x.thing.local", "unlisted -> forward and screen"),
            ("7.2.0.192.in-addr.arpa", "unlisted -> forward and screen"),
            ("router.example", "unlisted -> forward and screen"),
            ("www.router.example", "unlisted -> forward and screen"),
            // the user's own rule is not a list's
            ("printer.lan", "blocked own/2 -> null A"),
            // only whole labels make a name protected
            ("a.notlan", "blocked lists=0b1/2 -> null A"),
        ],
    );
    // unprotected, the same names are blocked by the list
    let open = Policy {
        settings: DEFAULTS,
        ..policy
    };
    check(
        &open,
        &[
            ("x.printer.lan", "blocked lists=0b1/2 -> null A"),
            ("router.example", "blocked lists=0b1/2 -> null A"),
            ("thing.local", "unlisted -> forward and screen"),
        ],
    );
}

fn screen(with: &Policy<'_>, kind: u16, class: u16, aliases: &[&str]) -> Option<String> {
    let packet = response("www.shop.example", kind, class, aliases);
    with.screen(
        &Response::parse(&packet).unwrap(),
        &Profile::EVERYONE,
        Screen::Aliases,
    )
    .map(shown)
}

#[test]
fn cname_targets_are_screened() {
    let (index, own) = (lists(), own());
    let policy = Policy {
        settings: DEFAULTS,
        own: Exact::validate(&own, 0).unwrap(),
        index: Some(Index::validate(&index).unwrap()),
        profiles: Profiles::default(),
        apps: Apps::default(),
    };
    let blocked = |text: &str| Some(text.to_owned());

    assert_eq!(screen(&policy, A, IN, &[]), None);
    assert_eq!(
        screen(&policy, A, IN, &["shop.cdn.example", "edge.cdn.example"]),
        None
    );
    // the answer is the one the question's type would have got
    assert_eq!(
        screen(&policy, A, IN, &["shop.cdn.example", "x.tracker.net"]),
        blocked("blocked lists=0b11/2/alias -> null A")
    );
    assert_eq!(
        screen(&policy, AAAA, IN, &["X.Tracker.Net"]),
        blocked("blocked lists=0b11/2/alias -> null AAAA")
    );
    assert_eq!(
        screen(&policy, HTTPS, IN, &["host.example.org"]),
        blocked("blocked lists=0b1/3/alias -> empty with soa")
    );
    // the first blocked target decides
    assert_eq!(
        screen(&policy, A, IN, &["own-block.example", "tracker.net"]),
        blocked("blocked own/2/alias -> null A")
    );
    // an allowed target is passed over, not a pass for the rest
    assert_eq!(
        screen(&policy, A, IN, &["good.tracker.net", "allowed.example"]),
        None
    );
    assert_eq!(
        screen(&policy, A, IN, &["good.tracker.net", "x.tracker.net"]),
        blocked("blocked lists=0b11/2/alias -> null A")
    );
    // a list's exception counts for a target as it does for a name
    assert_eq!(screen(&policy, A, IN, &["cdn.tracker.net"]), None);
    assert_eq!(
        screen(&policy, A, IN, &["shared.example", "soft.example"]),
        None
    );
    assert_eq!(screen(&policy, A, CHAOS, &["x.tracker.net"]), None);

    let observing = Policy {
        settings: Settings {
            mode: Mode::Observe,
            ..DEFAULTS
        },
        ..policy
    };
    assert_eq!(
        screen(&observing, A, IN, &["x.tracker.net"]),
        blocked("observed lists=0b11/2/alias -> forward")
    );
    let paused = Policy {
        settings: Settings {
            filtering: Filtering::Paused,
            ..DEFAULTS
        },
        ..policy
    };
    assert_eq!(screen(&paused, A, IN, &["x.tracker.net"]), None);
    let nxdomain = Policy {
        settings: Settings {
            blocked_with: BlockedWith::NxDomain,
            ..DEFAULTS
        },
        ..policy
    };
    assert_eq!(
        screen(&nxdomain, A, IN, &["x.tracker.net"]),
        blocked("blocked lists=0b11/2/alias -> nxdomain empty with soa")
    );
    let protected = [Domain::new(b"net").unwrap()];
    let guarded = Policy {
        settings: Settings {
            protected: &protected,
            ..DEFAULTS
        },
        ..policy
    };
    assert_eq!(screen(&guarded, A, IN, &["x.tracker.net"]), None);
}

#[test]
fn an_answer_reviewed_without_its_query() {
    let (index, own) = (lists(), own());
    let policy = Policy {
        settings: DEFAULTS,
        own: Exact::validate(&own, 0).unwrap(),
        index: Some(Index::validate(&index).unwrap()),
        profiles: Profiles::default(),
        apps: Apps::default(),
    };
    let review = |with: &Policy<'_>, name: &str, class: u16, aliases: &[&str]| {
        let packet = response(name, A, class, aliases);
        shown(with.review(&Response::parse(&packet).unwrap(), &Profile::EVERYONE))
    };
    // what the question would get as a query, when that settles it
    assert_eq!(
        review(&policy, "x.tracker.net", IN, &[]),
        "blocked lists=0b11/2 -> null A"
    );
    assert_eq!(
        review(&policy, "good.tracker.net", IN, &["x.tracker.net"]),
        "allowed own/3 -> forward"
    );
    assert_eq!(
        review(&policy, "mask.icloud.com", IN, &[]),
        "special PrivateRelay -> nxdomain empty with soa"
    );
    // a name in no list: its CNAME targets decide
    assert_eq!(
        review(&policy, "www.shop.example", IN, &["edge.cdn.example"]),
        "unlisted -> forward and screen"
    );
    assert_eq!(
        review(
            &policy,
            "www.shop.example",
            IN,
            &["edge.cdn.example", "x.tracker.net"]
        ),
        "blocked lists=0b11/2/alias -> null A"
    );
    // the rules are about the Internet's names
    assert_eq!(
        review(&policy, "x.tracker.net", CHAOS, &["x.tracker.net"]),
        "unlisted -> forward"
    );

    let observing = Policy {
        settings: Settings {
            mode: Mode::Observe,
            ..DEFAULTS
        },
        ..policy
    };
    assert_eq!(
        review(&observing, "x.tracker.net", IN, &[]),
        "observed lists=0b11/2 -> forward"
    );
    assert_eq!(
        review(&observing, "www.shop.example", IN, &["x.tracker.net"]),
        "observed lists=0b11/2/alias -> forward"
    );
    let paused = Policy {
        settings: Settings {
            filtering: Filtering::Paused,
            ..DEFAULTS
        },
        ..policy
    };
    assert_eq!(
        review(&paused, "x.tracker.net", IN, &["x.tracker.net"]),
        "paused -> forward"
    );
}

#[test]
fn what_is_done_with_a_packet_that_is_no_query() {
    use mfdns_wire::NameError;
    let cases = [
        (QueryError::Short, None),
        (QueryError::Response, None),
        (QueryError::Opcode(5), Some(Rcode::NOTIMP)),
        (QueryError::Questions(0), Some(Rcode::FORMERR)),
        (QueryError::Questions(2), Some(Rcode::FORMERR)),
        (QueryError::Truncated, Some(Rcode::FORMERR)),
        (QueryError::Name(NameError::Pointer), Some(Rcode::FORMERR)),
    ];
    for (error, expected) in cases {
        assert_eq!(refusal_for(error), expected, "{error}");
    }
}

/// How far a generated rule reaches.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Reach {
    Subtree,
    Descendants,
    Host,
}

/// One line of a generated blocklist.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Line {
    Block(Reach),
    Exception,
    Important,
    ImportantException,
    /// A passthrough, for the list it is in alone.
    Exclusion(Reach),
}

/// The rules of a generated case.
#[derive(Clone, Debug)]
struct World {
    /// The user's rules: a name, its reach, and whether it allows.
    own: Vec<(String, Reach, bool)>,
    blocklists: Vec<Vec<(String, Line)>>,
    allowlist: Vec<(String, Reach)>,
}

fn covers(rule: &str, reach: Reach, asked: &str) -> bool {
    (asked == rule && reach != Reach::Descendants)
        || (reach != Reach::Host && asked.ends_with(&format!(".{rule}")))
}

/// Whether an exclusion among `lines` lifts their block on `rule`, a name
/// that is `asked` or above it: one closer to `asked` does, and so does
/// one on the same name if the block is `wide`, on that name and all under
/// it, and the exclusion is only for the one or the other.
fn lifted(lines: &[(String, Line)], rule: &str, wide: bool, asked: &str) -> bool {
    lines.iter().any(|(name, line)| {
        let Line::Exclusion(reach) = *line else {
            return false;
        };
        covers(name, reach, asked)
            && (name.len() > rule.len() || (name == rule && wide && reach != Reach::Subtree))
    })
}

impl World {
    /// The number of the allowlist, which comes after the blocklists.
    fn allowlist_bit(&self) -> u64 {
        1 << self.blocklists.len()
    }

    fn index(&self) -> Vec<u8> {
        let mut texts: Vec<String> = self
            .blocklists
            .iter()
            .map(|lines| {
                let lines: Vec<String> = lines
                    .iter()
                    .map(|(name, line)| match line {
                        Line::Block(Reach::Subtree) => format!("||{name}^\n"),
                        Line::Block(Reach::Descendants) => format!("*.{name}\n"),
                        Line::Block(Reach::Host) => format!("0.0.0.0 {name}\n"),
                        Line::Exception => format!("@@||{name}^\n"),
                        Line::Important => format!("||{name}^$important\n"),
                        Line::ImportantException => format!("@@||{name}^$important\n"),
                        Line::Exclusion(Reach::Subtree) => format!("server=/{name}/#\n"),
                        Line::Exclusion(Reach::Descendants) => {
                            format!("*.{name} CNAME rpz-passthru.\n")
                        }
                        Line::Exclusion(Reach::Host) => format!("{name} CNAME rpz-passthru.\n"),
                    })
                    .collect();
                lines.concat()
            })
            .collect();
        let allowed: Vec<String> = self
            .allowlist
            .iter()
            .map(|(name, reach)| match reach {
                Reach::Subtree => format!("||{name}^\n"),
                Reach::Descendants => format!("*.{name}\n"),
                Reach::Host => format!("{name}\n"),
            })
            .collect();
        texts.push(allowed.concat());
        let lists: Vec<(&str, Role, &str)> = texts
            .iter()
            .enumerate()
            .map(|(number, text)| {
                let role = if number == self.blocklists.len() {
                    Role::Allow
                } else {
                    Role::Block
                };
                ("list", role, text.as_str())
            })
            .collect();
        index_of(&lists)
    }

    fn own_table(&self) -> Vec<u8> {
        let rules: Vec<(&str, Kind, Scope)> = self
            .own
            .iter()
            .map(|(name, reach, allows)| {
                let kind = if *allows { Kind::Allow } else { Kind::Block };
                let scope = match reach {
                    Reach::Subtree => Scope::Subtree,
                    Reach::Host => Scope::Host,
                    Reach::Descendants => Scope::Descendants,
                };
                (name.as_str(), kind, scope)
            })
            .collect();
        own_rules(&rules)
    }

    /// Section 6.2, read line by line: what an A query for `asked` comes
    /// to, and for a block by lists, every list that stands by it.
    fn by_hand(&self, asked: &str) -> (&'static str, u64) {
        if self
            .own
            .iter()
            .any(|(name, reach, allows)| *allows && covers(name, *reach, asked))
        {
            return ("allowed own", 0);
        }
        if self
            .own
            .iter()
            .any(|(name, reach, allows)| !*allows && covers(name, *reach, asked))
        {
            return ("blocked own", 0);
        }
        let mut normal_blocks = 0_u64;
        let mut normal_exceptions = 0_u64;
        let mut important_blocks = 0_u64;
        let mut important_exceptions = 0_u64;
        for (number, lines) in self.blocklists.iter().enumerate() {
            let has = |wanted: fn(Line) -> Option<Reach>| {
                lines.iter().any(|(name, line)| {
                    wanted(*line).is_some_and(|reach| covers(name, reach, asked))
                })
            };
            let block = |line| match line {
                Line::Block(reach) => Some(reach),
                Line::Important => Some(Reach::Subtree),
                Line::Exception | Line::ImportantException | Line::Exclusion(_) => None,
            };
            // what all of the list's blocks on one name come to together
            let wide = |rule: &str| {
                let mut on_it = lines.iter().filter(|(name, _)| name == rule);
                on_it
                    .clone()
                    .any(|(_, line)| block(*line) == Some(Reach::Subtree))
                    || (on_it
                        .clone()
                        .any(|(_, line)| block(*line) == Some(Reach::Host))
                        && on_it.any(|(_, line)| block(*line) == Some(Reach::Descendants)))
            };
            let blocks = lines.iter().any(|(name, line)| {
                block(*line).is_some_and(|reach| covers(name, reach, asked))
                    && !lifted(lines, name, wide(name), asked)
            });
            let excepted = has(|line| (line == Line::Exception).then_some(Reach::Subtree));
            let important = lines.iter().any(|(name, line)| {
                *line == Line::Important
                    && covers(name, Reach::Subtree, asked)
                    && !lifted(lines, name, true, asked)
            });
            let firmly_excepted =
                has(|line| (line == Line::ImportantException).then_some(Reach::Subtree));
            if blocks {
                normal_blocks |= 1 << number;
            }
            if excepted {
                normal_exceptions |= 1 << number;
            }
            if important {
                important_blocks |= 1 << number;
            }
            if firmly_excepted {
                important_exceptions |= 1 << number;
            }
        }
        let allowlisted = self
            .allowlist
            .iter()
            .any(|(name, reach)| covers(name, *reach, asked));
        if allowlisted {
            // step 5: an allowlist decides, whether or not a list blocks
            // the name
            ("allowed lists", self.allowlist_bit())
        } else if important_exceptions != 0 {
            ("allowed lists", important_exceptions)
        } else if important_blocks != 0 {
            ("blocked lists", important_blocks)
        } else if normal_exceptions != 0 {
            ("allowed lists", normal_exceptions)
        } else if normal_blocks != 0 {
            ("blocked lists", normal_blocks)
        } else {
            ("unlisted", 0)
        }
    }
}

/// Names over two letters, so that rules and lookups meet often.
fn any_name() -> impl Strategy<Value = String> {
    proptest::collection::vec("[ab]", 2..5).prop_map(|labels| labels.join("."))
}

fn any_reach() -> impl Strategy<Value = Reach> {
    prop_oneof![
        Just(Reach::Subtree),
        Just(Reach::Host),
        Just(Reach::Descendants)
    ]
}

fn any_world() -> impl Strategy<Value = World> {
    let line = prop_oneof![
        4 => any_reach().prop_map(Line::Block),
        2 => Just(Line::Exception),
        2 => Just(Line::Important),
        1 => Just(Line::ImportantException),
        3 => any_reach().prop_map(Line::Exclusion),
    ];
    let blocklist = proptest::collection::vec((any_name(), line), 0..10);
    (
        proptest::collection::vec((any_name(), any_reach(), any::<bool>()), 0..4),
        proptest::collection::vec(blocklist, 1..4),
        proptest::collection::vec((any_name(), any_reach()), 0..3),
    )
        .prop_map(|(own, blocklists, allowlist)| World {
            own,
            blocklists,
            allowlist,
        })
}

proptest! {
    /// Evaluated lazily or not, a name is blocked exactly when the order
    /// of precedence read line by line blocks it.
    #[test]
    fn the_rules_agree_with_reading_them_as_written(
        world in any_world(),
        asked in proptest::collection::vec(any_name(), 1..12),
    ) {
        let (index, own) = (world.index(), world.own_table());
        let policy = Policy {
            settings: DEFAULTS,
            own: Exact::validate(&own, 0).unwrap(),
            index: Some(Index::validate(&index).unwrap()),
            profiles: Profiles::default(),
            apps: Apps::default(),
        };
        for name in &asked {
            let decision = decide(&policy, name, A, IN);
            let (expected, lists) = world.by_hand(name);
            let found = match decision.verdict {
                Verdict::Allowed(Match { cause: Cause::OwnRule, .. }) => ("allowed own", 0),
                Verdict::Blocked(Match { cause: Cause::OwnRule, .. }) => ("blocked own", 0),
                Verdict::Allowed(Match { cause: Cause::Lists(by), .. }) => ("allowed lists", by.bits()),
                Verdict::Blocked(Match { cause: Cause::Lists(by), .. }) => {
                    // the lists named are among those that stand by the block
                    prop_assert!(by.bits() != 0 && by.bits() & !lists == 0, "{name}: {by:?}");
                    ("blocked lists", lists)
                }
                Verdict::Unlisted => ("unlisted", 0),
                other => panic!("{name}: {other:?}"),
            };
            prop_assert_eq!(found, (expected, lists), "{}", name);
            // answered here exactly when blocked; screened exactly when unlisted
            let action = match expected {
                "blocked own" | "blocked lists" => "answer",
                "unlisted" => "screen",
                _ => "forward",
            };
            let done = match decision.action {
                Action::Answer(_) => "answer",
                Action::Forward(Screen::Aliases) => "screen",
                Action::Forward(Screen::Apps) => "screen for apps",
                Action::Forward(Screen::Nothing) => "forward",
                Action::Rewrite(_) => "rewrite",
            };
            prop_assert_eq!(done, action, "{}", name);
        }
    }

    /// A CNAME target is blocked exactly when asking for it would be.
    #[test]
    fn a_target_is_screened_as_a_name_is_decided(
        world in any_world(),
        aliases in proptest::collection::vec(any_name(), 0..4),
    ) {
        let (index, own) = (world.index(), world.own_table());
        let policy = Policy {
            settings: DEFAULTS,
            own: Exact::validate(&own, 0).unwrap(),
            index: Some(Index::validate(&index).unwrap()),
            profiles: Profiles::default(),
            apps: Apps::default(),
        };
        let targets: Vec<&str> = aliases.iter().map(String::as_str).collect();
        let packet = response("asked.example", A, IN, &targets);
        let screened = policy.screen(
            &Response::parse(&packet).unwrap(),
            &Profile::EVERYONE,
            Screen::Aliases,
        );
        let first_blocked = aliases.iter().find(|alias| world.by_hand(alias).0.starts_with("blocked"));
        prop_assert_eq!(screened.is_some(), first_blocked.is_some());
        if let (Some(decision), Some(alias)) = (screened, first_blocked) {
            // the same verdict as asking for that target, marked as an alias
            let asked = decide(&policy, alias, A, IN);
            let Verdict::Blocked(direct) = asked.verdict else { panic!("{alias}: {asked:?}") };
            prop_assert_eq!(decision.verdict, Verdict::Blocked(Match { through: Through::Alias, ..direct }));
            prop_assert_eq!(decision.action, asked.action);
        }
    }
}

#[test]
fn every_wire_octet_has_an_unambiguous_single_line_spelling() {
    for byte in 0..=u8::MAX {
        let (name, _) = Name::read(&[1, byte, 1, b'X', 0], 0).unwrap();
        let mut buffer = [0; crate::KEY_TEXT_MAX];
        let text = crate::key_text(&name, &mut buffer).unwrap();
        let expected = match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-' => {
                format!("{}.x", char::from(byte).to_ascii_lowercase())
            }
            _ => format!("\\{byte:03}.x"),
        };
        assert_eq!(text, expected.as_bytes(), "{byte}");
    }
}

#[test]
fn names_in_statistics_are_escaped_and_never_truncated() {
    let text = |wire: &[u8]| {
        let (name, _) = Name::read(wire, 0).unwrap();
        let mut buffer = [0xEE_u8; crate::KEY_TEXT_MAX];
        crate::key_text(&name, &mut buffer).map(<[u8]>::to_vec)
    };
    assert_eq!(
        text(b"\x03WWW\x07Example\x03COM\x00"),
        Some(b"www.example.com".to_vec())
    );
    assert_eq!(text(b"\x03com\x00"), Some(b"com".to_vec()));
    assert_eq!(text(b"\x00"), None);
    assert_eq!(text(b"\x02a.\x03com\x00"), Some(br"a\046.com".to_vec()));
    assert_eq!(
        text(b"\x08A\n\r\x00\\\xff<@\x03COM\x00"),
        Some(br"a\010\013\000\092\255\060\064.com".to_vec())
    );
    assert_eq!(
        text(b"\x04\\046\x03com\x00"),
        Some(br"\092046.com".to_vec())
    );
    // Escaped names may exceed the bounded statistics key. No truncated
    // spelling may be mistaken for a rule or another host.
    let long = [b"\x3f".as_slice(), &[0; 63], b"\x01a\x00"].concat();
    assert_eq!(text(&long), None);
}

#[test]
fn every_special_is_told_apart() {
    let all = [
        Special::Discovery,
        Special::BrowserCanary,
        Special::PrivateRelay,
        Special::Any,
        Special::Health,
        Special::Test,
    ];
    let shown: std::collections::BTreeSet<String> =
        all.iter().map(|special| format!("{special:?}")).collect();
    assert_eq!(shown.len(), all.len());
}

/// Two synthetic subscriptions for a router test. Generate
/// one line at a time so the test does not need downloads or saved lists.
#[test]
#[ignore = "2,949,264 DNS decisions, run in release mode by the deep checks"]
fn every_name_in_two_large_blocklists() {
    let lists = [("hagezi-pro", 231_081_u32), ("hagezi-tif-medium", 260_463)];
    let specs = lists
        .map(|(name, _)| ListSpec {
            name: name.to_owned(),
            role: Role::Block,
            dialect: Dialect {
                plain: mfdns_rules::Scope::Host,
                top_level: TopLevel::Refuse,
            },
        })
        .to_vec();
    let mut builder = Builder::new(SipKey::new(13, 37), specs, &[], Limits::DEFAULT).unwrap();
    for (i, (prefix, count)) in lists.into_iter().enumerate() {
        let mut reader = builder.read(i).unwrap();
        for n in 0..count {
            reader.line(format!("||{prefix}-{n}.mftest.net^").as_bytes());
        }
        assert_eq!(reader.finish_complete().unwrap().rules, u64::from(count));
    }
    let built = builder.finish().unwrap();
    assert!(
        built.file.len() <= 3 << 20,
        "index {} bytes",
        built.file.len()
    );
    assert!(
        built.report.peak_bytes <= 7 << 20,
        "builder {} bytes",
        built.report.peak_bytes
    );
    let index = Index::validate(&built.file).unwrap();
    assert_eq!(index.header().rules, 491_544);
    let policy = Policy {
        settings: DEFAULTS,
        own: Exact::EMPTY,
        index: Some(index),
        profiles: Profiles::default(),
        apps: Apps::default(),
    };
    for (i, (prefix, count)) in lists.into_iter().enumerate() {
        for n in 0..count {
            let name = format!("{prefix}-{n}.mftest.net");
            let child = format!("child.{name}");
            let sibling = format!("other-{name}");
            for (kind, answer) in [(A, Answer::A([0; 4])), (AAAA, Answer::Aaaa([0; 16]))] {
                for queried in [&name, &child] {
                    let decision = decide(&policy, queried, kind, IN);
                    let Decision {
                        verdict:
                            Verdict::Blocked(Match {
                                cause: Cause::Lists(by),
                                ..
                            }),
                        action: Action::Answer(reply),
                    } = decision
                    else {
                        panic!("{queried} type {kind}: {decision:?}");
                    };
                    assert_eq!(by.bits(), 1_u64 << i, "{queried} type {kind}");
                    assert_eq!(reply.answer, answer, "{queried} type {kind}");
                }
                assert_eq!(
                    decide(&policy, &sibling, kind, IN),
                    Decision {
                        verdict: Verdict::Unlisted,
                        action: Action::Forward(Screen::Aliases)
                    },
                    "{sibling} type {kind}"
                );
            }
        }
    }
}

/// The same fixtures run against the packaged binary in dev/adguard/check.
/// Check both subscription orders and distinguish an explicit exception
/// from a miss, since only a miss goes on to screen CNAMEs.
#[test]
fn adguard_home_rule_compatibility() {
    let first = include_str!("../../../dev/adguard/first.txt");
    let second = include_str!("../../../dev/adguard/second.txt");
    let cases = include_str!("../../../dev/adguard/cases.txt");
    for reversed in [false, true] {
        let mut specs = [("one", Role::Block, first), ("two", Role::Block, second)];
        if reversed {
            specs.reverse();
        }
        let bytes = index_of(&specs);
        let policy = Policy {
            settings: DEFAULTS,
            own: Exact::EMPTY,
            index: Some(Index::validate(&bytes).unwrap()),
            profiles: Profiles::default(),
            apps: Apps::default(),
        };
        assert_ne!(cases, "");
        for case in cases.lines() {
            let mut words = case.split_ascii_whitespace();
            let name = words.next().unwrap();
            let kind = mfdns_rules::Types::wire_code(words.next().unwrap().as_bytes()).unwrap();
            let expected = words.next().unwrap();
            assert_eq!(words.next(), None);
            let decision = decide(&policy, name, kind, IN);
            let actual = match decision {
                Decision {
                    verdict: Verdict::Blocked(_),
                    action: Action::Answer(_),
                } => "blocked",
                Decision {
                    verdict: Verdict::Allowed(_),
                    action: Action::Forward(Screen::Nothing),
                } => "allowed",
                Decision {
                    verdict: Verdict::Unlisted,
                    action: Action::Forward(Screen::Aliases),
                } => "unlisted",
                other => panic!("{case} unexpected decision {other:?}"),
            };
            assert_eq!(actual, expected, "{case} reversed={reversed} {decision:?}");
        }
        // Unknown wire types are outside the reference API's named types.
        assert!(matches!(
            decide(&policy, "no-v6.example", 65000, IN).verdict,
            Verdict::Blocked(_)
        ));
    }
}

#[test]
fn record_type_is_the_type_of_the_alias_when_screening_a_cname() {
    let bytes = index_of(&[(
        "list",
        Role::Block,
        "||alias.example^$dnstype=CNAME\n||only-a.example^$dnstype=A\n||mixed.example^\n@@||mixed.example^$dnstype=CNAME\n",
    )]);
    let policy = Policy {
        settings: DEFAULTS,
        own: Exact::EMPTY,
        index: Some(Index::validate(&bytes).unwrap()),
        profiles: Profiles::default(),
        apps: Apps::default(),
    };
    assert!(matches!(
        decide(&policy, "alias.example", A, IN).verdict,
        Verdict::Unlisted
    ));
    assert!(matches!(
        decide(&policy, "only-a.example", A, IN).verdict,
        Verdict::Blocked(_)
    ));
    assert!(matches!(
        decide(&policy, "mixed.example", A, IN).verdict,
        Verdict::Blocked(_)
    ));
    for kind in [A, AAAA] {
        assert_eq!(
            screen(&policy, kind, IN, &["only-a.example", "mixed.example"]),
            None
        );
        assert!(screen(&policy, kind, IN, &["only-a.example", "alias.example"]).is_some());
    }
}

#[test]
fn an_excluded_list_cannot_supply_the_reported_blocking_suffix() {
    for modifier in ["important", "dnstype=A"] {
        let bytes = index_of(&[
            (
                "parent",
                Role::Block,
                &format!(
                    "||parent.example^${modifier}\nchild.parent.example CNAME rpz-passthru.\n"
                ),
            ),
            (
                "child",
                Role::Block,
                &format!("||child.parent.example^${modifier}\n"),
            ),
        ]);
        let policy = Policy {
            settings: DEFAULTS,
            own: Exact::EMPTY,
            index: Some(Index::validate(&bytes).unwrap()),
            profiles: Profiles::default(),
            apps: Apps::default(),
        };
        check(
            &policy,
            &[
                ("parent.example", "blocked lists=0b1/2 -> null A"),
                ("child.parent.example", "blocked lists=0b10/3 -> null A"),
                ("other.parent.example", "blocked lists=0b1/2 -> null A"),
            ],
        );
    }
}

#[test]
fn own_and_allowlist_wildcards_are_strict_and_type_scoped() {
    let bytes = index_of(&[
        (
            "block",
            Role::Block,
            "||allow.example^\n||mine.example^$important\n",
        ),
        ("allow", Role::Allow, "*.allow.example$dnstype=AAAA\n"),
    ]);
    let mine =
        mfdns_build::own_rules(b"@@||*.mine.example^$dnstype=A\n*.own.example$dnstype=TXT\n")
            .unwrap();
    let policy = Policy {
        settings: DEFAULTS,
        own: Exact::validate(&mine.table, 0).unwrap(),
        index: Some(Index::validate(&bytes).unwrap()),
        profiles: Profiles::default(),
        apps: Apps::default(),
    };
    for (name, kind, blocked) in [
        ("allow.example", AAAA, true),
        ("www.allow.example", AAAA, false),
        ("www.allow.example", A, true),
        ("mine.example", A, true),
        ("www.mine.example", A, false),
        ("www.mine.example", AAAA, true),
        ("own.example", TXT, false),
        ("www.own.example", TXT, true),
        ("www.own.example", AAAA, false),
    ] {
        assert_eq!(
            matches!(decide(&policy, name, kind, IN).verdict, Verdict::Blocked(_)),
            blocked,
            "{name} {kind}"
        );
    }
}

#[test]
fn a_tld_exclusion_is_not_an_explicit_exception_to_another_list() {
    let mut builder = Builder::new(
        SipKey::new(13, 37),
        [("tlds", TopLevel::Allow), ("other", TopLevel::Refuse)]
            .map(|(name, top_level)| ListSpec {
                name: name.to_owned(),
                role: Role::Block,
                dialect: Dialect {
                    plain: mfdns_rules::Scope::Host,
                    top_level,
                },
            })
            .to_vec(),
        &[],
        Limits::DEFAULT,
    )
    .unwrap();
    for (i, list) in ["||zip^$denyallow=fine.zip\n", "||evil.fine.zip^\n"]
        .into_iter()
        .enumerate()
    {
        let mut reader = builder.read(i).unwrap();
        reader.feed(list.as_bytes());
        let _ = reader.finish();
    }
    let bytes = builder.finish().unwrap().file;
    let policy = Policy {
        settings: DEFAULTS,
        own: Exact::EMPTY,
        index: Some(Index::validate(&bytes).unwrap()),
        profiles: Profiles::default(),
        apps: Apps::default(),
    };
    check(
        &policy,
        &[
            ("fine.zip", "unlisted -> forward and screen"),
            ("evil.fine.zip", "blocked lists=0b10/3 -> null A"),
            ("bad.zip", "blocked lists=0b1/1 -> null A"),
        ],
    );
}

/// In a list of dnsmasq's lines the one closest to the name decides, as
/// it does in dnsmasq, and another list's blocks stand.
#[test]
fn the_closest_line_of_a_dnsmasq_list_decides() {
    let bytes = index_of(&[
        (
            "dnsmasq",
            Role::Block,
            "address=/shop.example/#\nserver=/www.shop.example/#\naddress=/ads.www.shop.example/#\n\
             address=/both.example/#\nserver=/both.example/#\n",
        ),
        ("other", Role::Block, "||cdn.www.shop.example^\n"),
    ]);
    let policy = Policy {
        settings: DEFAULTS,
        own: Exact::EMPTY,
        index: Some(Index::validate(&bytes).unwrap()),
        profiles: Profiles::default(),
        apps: Apps::default(),
    };
    check(
        &policy,
        &[
            ("shop.example", "blocked lists=0b1/2 -> null A"),
            ("old.shop.example", "blocked lists=0b1/2 -> null A"),
            ("www.shop.example", "unlisted -> forward and screen"),
            ("img.www.shop.example", "unlisted -> forward and screen"),
            ("ads.www.shop.example", "blocked lists=0b1/4 -> null A"),
            ("x.ads.www.shop.example", "blocked lists=0b1/4 -> null A"),
            ("cdn.www.shop.example", "blocked lists=0b10/4 -> null A"),
            // on the same name dnsmasq takes the block
            ("both.example", "blocked lists=0b1/2 -> null A"),
        ],
    );
}

#[test]
fn dnsmasq_passthrough_does_not_promote_another_lists_exception() {
    let bytes = index_of(&[
        (
            "important",
            Role::Block,
            "||parent.example^$important\n@@||child.parent.example^\n",
        ),
        (
            "dnsmasq",
            Role::Block,
            "address=/parent.example/#\nserver=/child.parent.example/#\n",
        ),
    ]);
    let policy = Policy {
        settings: DEFAULTS,
        own: Exact::EMPTY,
        index: Some(Index::validate(&bytes).unwrap()),
        profiles: Profiles::default(),
        apps: Apps::default(),
    };
    // The server line cancels the address line in its own list. The
    // ordinary exception in the first list still loses to $important.
    check(
        &policy,
        &[
            ("child.parent.example", "blocked lists=0b1/2 -> null A"),
            ("www.child.parent.example", "blocked lists=0b1/2 -> null A"),
        ],
    );
    let dnsmasq = skipping(1);
    assert_eq!(
        asked_by(&policy, &dnsmasq, "parent.example", A),
        "blocked lists=0b10/2 -> null A"
    );
    assert_eq!(
        asked_by(&policy, &dnsmasq, "child.parent.example", A),
        "unlisted -> forward and screen"
    );
}

#[test]
fn an_exclusion_leaves_the_blocks_under_it() {
    for modifier in ["", "$important", "$dnstype=A"] {
        let bytes = index_of(&[(
            "list",
            Role::Block,
            &format!(
                "||top.example^{modifier}\n*.mid.top.example CNAME rpz-passthru.\n\
                 ||ads.mid.top.example^{modifier}\n"
            ),
        )]);
        let policy = Policy {
            settings: DEFAULTS,
            own: Exact::EMPTY,
            index: Some(Index::validate(&bytes).unwrap()),
            profiles: Profiles::default(),
            apps: Apps::default(),
        };
        check(
            &policy,
            &[
                ("mid.top.example", "blocked lists=0b1/2 -> null A"),
                ("img.mid.top.example", "unlisted -> forward and screen"),
                ("ads.mid.top.example", "blocked lists=0b1/4 -> null A"),
            ],
        );
    }
}

/// A passthrough for one name alone, or for those under it alone, is
/// closer than a block on the name with everything under it. A block that
/// reaches no further than the passthrough stands.
#[test]
fn an_exclusion_lifts_a_wider_block_on_the_same_name() {
    for modifier in ["", "$important", "$dnstype=A"] {
        let bytes = index_of(&[
            (
                "list",
                Role::Block,
                &format!(
                    "||under.example^{modifier}\n*.under.example CNAME rpz-passthru.\n\
                     ||itself.example^{modifier}\nitself.example CNAME rpz-passthru.\n\
                     *.wild.example^{modifier}\n*.wild.example CNAME rpz-passthru.\n\
                     |host.example|{modifier}\nhost.example CNAME rpz-passthru.\n"
                ),
            ),
            ("other", Role::Block, "||ads.under.example^\n"),
        ]);
        let policy = Policy {
            settings: DEFAULTS,
            own: Exact::EMPTY,
            index: Some(Index::validate(&bytes).unwrap()),
            profiles: Profiles::default(),
            apps: Apps::default(),
        };
        check(
            &policy,
            &[
                ("under.example", "blocked lists=0b1/2 -> null A"),
                ("www.under.example", "unlisted -> forward and screen"),
                ("a.b.under.example", "unlisted -> forward and screen"),
                // another list's block is its own
                ("ads.under.example", "blocked lists=0b10/3 -> null A"),
                ("itself.example", "unlisted -> forward and screen"),
                ("www.itself.example", "blocked lists=0b1/2 -> null A"),
                ("www.wild.example", "blocked lists=0b1/2 -> null A"),
                ("host.example", "blocked lists=0b1/2 -> null A"),
            ],
        );
    }
}

#[test]
fn an_exact_leaf_can_exclude_the_first_of_several_ordinary_hits() {
    let bytes = index_of(&[
        (
            "first",
            Role::Block,
            "||parent.example^\nleaf.child.parent.example CNAME rpz-passthru.\n",
        ),
        (
            "second",
            Role::Block,
            "||child.parent.example^\n@@||ok.child.parent.example^\n",
        ),
    ]);
    let policy = Policy {
        settings: DEFAULTS,
        own: Exact::EMPTY,
        index: Some(Index::validate(&bytes).unwrap()),
        profiles: Profiles::default(),
        apps: Apps::default(),
    };
    check(
        &policy,
        &[
            (
                "other.child.parent.example",
                "blocked lists=0b1/2 -> null A",
            ),
            (
                "leaf.child.parent.example",
                "blocked lists=0b10/3 -> null A",
            ),
            ("ok.child.parent.example", "allowed lists=0b10/4 -> forward"),
        ],
    );
}

/// Everything but the lists in `skip`, under the tag 1.
fn skipping(skip: u64) -> Profile {
    Profile {
        tag: 1,
        skip: ListSet::from_bits(skip),
        ..Profile::EVERYONE
    }
}

/// What a device filtered by `profile` gets for `name`.
fn asked_by(policy: &Policy<'_>, profile: &Profile, name: &str, kind: u16) -> String {
    let packet = query(name, kind, IN);
    shown(policy.decide(&Query::parse(&packet).unwrap(), profile))
}

/// Lists 0 (ads), 1 (security) and 2 (an allowlist).
fn three_lists() -> Vec<u8> {
    index_of(&[
        (
            "ads",
            Role::Block,
            "||ads.example^\n||both.example^\n||kept.example^\n@@||fine.bad.example^\n",
        ),
        (
            "security",
            Role::Block,
            "||bad.example^\n||both.example^\n||allowed.example^\n",
        ),
        ("allow", Role::Allow, "||allowed.example^\n"),
    ])
}

fn with_three<R>(body: impl FnOnce(&Policy<'_>) -> R) -> R {
    let index = three_lists();
    let own = own_rules(&[("mine.example", Kind::Block, Scope::Subtree)]);
    body(&Policy {
        settings: DEFAULTS,
        own: Exact::validate(&own, 0).unwrap(),
        index: Some(Index::validate(&index).unwrap()),
        profiles: Profiles::default(),
        apps: Apps::default(),
    })
}

#[test]
fn a_profile_is_filtered_by_its_lists_alone() {
    with_three(|policy| {
        let everyone = Profile::EVERYONE;
        let security_only = skipping(0b001);
        let cases = [
            (
                "ads.example",
                "blocked lists=0b1/2 -> null A",
                "unlisted -> forward and screen",
            ),
            (
                "bad.example",
                "blocked lists=0b10/2 -> null A",
                "blocked lists=0b10/2 -> null A",
            ),
            (
                "both.example",
                "blocked lists=0b11/2 -> null A",
                "blocked lists=0b10/2 -> null A",
            ),
            // the user's own rules apply to both
            (
                "mine.example",
                "blocked own/2 -> null A",
                "blocked own/2 -> null A",
            ),
        ];
        for (name, all, some) in cases {
            assert_eq!(asked_by(policy, &everyone, name, A), all, "{name}");
            assert_eq!(asked_by(policy, &security_only, name, A), some, "{name}");
        }
    });
}

#[test]
fn a_skipped_lists_exceptions_and_allows_do_not_count() {
    with_three(|policy| {
        // the exception of `ads` overrides `security` for who has both
        assert_eq!(
            asked_by(policy, &Profile::EVERYONE, "fine.bad.example", A),
            "allowed lists=0b1/3 -> forward"
        );
        assert_eq!(
            asked_by(policy, &skipping(0b001), "fine.bad.example", A),
            "blocked lists=0b10/2 -> null A"
        );
        // and so with an allowlist
        assert_eq!(
            asked_by(policy, &Profile::EVERYONE, "allowed.example", A),
            "allowed lists=0b100/2 -> forward"
        );
        assert_eq!(
            asked_by(policy, &skipping(0b100), "allowed.example", A),
            "blocked lists=0b10/2 -> null A"
        );
    });
}

#[test]
fn a_profile_with_blocking_off_keeps_only_the_special_names() {
    with_three(|policy| {
        let unfiltered = Profile {
            blocking: Switch::Off,
            ..skipping(0)
        };
        for name in ["ads.example", "bad.example", "mine.example"] {
            assert_eq!(
                asked_by(policy, &unfiltered, name, A),
                "unlisted -> forward and screen",
                "{name}"
            );
            // nor is a CNAME for one of them blocked
            let packet = response("www.shop.example", A, IN, &[name]);
            let response = Response::parse(&packet).unwrap();
            assert_eq!(
                policy.screen(&response, &unfiltered, Screen::Aliases),
                None,
                "{name}"
            );
        }
        assert_eq!(
            asked_by(policy, &unfiltered, TEST_NAME, A),
            "special Test -> null A"
        );
    });
}

#[test]
fn a_cname_is_screened_by_the_askers_lists() {
    with_three(|policy| {
        let packet = response("www.shop.example", A, IN, &["ads.example"]);
        let response = Response::parse(&packet).unwrap();
        assert!(
            policy
                .screen(&response, &Profile::EVERYONE, Screen::Aliases)
                .is_some()
        );
        assert_eq!(
            policy.screen(&response, &skipping(0b001), Screen::Aliases),
            None
        );
        assert_eq!(
            shown(policy.review(&response, &skipping(0b001))),
            "unlisted -> forward and screen"
        );
    });
}

#[test]
fn safe_results_are_asked_for_under_the_services_other_name() {
    with_three(|policy| {
        let safe = Profile {
            safe_search: Switch::On,
            youtube: Restrict::Strict,
            ..skipping(0)
        };
        let cases = [
            ("www.google.com", A, "rewritten Google -> rewrite"),
            ("WWW.Google.com", AAAA, "rewritten Google -> rewrite"),
            ("www.youtube.com", A, "rewritten YouTube -> rewrite"),
            // nothing that would send a browser round the other name
            (
                "www.google.com",
                HTTPS,
                "rewritten Google -> empty with soa",
            ),
            ("www.google.com", SVCB, "rewritten Google -> empty with soa"),
            // other types are the name's own
            ("www.google.com", TXT, "unlisted -> forward and screen"),
            ("example.org", A, "unlisted -> forward and screen"),
        ];
        for (name, kind, expected) in cases {
            assert_eq!(
                asked_by(policy, &safe, name, kind),
                expected,
                "{name} {kind}"
            );
        }
        assert_eq!(
            asked_by(policy, &Profile::EVERYONE, "www.google.com", A),
            "unlisted -> forward and screen"
        );
    });
}

#[test]
fn a_block_comes_before_safe_results_and_a_pause_before_both() {
    let index = index_of(&[("ads", Role::Block, "||google.com^\n")]);
    let mut policy = Policy {
        settings: DEFAULTS,
        own: Exact::EMPTY,
        index: Some(Index::validate(&index).unwrap()),
        profiles: Profiles::default(),
        apps: Apps::default(),
    };
    let safe = Profile {
        safe_search: Switch::On,
        ..Profile::EVERYONE
    };
    assert_eq!(
        asked_by(&policy, &safe, "www.google.com", A),
        "blocked lists=0b1/2 -> null A"
    );
    // observing, the name is not blocked, and safe results still apply
    policy.settings.mode = Mode::Observe;
    assert_eq!(
        asked_by(&policy, &safe, "www.google.com", A),
        "rewritten Google -> rewrite"
    );
    policy.settings.filtering = Filtering::Paused;
    assert_eq!(
        asked_by(&policy, &safe, "www.google.com", A),
        "paused -> forward"
    );
}

/// An IPv4 address as the front holds it.
fn v4(last: u8) -> [u8; 16] {
    core::net::Ipv4Addr::new(192, 168, 1, last)
        .to_ipv6_mapped()
        .octets()
}

fn v6(text: &str) -> [u8; 16] {
    text.parse::<core::net::Ipv6Addr>().unwrap().octets()
}

#[test]
fn a_device_is_found_by_its_address_then_its_subnet() {
    let list = [0, 1, 2, 3].map(|tag| Profile {
        tag,
        ..Profile::EVERYONE
    });
    let clients = [
        Client {
            address: v4(10),
            profile: 1,
        },
        Client {
            address: v4(20),
            profile: 2,
        },
    ];
    let subnet = |address, bits, interface, profile| Subnet {
        address,
        bits,
        interface,
        profile,
    };
    // the longest prefix first
    let subnets = [
        subnet(v4(128), 96 + 25, 0, 3),
        subnet(v4(0), 96 + 24, 0, 2),
        subnet(v6("fd00:1::"), 64, 0, 3),
        subnet(v6("fe80::"), 64, 7, 1),
    ];
    let profiles = Profiles {
        list: &list,
        clients: &clients,
        subnets: &subnets,
    };
    let tag = |address: &[u8; 16], interface| profiles.of(address, interface).tag;
    assert_eq!(tag(&v4(10), 0), 1, "its own binding over its subnet's");
    assert_eq!(tag(&v4(20), 0), 2);
    assert_eq!(tag(&v4(200), 0), 3);
    assert_eq!(tag(&v4(30), 0), 2);
    assert_eq!(tag(&v6("fd00:1::abcd"), 0), 3);
    assert_eq!(tag(&v6("fd00:2::abcd"), 0), 0);
    assert_eq!(tag(&v6("fe80::1"), 7), 1);
    assert_eq!(tag(&v6("fe80::1"), 8), 0);
    assert_eq!(profiles.tagged(2).tag, 2);
    assert_eq!(profiles.tagged(9).tag, 0);
    // with no profiles, everyone is everyone
    assert_eq!(Profiles::default().of(&v4(10), 0), Profile::EVERYONE);
    assert_eq!(Profiles::default().tagged(3), Profile::EVERYONE);
}

/// What a device bound to `own`, in a subnet bound to `subnet`, gets.
fn both(own: Profile, subnet: Profile) -> Profile {
    let list = [Profile::EVERYONE, own, subnet];
    let clients = [Client {
        address: v4(10),
        profile: 1,
    }];
    let subnets = [Subnet {
        address: v4(0),
        bits: 96 + 24,
        interface: 0,
        profile: 2,
    }];
    Profiles {
        list: &list,
        clients: &clients,
        subnets: &subnets,
    }
    .of(&v4(10), 0)
}

#[test]
fn a_device_is_kept_from_its_own_apps_and_its_subnets() {
    let at = Duration::from_secs;
    let own = Profile {
        tag: 1,
        own_filtering: Switch::Off,
        apps: 0b0001,
        soon: 0b0010,
        soon_at: at(900),
        ..Profile::EVERYONE
    };
    let subnet = Profile {
        tag: 2,
        apps: 0b0110,
        soon: 0b1001,
        soon_at: at(700),
        ..Profile::EVERYONE
    };
    let of = |p: Profile| (p.tag, p.apps, p.soon, p.soon_at);
    // both's now; what is coming less what is blocked already, at the
    // earlier time of those left
    assert_eq!(of(both(own, subnet)), (1, 0b0111, 0b1000, at(700)));
    let later = Profile {
        apps: 0b0100,
        ..subnet
    };
    assert_eq!(of(both(own, later)), (1, 0b0101, 0b1010, at(700)));
    let none_coming = Profile { soon: 0, ..later };
    assert_eq!(of(both(own, none_coming)), (1, 0b0101, 0b0010, at(900)));
    // what it is let have is not its subnet's to take, now or soon
    let let_have = Profile {
        allowed: u64::MAX,
        ..own
    };
    assert_eq!(of(both(let_have, subnet)), (1, 0b0001, 0b0010, at(900)));
}

#[test]
fn overlapping_app_schedules_keep_the_block_and_the_next_deadline() {
    let at = Duration::from_secs;
    let device = Profile {
        tag: 1,
        own_filtering: Switch::Off,
        apps: 0b0001,
        allowed: 0b0010,
        soon: 0b0100,
        soon_at: at(50),
        ..Profile::EVERYONE
    };
    let subnet = Profile {
        tag: 2,
        apps: 0b0011,
        soon: 0b1100,
        soon_at: at(80),
        ..Profile::EVERYONE
    };
    let combined = both(device, subnet);
    assert_eq!(combined.apps, 0b0001);
    assert_eq!(combined.allowed, device.allowed);
    assert_eq!(combined.soon, 0b1100);
    assert_eq!(combined.lifetime(at(20)), Some(30));

    // Once the device's change is in force, only the subnet's later
    // deadline can shorten the remaining app's DNS answers.
    let later = both(
        Profile {
            apps: 0b0101,
            soon: 0,
            ..device
        },
        subnet,
    );
    assert_eq!(later.apps, 0b0101);
    assert_eq!(later.soon, 0b1000);
    assert_eq!(later.lifetime(at(55)), Some(25));
}

#[test]
fn a_devices_filtering_is_its_own_choice_or_its_subnets() {
    let chosen = Profile {
        tag: 1,
        safe_search: Switch::On,
        ..Profile::EVERYONE
    };
    let subnet = Profile {
        tag: 2,
        skip: ListSet::from_bits(0b10),
        youtube: Restrict::Strict,
        ..Profile::EVERYONE
    };
    let of = |p: Profile| (p.tag, p.skip.bits(), p.safe_search, p.youtube);
    assert_eq!(of(both(chosen, subnet)), (1, 0, Switch::On, Restrict::Off));
    // kept from an app and nothing else: filtered as its subnet is
    let apps_alone = Profile {
        own_filtering: Switch::Off,
        apps: 1,
        ..Profile {
            tag: 1,
            ..Profile::EVERYONE
        }
    };
    let given = both(apps_alone, subnet);
    assert_eq!(of(given), (1, 0b10, Switch::Off, Restrict::Strict));
    assert_eq!(given.apps, 1);
}

#[test]
fn a_subnet_of_no_bits_holds_every_address() {
    let list = [Profile::EVERYONE, skipping(1)];
    let subnets = [Subnet {
        address: [0; 16],
        bits: 0,
        interface: 0,
        profile: 1,
    }];
    let profiles = Profiles {
        list: &list,
        clients: &[],
        subnets: &subnets,
    };
    assert_eq!(profiles.of(&v6("2001:db8::1"), 3).tag, 1);
}

#[test]
fn every_rewrite_is_of_a_name_that_is_passed_on() {
    // the other names must not be rewritten in turn
    let safe = Profile {
        safe_search: Switch::On,
        youtube: Restrict::Strict,
        ..Profile::EVERYONE
    };
    for rewrite in [
        Rewrite::Google,
        Rewrite::Bing,
        Rewrite::DuckDuckGo,
        Rewrite::Brave,
        Rewrite::YouTube,
        Rewrite::YouTubeModerate,
    ] {
        let (name, _) = Name::read(rewrite.target(), 0).unwrap();
        with_three(|policy| {
            assert_eq!(
                policy.examine(&name, RecordType::A, &safe).verdict,
                Verdict::Unlisted,
                "{rewrite:?}"
            );
        });
    }
}

/// Two apps, one domain of the second shared with the first.
const APP_DOMAINS: [AppDomain<'static>; 4] = [
    AppDomain {
        domain: b"allowed.example",
        apps: 0b01,
    },
    AppDomain {
        domain: b"shared.example",
        apps: 0b11,
    },
    AppDomain {
        domain: b"video.example",
        apps: 0b01,
    },
    AppDomain {
        domain: b"www.google.com",
        apps: 0b10,
    },
];

/// Kept from the apps in `apps`.
fn kept_from(apps: u64) -> Profile {
    Profile {
        apps,
        ..Profile::EVERYONE
    }
}

#[test]
fn an_app_is_blocked_whatever_else_says() {
    with_three(|three| {
        let mut policy = *three;
        policy.apps = Apps(&APP_DOMAINS);
        let first = kept_from(0b01);
        // the name, a name under it, and a shared domain
        for (name, expected) in [
            ("video.example", "blocked apps=0b1/2 -> null A"),
            ("a.video.example", "blocked apps=0b1/2 -> null A"),
            ("cdn.shared.example", "blocked apps=0b1/2 -> null A"),
            // an allowlist allows the name, and the app is blocked still
            ("allowed.example", "blocked apps=0b1/2 -> null A"),
            ("notvideo.example", "unlisted -> forward and screen"),
        ] {
            assert_eq!(asked_by(&policy, &first, name, A), expected, "{name}");
        }
        // only the apps the profile is kept from
        assert_eq!(
            asked_by(&policy, &kept_from(0b10), "video.example", A),
            "unlisted -> forward and screen"
        );
        assert_eq!(
            asked_by(&policy, &Profile::EVERYONE, "video.example", A),
            "unlisted -> forward and screen"
        );
        // safe results never bring a blocked app's name back
        let safe = Profile {
            safe_search: Switch::On,
            ..kept_from(0b10)
        };
        assert_eq!(
            asked_by(&policy, &safe, "www.google.com", A),
            "blocked apps=0b10/3 -> null A"
        );
        // nor does a profile with nothing blocked by lists
        let unfiltered = Profile {
            blocking: Switch::Off,
            ..first
        };
        assert_eq!(
            asked_by(&policy, &unfiltered, "video.example", A),
            "blocked apps=0b1/2 -> null A"
        );
        // observing and pausing are about lists
        policy.settings.mode = Mode::Observe;
        assert_eq!(
            asked_by(&policy, &first, "video.example", A),
            "blocked apps=0b1/2 -> null A"
        );
        policy.settings.filtering = Filtering::Paused;
        assert_eq!(
            asked_by(&policy, &first, "video.example", A),
            "blocked apps=0b1/2 -> null A"
        );
        assert_eq!(
            asked_by(&policy, &first, "bad.example", A),
            "paused -> forward and screen for apps"
        );
    });
}

#[test]
fn a_cname_to_an_app_is_blocked_whatever_the_name_itself_is() {
    with_three(|three| {
        let mut policy = *three;
        policy.apps = Apps(&APP_DOMAINS);
        let first = kept_from(0b01);
        let answer = |name: &str, aliases: &[&str], under: &Policy<'_>, profile: &Profile| {
            let packet = response(name, A, IN, aliases);
            shown(under.review(&Response::parse(&packet).unwrap(), profile))
        };
        let through = "blocked apps=0b1/2/alias -> null A";
        // a name no list has, one a list allows, and with observing
        // on, one a list would block
        let observing = Policy {
            settings: Settings {
                mode: Mode::Observe,
                ..policy.settings
            },
            ..policy
        };
        let paused = Policy {
            settings: Settings {
                filtering: Filtering::Paused,
                ..policy.settings
            },
            ..policy
        };
        for (name, under) in [
            ("front.example", &policy),
            ("fine.bad.example", &policy),
            ("bad.example", &observing),
            ("front.example", &paused),
        ] {
            assert_eq!(
                answer(name, &["edge.video.example"], under, &first),
                through,
                "{name}"
            );
        }
        // one a list only observes does not hide the app behind it
        assert_eq!(
            answer(
                "front.example",
                &["bad.example", "edge.video.example"],
                &observing,
                &first
            ),
            through
        );
        // a list still doesn't decide a target of an allowed name, or while
        // paused, and nobody's app is looked for where none is blocked
        assert!(
            answer("fine.bad.example", &["bad.example"], &policy, &first).starts_with("allowed")
        );
        assert!(answer("front.example", &["bad.example"], &paused, &first).starts_with("paused"));
        assert!(
            answer(
                "fine.bad.example",
                &["edge.video.example"],
                &policy,
                &Profile::EVERYONE
            )
            .starts_with("allowed")
        );
    });
}

#[test]
fn a_block_that_is_near_cuts_how_long_answers_are_kept() {
    let at = Duration::from_secs(10_000);
    let soon = Profile {
        soon: 0b01,
        soon_at: at,
        ..Profile::EVERYONE
    };
    for (before, lifetime) in [
        (APPROACH.as_secs() + 1, None),
        (APPROACH.as_secs(), Some(600)),
        (45, Some(45)),
        (3, Some(10)),
        (0, Some(10)),
    ] {
        assert_eq!(
            soon.lifetime(at.saturating_sub(Duration::from_secs(before))),
            lifetime
        );
    }
    assert_eq!(Profile::EVERYONE.lifetime(at), None);
    with_three(|three| {
        let mut policy = *three;
        policy.apps = Apps(&APP_DOMAINS);
        for (name, aliases, theirs) in [
            ("video.example", &[][..], true),
            ("front.example", &["edge.video.example"][..], true),
            ("front.example", &["other.example"][..], false),
        ] {
            let packet = response(name, A, IN, aliases);
            let parsed = Response::parse(&packet).unwrap();
            assert_eq!(policy.any_of_apps(&parsed, 0b01), theirs, "{name}");
            assert!(!policy.any_of_apps(&parsed, 0b100));
        }
    });
}
