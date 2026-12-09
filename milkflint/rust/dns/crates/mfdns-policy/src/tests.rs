//! Decision tables for the order of precedence, what a blocked name gets
//! back and the special names, a row a case, and the rules against a model
//! that reads them as they are written.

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
    Action, BlockedWith, Cause, Decision, Filtering, HEALTH_NAME, Match, Mode, Policy, Screen,
    Settings, Special, Switch, TEST_NAME, Through, Verdict, refusal_for,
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
    policy.decide(&Query::parse(&packet).unwrap())
}

/// A match, as "whose/labels", with "/alias" when it came through one.
fn matched(found: Match) -> String {
    let cause = match found.cause {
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
    };
    let action = match decision.action {
        Action::Forward(Screen::Aliases) => "forward and screen".to_owned(),
        Action::Forward(Screen::Nothing) => "forward".to_owned(),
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
    };
    check(
        &policy,
        &[
            ("unlisted.example", "unlisted -> forward and screen"),
            ("example.com", "unlisted -> forward and screen"),
            // 3: the user's allow rule wins over everything, as far as it reaches
            ("ads.example.com", "allowed own/3 -> forward"),
            ("x.ads.example.com", "blocked lists=0b1/3 -> null A"),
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
            // 6: each list that blocks, unless that same list excepts
            ("tracker.net", "blocked lists=0b11/2 -> null A"),
            ("x.tracker.net", "blocked lists=0b11/2 -> null A"),
            ("cdn.tracker.net", "blocked lists=0b10/2 -> null A"),
            ("a.cdn.tracker.net", "blocked lists=0b10/2 -> null A"),
            ("host.example.org", "blocked lists=0b1/3 -> null A"),
            ("x.host.example.org", "unlisted -> forward and screen"),
            ("shared.example", "unlisted -> forward and screen"),
            // another list's exception does not reach this list's block
            ("y.x.ads.example.com", "blocked lists=0b1/3 -> null A"),
            // `$important` stands over the list's own exception, and an
            // `$important` exception over that
            ("strict.example", "blocked lists=0b1/2 -> null A"),
            ("soft.example", "unlisted -> forward and screen"),
            // names are compared without regard to case
            ("X.Tracker.NET", "blocked lists=0b11/2 -> null A"),
            ("ADS.Example.Com", "allowed own/3 -> forward"),
        ],
    );
}

#[test]
fn a_name_is_looked_up_as_its_text() {
    let index = lists();
    let policy = Policy {
        settings: DEFAULTS,
        own: Exact::EMPTY,
        index: Some(Index::validate(&index).unwrap()),
    };
    let examine = |wire: &[u8]| {
        let (name, _) = Name::read(wire, 0).unwrap();
        shown(policy.examine(&name, RecordType::A))
    };
    // odd octets in a label under a blocked name: blocked all the same
    assert_eq!(
        examine(b"\x04we!\x00\x07tracker\x03net\x00"),
        "blocked lists=0b11/2 -> null A"
    );
    // a dot inside a label reads as the text does
    assert_eq!(
        examine(b"\x0bads.example\x03com\x00"),
        "blocked lists=0b1/3 -> null A"
    );
    // the root, and a name whose text would have an empty label, are in no list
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
    };
    let reply =
        |with: &Policy<'_>, kind: u16| match decide(with, "ads.example.com", kind, IN).action {
            Action::Answer(reply) => reply,
            Action::Forward(_) => panic!("a blocked name is answered here"),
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
        Action::Forward(_) => panic!("{name} is answered here"),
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

#[test]
fn cname_targets_are_screened() {
    let (index, own) = (lists(), own());
    let policy = Policy {
        settings: DEFAULTS,
        own: Exact::validate(&own, 0).unwrap(),
        index: Some(Index::validate(&index).unwrap()),
    };
    let screen = |with: &Policy<'_>, kind: u16, class: u16, aliases: &[&str]| {
        let packet = response("www.shop.example", kind, class, aliases);
        with.screen(&Response::parse(&packet).unwrap()).map(shown)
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
    assert_eq!(
        screen(&policy, A, IN, &["cdn.tracker.net"]),
        blocked("blocked lists=0b10/2/alias -> null A")
    );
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
    };
    let review = |with: &Policy<'_>, name: &str, class: u16, aliases: &[&str]| {
        let packet = response(name, A, class, aliases);
        shown(with.review(&Response::parse(&packet).unwrap()))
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
    Host,
}

/// One line of a generated blocklist.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Line {
    Block(Reach),
    Exception,
    Important,
    ImportantException,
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
    asked == rule || (reach == Reach::Subtree && asked.ends_with(&format!(".{rule}")))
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
                        Line::Block(Reach::Host) => format!("0.0.0.0 {name}\n"),
                        Line::Exception => format!("@@||{name}^\n"),
                        Line::Important => format!("||{name}^$important\n"),
                        Line::ImportantException => format!("@@||{name}^$important\n"),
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
                let scope = if *reach == Reach::Subtree {
                    Scope::Subtree
                } else {
                    Scope::Host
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
        let mut standing = 0_u64;
        for (number, lines) in self.blocklists.iter().enumerate() {
            let has = |wanted: fn(Line) -> Option<Reach>| {
                lines.iter().any(|(name, line)| {
                    wanted(*line).is_some_and(|reach| covers(name, reach, asked))
                })
            };
            let blocks = has(|line| match line {
                Line::Block(reach) => Some(reach),
                Line::Important => Some(Reach::Subtree),
                Line::Exception | Line::ImportantException => None,
            });
            let excepted = has(|line| (line == Line::Exception).then_some(Reach::Subtree));
            let important = has(|line| (line == Line::Important).then_some(Reach::Subtree));
            let firmly_excepted =
                has(|line| (line == Line::ImportantException).then_some(Reach::Subtree));
            if blocks && !firmly_excepted && (!excepted || important) {
                standing |= 1 << number;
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
        } else if standing != 0 {
            ("blocked lists", standing)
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
    prop_oneof![Just(Reach::Subtree), Just(Reach::Host)]
}

fn any_world() -> impl Strategy<Value = World> {
    let line = prop_oneof![
        4 => any_reach().prop_map(Line::Block),
        2 => Just(Line::Exception),
        2 => Just(Line::Important),
        1 => Just(Line::ImportantException),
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
                Action::Forward(Screen::Nothing) => "forward",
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
        };
        let targets: Vec<&str> = aliases.iter().map(String::as_str).collect();
        let packet = response("asked.example", A, IN, &targets);
        let screened = policy.screen(&Response::parse(&packet).unwrap());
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
fn the_text_a_name_is_looked_up_as() {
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
    assert_eq!(text(b"\x02a.\x03com\x00"), None);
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
