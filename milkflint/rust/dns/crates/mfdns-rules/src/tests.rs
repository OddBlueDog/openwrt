//! The golden corpus: every syntax the parser reads, line by
//! line, and every reason a line is refused.

use std::borrow::ToOwned;
use std::format;
use std::string::String;
use std::vec::Vec;

use proptest::prelude::*;

use crate::{Action, Dialect, Item, MAX_LINE, Rule, Scope, Skip, TopLevel, Weight, parse_line};

/// How most lists are read: a bare name is that host, and no rule may
/// take a whole top-level name.
const USUAL: Dialect = Dialect {
    plain: Scope::Host,
    top_level: TopLevel::Refuse,
};

/// A list that declares its names cover what is under them.
const COVERING: Dialect = Dialect {
    plain: Scope::Subtree,
    top_level: TopLevel::Refuse,
};

/// A list of top-level names.
const TOP_LEVEL: Dialect = Dialect {
    plain: Scope::Subtree,
    top_level: TopLevel::Allow,
};

fn shown(rule: &Rule) -> String {
    let action = match rule.action {
        Action::Block => "block",
        Action::Allow => "allow",
        Action::Exclude => "exclude",
    };
    let scope = match rule.scope {
        Scope::Subtree => "subtree",
        Scope::Host => "host",
        Scope::Descendants => "descendants",
    };
    let weight = match rule.weight {
        Weight::Normal => "",
        Weight::Important => " important",
    };
    format!("{action} {scope} {}{weight}", rule.name)
}

/// What `line` comes to, an item a string.
fn read_as(line: &str, dialect: Dialect) -> Vec<String> {
    parse_line(line.as_bytes(), dialect)
        .map(|item| match item {
            Item::Rule(rule) => shown(&rule),
            Item::Disable(rule) => format!("disable {}", shown(&rule)),
            Item::Skipped(skip) => format!("skip {}", skip.as_str()),
        })
        .collect()
}

fn read(line: &str) -> Vec<String> {
    read_as(line, USUAL)
}

/// Checks a table of lines, each with the items it must come to.
fn check(dialect: Dialect, cases: &[(&str, &[&str])]) {
    for (line, expected) in cases {
        assert_eq!(read_as(line, dialect), *expected, "{line:?}");
    }
}

#[test]
fn lines_that_say_nothing() {
    check(
        USUAL,
        &[
            ("", &[]),
            ("   \t ", &[]),
            ("\r", &[]),
            ("! Title: a list", &[]),
            ("# a hosts comment", &[]),
            ("#", &[]),
            ("##.ad-banner", &[]),
            ("; a zone file comment", &[]),
            ("[Adblock Plus 2.0]", &[]),
            ("  ! indented  ", &[]),
            ("! caf\u{e9}: a comment may hold any octets", &[]),
            ("server:", &[]),
            ("SERVER:", &[]),
        ],
    );
}

#[test]
fn adblock_rules() {
    check(
        USUAL,
        &[
            ("||ads.example.com^", &["block subtree ads.example.com"]),
            ("||ADS.Example.COM^", &["block subtree ads.example.com"]),
            ("  ||ads.example.com^\r", &["block subtree ads.example.com"]),
            (
                "\u{feff}||ads.example.com^",
                &["block subtree ads.example.com"],
            ),
            // without the `^`: read as if it were there
            ("||ads.example.com", &["block subtree ads.example.com"]),
            ("||ads.example.com^|", &["block subtree ads.example.com"]),
            // The explicit wildcard requires at least one additional label.
            (
                "||*.ads.example.com^",
                &["block descendants ads.example.com"],
            ),
            ("||a-b_c.example.com^", &["block subtree a-b_c.example.com"]),
            (
                "||xn--bcher-kva.example^",
                &["block subtree xn--bcher-kva.example"],
            ),
            (
                "||ads.example.com^ # why",
                &["block subtree ads.example.com"],
            ),
            ("@@||cdn.example.com^", &["allow subtree cdn.example.com"]),
            ("@@||cdn.example.com^|", &["allow subtree cdn.example.com"]),
        ],
    );
}

#[test]
fn adblock_options() {
    check(
        USUAL,
        &[
            (
                "||ads.example.com^$important",
                &["block subtree ads.example.com important"],
            ),
            (
                "@@||cdn.example.com^$important",
                &["allow subtree cdn.example.com important"],
            ),
            (
                "||ads.example.com^$badfilter",
                &["disable block subtree ads.example.com"],
            ),
            (
                "@@||cdn.example.com^$badfilter",
                &["disable allow subtree cdn.example.com"],
            ),
            (
                "||ads.example.com^$important,badfilter",
                &["disable block subtree ads.example.com important"],
            ),
            (
                "||ads.example.com^$badfilter,important",
                &["disable block subtree ads.example.com important"],
            ),
            // `$all` changes nothing for DNS
            ("||ads.example.com^$all", &["block subtree ads.example.com"]),
            (
                "||ads.example.com^$ALL,Important",
                &["block subtree ads.example.com important"],
            ),
            ("||ads.example.com^$", &["block subtree ads.example.com"]),
            (
                "||ads.example.com^$important,",
                &["block subtree ads.example.com important"],
            ),
            (
                "ads.example.com$important",
                &["block host ads.example.com important"],
            ),
            // every other option: the line is skipped, even with one that is known
            ("||ads.example.com^$third-party", &["skip option"]),
            ("||ads.example.com^$important,third-party", &["skip option"]),
            (
                "||ads.example.com^$dnstype=AAAA",
                &["block subtree ads.example.com"],
            ),
            ("||ads.example.com^$client=192.168.1.5", &["skip option"]),
            ("||ads.example.com^$importantx", &["skip option"]),
            (
                "||ads.example.com^$denyallow=fine.example.com",
                &["skip option"],
            ),
            // a list must not be able to point a name at an address
            ("||ads.example.com^$dnsrewrite=192.0.2.1", &["skip rewrite"]),
            ("||ads.example.com^$dnsrewrite", &["skip rewrite"]),
            (
                "||ads.example.com^$important,dnsrewrite=NOERROR;A;192.0.2.1",
                &["skip rewrite"],
            ),
        ],
    );
}

#[test]
fn a_rewrite_to_adguards_blocking_page_is_a_block() {
    check(
        USUAL,
        &[
            // AdGuard's DNS lists write a block as a rewrite to its blocking
            // page: that one, the only option on a block rule, is the block
            (
                "||adfractal.com^$dnsrewrite=ad-block.dns.adguard.com",
                &["block subtree adfractal.com"],
            ),
            (
                "||AdFractal.com^$DNSRewrite=Ad-Block.DNS.AdGuard.com",
                &["block subtree adfractal.com"],
            ),
            (
                "adfractal.com$dnsrewrite=ad-block.dns.adguard.com",
                &["block host adfractal.com"],
            ),
            // any other answer, the same one written out, or beside another
            // option, or on an exception: refused
            (
                "||adfractal.com^$dnsrewrite=ad-block.dns.adguard.com.example",
                &["skip rewrite"],
            ),
            (
                "||adfractal.com^$dnsrewrite=NOERROR;CNAME;ad-block.dns.adguard.com",
                &["skip rewrite"],
            ),
            (
                "||adfractal.com^$dnsrewritead-block.dns.adguard.com",
                &["skip rewrite"],
            ),
            (
                "||adfractal.com^$important,dnsrewrite=ad-block.dns.adguard.com",
                &["skip rewrite"],
            ),
            (
                "||adfractal.com^$dnsrewrite=ad-block.dns.adguard.com,important",
                &["skip rewrite"],
            ),
            (
                "||adfractal.com^$dnsrewrite=ad-block.dns.adguard.com,badfilter",
                &["skip rewrite"],
            ),
            (
                "||adfractal.com^$dnsrewrite=ad-block.dns.adguard.com,",
                &["skip rewrite"],
            ),
            (
                "@@||adfractal.com^$dnsrewrite=ad-block.dns.adguard.com",
                &["skip rewrite"],
            ),
        ],
    );
}

#[test]
fn adblock_lines_that_are_refused() {
    check(
        USUAL,
        &[
            ("||ads*.example.com^", &["skip inner-wildcard"]),
            ("||ads.*.com^", &["skip inner-wildcard"]),
            ("||*ads.example.com^", &["skip inner-wildcard"]),
            ("||example.com/ads^", &["skip path"]),
            ("||example.com/ads/*", &["skip path"]),
            ("|https://example.com/ads", &["skip path"]),
            ("://example.com/", &["skip path"]),
            ("||192.0.2.7^", &["skip address"]),
            ("||example.^", &["skip invalid-name"]),
            ("||.example.com^", &["skip invalid-name"]),
            ("||exam!ple.com^", &["skip invalid-name"]),
            ("||^", &["skip invalid-name"]),
            ("||", &["skip invalid-name"]),
            ("@@", &["skip invalid-name"]),
            ("||example.com^^", &["skip syntax"]),
            ("||example.com^x", &["skip syntax"]),
            ("|example.com", &["skip syntax"]),
            ("|example.com||", &["skip syntax"]),
            ("example.com|", &["skip syntax"]),
            ("example.com^", &["skip syntax"]),
            ("||exa mple.com^", &["skip syntax"]),
            // a section header has both its brackets
            ("[Adblock", &["skip invalid-name"]),
            ("Adblock]", &["skip invalid-name"]),
            ("/ads[0-9]+\\.example\\.com/", &["skip regex"]),
            ("/banner/$important", &["skip regex"]),
            ("@@/banner/", &["skip regex"]),
            ("example.com##.ad-banner", &["skip cosmetic"]),
            ("example.com#@#.ad-banner", &["skip cosmetic"]),
            ("example.com#?#div:has(.ad)", &["skip cosmetic"]),
            ("example.com#$#body", &["skip cosmetic"]),
            ("@@example.com##.ad", &["skip cosmetic"]),
            // A lone hash doesn't make a cosmetic rule.
            ("||example.com^$unknown#fragment", &["skip option"]),
        ],
    );
}

#[test]
fn hosts_lines() {
    check(
        USUAL,
        &[
            ("0.0.0.0 ads.example.com", &["block host ads.example.com"]),
            ("127.0.0.1 ads.example.com", &["block host ads.example.com"]),
            (":: ads.example.com", &["block host ads.example.com"]),
            ("::1 ads.example.com", &["block host ads.example.com"]),
            (
                "0.0.0.0\tADS.Example.com\r",
                &["block host ads.example.com"],
            ),
            (
                "0.0.0.0   ads.example.com   # tracker",
                &["block host ads.example.com"],
            ),
            (
                "0.0.0.0 ads.example.com #tracker other.example",
                &["block host ads.example.com"],
            ),
            (
                "0.0.0.0 a.example b.example  c.example",
                &[
                    "block host a.example",
                    "block host b.example",
                    "block host c.example",
                ],
            ),
            ("0.0.0.0 exa_mple.com", &["block host exa_mple.com"]),
            // what every hosts file starts with is not a rule, and not a fault
            ("127.0.0.1 localhost", &[]),
            ("127.0.0.1 localhost.localdomain", &[]),
            ("127.0.0.1 local", &[]),
            ("255.255.255.255 broadcasthost", &[]),
            ("::1 localhost ip6-localhost ip6-loopback", &[]),
            ("fe80::1%lo0 localhost", &[]),
            ("ff00::0 ip6-localnet ip6-mcastprefix", &[]),
            ("ff02::1 ip6-allnodes", &[]),
            ("ff02::2 ip6-allrouters", &[]),
            ("ff02::3 ip6-allhosts", &[]),
            ("0.0.0.0 0.0.0.0", &[]),
            (
                "127.0.0.1 LocalHost ads.example.com",
                &["block host ads.example.com"],
            ),
            // any other address would point the name somewhere
            ("192.0.2.1 portal.example.com", &["skip rewrite"]),
            (
                "2001:db8::1 a.example b.example",
                &["skip rewrite", "skip rewrite"],
            ),
            ("0.0.0.1 a.example", &["skip rewrite"]),
            ("0.0.0.0 intranet", &["skip top-level"]),
            ("0.0.0.0 bad!name.example", &["skip invalid-name"]),
            ("0.0.0.0 192.0.2.7", &["skip address"]),
            (
                "0.0.0.0 ok.example bad..example",
                &["block host ok.example", "skip invalid-name"],
            ),
            // an address and nothing after it
            ("0.0.0.0", &["skip address"]),
            ("0.0.0.0 # nothing", &["skip address"]),
            ("::1", &["skip address"]),
        ],
    );
}

#[test]
fn wildcards_and_bare_names() {
    check(
        USUAL,
        &[
            ("*.example.com", &["block descendants example.com"]),
            ("*.Example.COM", &["block descendants example.com"]),
            ("*.ex*mple.com", &["skip inner-wildcard"]),
            ("*.*.example.com", &["skip inner-wildcard"]),
            ("ex*mple.com", &["skip inner-wildcard"]),
            ("*", &["skip inner-wildcard"]),
            ("*.", &["skip invalid-name"]),
            // a bare name is that host, unless the list says otherwise
            ("example.com", &["block host example.com"]),
            ("EXAMPLE.com", &["block host example.com"]),
            ("example.com # note", &["block host example.com"]),
            ("@@example.com", &["allow host example.com"]),
            ("192.0.2.7", &["skip address"]),
            ("2001:db8::1", &["skip address"]),
            ("example.com.", &["skip invalid-name"]),
            ("b\u{fc}cher.example", &["skip non-ascii"]),
            ("0.0.0.0 b\u{fc}cher.example", &["skip non-ascii"]),
            ("this is not a rule", &["skip syntax"]),
            ("example.com example.org", &["skip syntax"]),
        ],
    );
    check(
        COVERING,
        &[
            ("example.com", &["block subtree example.com"]),
            ("@@example.com", &["allow subtree example.com"]),
            // Anchors override a list's default for bare names.
            ("|example.com|", &["block host example.com"]),
            ("@@|example.com^", &["allow host example.com"]),
            ("|example.com^|", &["block host example.com"]),
            ("||example.com|", &["block subtree example.com"]),
            ("|*.example.com|", &["block descendants example.com"]),
            ("||*.example.com|", &["block descendants example.com"]),
            ("*.example.com|", &["block descendants example.com"]),
            // a hosts line stays that host, whatever the list says of bare names
            ("0.0.0.0 example.com", &["block host example.com"]),
        ],
    );
}

#[test]
fn whole_top_level_names_only_in_a_list_of_them() {
    for line in [
        "||zip^",
        "||*.zip^",
        "*.zip",
        "zip",
        "0.0.0.0 zip",
        "address=/zip/#",
    ] {
        assert_eq!(read(line), ["skip top-level"], "{line}");
    }
    assert_eq!(read("local-zone: \"zip.\" always_null"), ["skip top-level"]);
    assert_eq!(read("zip CNAME ."), ["skip top-level"]);
    assert_eq!(read("||zip^$denyallow=fine.zip"), ["skip option"]);
    check(
        TOP_LEVEL,
        &[
            ("||zip^", &["block subtree zip"]),
            ("||*.zip^", &["block descendants zip"]),
            ("*.zip", &["block descendants zip"]),
            ("zip", &["block subtree zip"]),
            ("0.0.0.0 zip", &["block host zip"]),
            // `$denyallow=` is the list's own exceptions
            (
                "||zip^$denyallow=fine.zip|Also.Fine.zip",
                &[
                    "block subtree zip",
                    "exclude subtree fine.zip",
                    "exclude subtree also.fine.zip",
                ],
            ),
            (
                "||zip^$important,denyallow=fine.zip||bad!.zip|192.0.2.7",
                &[
                    "block subtree zip important",
                    "exclude subtree fine.zip",
                    "skip invalid-name",
                    "skip address",
                ],
            ),
            ("||zip^$denyallow=", &["skip option"]),
            // Never broaden a conditional rule or silently keep just
            // the last exception list on a malformed line.
            ("@@||zip^$denyallow=ok.zip", &["skip option"]),
            (
                "||zip^$denyallow=ok.zip,denyallow=more.zip",
                &["skip option"],
            ),
            ("||zip^$dnstype=A,denyallow=ok.zip", &["skip option"]),
            ("||zip^$denyallow=ok.zip,dnstype=A", &["skip option"]),
            // a rule switched off takes its exceptions with it
            (
                "||zip^$badfilter,denyallow=fine.zip",
                &["disable block subtree zip"],
            ),
        ],
    );
}

#[test]
fn dnsmasq_lines() {
    check(
        USUAL,
        &[
            ("address=/example.com/#", &["block subtree example.com"]),
            ("address=/example.com/", &["block subtree example.com"]),
            (
                "address=/example.com/0.0.0.0",
                &["block subtree example.com"],
            ),
            (
                "address=/example.com/127.0.0.1",
                &["block subtree example.com"],
            ),
            ("address=/example.com/::", &["block subtree example.com"]),
            ("ADDRESS=/Example.COM/#", &["block subtree example.com"]),
            ("local=/example.com/", &["block subtree example.com"]),
            ("server=/example.com/", &["block subtree example.com"]),
            (
                "address=/a.example/b.example/#",
                &["block subtree a.example", "block subtree b.example"],
            ),
            (
                "address=/a.example//b.example/#",
                &["block subtree a.example", "block subtree b.example"],
            ),
            // to the usual servers: this list lets the name through
            (
                "server=/www.example.com/#",
                &["exclude subtree www.example.com"],
            ),
            (
                "local=/a.example/b.example/#",
                &["exclude subtree a.example", "exclude subtree b.example"],
            ),
            ("server=/com/#", &["skip top-level"]),
            (
                "server=/example.com/0.0.0.0",
                &["block subtree example.com"],
            ),
            ("address=/example.com/192.0.2.1", &["skip rewrite"]),
            ("server=/example.com/9.9.9.9", &["skip rewrite"]),
            ("local=/example.com/x", &["skip rewrite"]),
            ("address=/example.com", &["skip syntax"]),
            ("address=//", &["skip syntax"]),
            ("address=/#", &["skip syntax"]),
            ("address=/bad!.example/#", &["skip invalid-name"]),
            ("address=/192.0.2.7/#", &["skip address"]),
        ],
    );
}

#[test]
fn unbound_lines() {
    check(
        USUAL,
        &[
            (
                "local-zone: \"example.com.\" always_null",
                &["block subtree example.com"],
            ),
            (
                "local-zone: \"example.com\" always_nxdomain",
                &["block subtree example.com"],
            ),
            (
                "local-zone: example.com. refuse",
                &["block subtree example.com"],
            ),
            (
                "local-zone:\"Example.COM.\"\tSTATIC",
                &["block subtree example.com"],
            ),
            (
                "  LOCAL-ZONE: \" example.com. \" redirect",
                &["block subtree example.com"],
            ),
            (
                "local-zone: \"example.com.\" always_refuse",
                &["block subtree example.com"],
            ),
            (
                "local-zone: \"example.com.\" always_deny",
                &["block subtree example.com"],
            ),
            (
                "local-zone: \"example.com.\" deny",
                &["block subtree example.com"],
            ),
            // a zone type that does not answer for the zone is no block
            ("local-zone: \"example.com.\" transparent", &["skip syntax"]),
            (
                "local-zone: \"example.com.\" always_transparent",
                &["skip syntax"],
            ),
            ("local-zone: \"example.com.\"", &["skip syntax"]),
            ("local-zone:", &["skip syntax"]),
            (
                "local-zone: \"bad!.example.\" always_null",
                &["skip invalid-name"],
            ),
            ("local-zone: \"\" always_null", &["skip invalid-name"]),
            // `local-data`: that host only, and only to a blocking address
            (
                "local-data: \"example.com A 0.0.0.0\"",
                &["block host example.com"],
            ),
            (
                "local-data: \"example.com. IN A 127.0.0.1\"",
                &["block host example.com"],
            ),
            (
                "local-data: \"example.com. 3600 IN AAAA ::\"",
                &["block host example.com"],
            ),
            (
                "local-data: \"Example.COM. 3600 aaaa ::1\"",
                &["block host example.com"],
            ),
            (
                "local-data: example.com A 0.0.0.0",
                &["block host example.com"],
            ),
            ("local-data: \"example.com A 192.0.2.1\"", &["skip rewrite"]),
            ("local-data: \"example.com TXT hello\"", &["skip rewrite"]),
            (
                "local-data: \"example.com A 0.0.0.0 extra\"",
                &["skip rewrite"],
            ),
            ("local-data: \"example.com A\"", &["skip rewrite"]),
            ("local-data: \"example.com\"", &["skip rewrite"]),
            ("local-data: \"\"", &["skip syntax"]),
            ("local-data:", &["skip syntax"]),
            (
                "local-data: \"bad!.example A 0.0.0.0\"",
                &["skip invalid-name"],
            ),
        ],
    );
}

#[test]
fn response_policy_zone_lines() {
    check(
        USUAL,
        &[
            // as written: the name, or everything under it
            ("example.com CNAME .", &["block host example.com"]),
            ("*.example.com CNAME .", &["block descendants example.com"]),
            ("example.com. IN CNAME .", &["block host example.com"]),
            ("example.com 300 IN CNAME *.", &["block host example.com"]),
            ("Example.COM\tcname\t.", &["block host example.com"]),
            ("example.com 300 CNAME .", &["block host example.com"]),
            ("example.com CNAME rpz-drop.", &["block host example.com"]),
            (
                "example.com CNAME rpz-passthru.",
                &["exclude host example.com"],
            ),
            (
                "*.example.com CNAME RPZ-Passthru.",
                &["exclude descendants example.com"],
            ),
            // the zone's own lines
            ("$TTL 300", &[]),
            ("$ORIGIN rpz.example.", &[]),
            ("@ SOA localhost. root.localhost. 1 3600 600 86400 300", &[]),
            ("@ IN NS localhost.", &[]),
            ("@ 300 IN NS localhost.", &[]),
            (
                "rpz.example. IN SOA localhost. root.localhost. 1 3600 600 86400 300",
                &[],
            ),
            ("rpz.example. NS localhost.", &[]),
            // anything that answers with data
            (
                "example.com CNAME walled-garden.example.",
                &["skip rewrite"],
            ),
            ("example.com CNAME rpz-tcp-only.", &["skip rewrite"]),
            ("example.com CNAME", &["skip rewrite"]),
            ("example.com A 192.0.2.1", &["skip rewrite"]),
            ("example.com IN AAAA 2001:db8::1", &["skip rewrite"]),
            ("example.com TXT \"blocked\"", &["skip rewrite"]),
            ("example.com MX 10 mail.example.", &["skip rewrite"]),
            // triggers on addresses and name servers, not on names asked
            ("32.7.2.0.192.rpz-ip CNAME .", &["skip syntax"]),
            ("ns.example.com.rpz-nsdname CNAME .", &["skip syntax"]),
            ("example.com 300", &["skip syntax"]),
            ("example.com IN", &["skip syntax"]),
            ("example.com FOO .", &["skip syntax"]),
            ("bad!.example CNAME .", &["skip invalid-name"]),
            ("*.bad!.example CNAME .", &["skip invalid-name"]),
        ],
    );
}

#[test]
fn a_line_too_long_is_skipped_whole() {
    let longest = format!("0.0.0.0 a.example #{}", "x".repeat(MAX_LINE - 19));
    assert_eq!(longest.len(), MAX_LINE);
    assert_eq!(read(&longest), ["block host a.example"]);
    assert_eq!(read(&format!("{longest}x")), ["skip too-long"]);
    // even a comment, and even one that is mostly spaces
    assert_eq!(
        read(&format!("#{}", "x".repeat(MAX_LINE))),
        ["skip too-long"]
    );
    assert_eq!(read(&" ".repeat(MAX_LINE + 1)), ["skip too-long"]);
    assert_eq!(read(&" ".repeat(MAX_LINE)), Vec::<String>::new());
}

#[test]
fn every_reason_has_its_place_and_its_name() {
    let mut names = std::collections::BTreeSet::new();
    for (place, skip) in Skip::ALL.into_iter().enumerate() {
        assert_eq!(skip.index(), place, "{skip:?}");
        assert!(names.insert(skip.as_str()), "{skip:?} shares its name");
        assert_ne!(skip.as_str(), "");
    }
    assert_eq!(names.len(), 12);
}

/// A host name as lists hold them, in mixed case.
fn any_name() -> impl Strategy<Value = String> {
    // the last label of letters, so that no name is an address by chance
    (
        proptest::collection::vec("[a-zA-Z0-9_-]{1,10}", 1..4),
        "[a-zA-Z]{2,6}",
    )
        .prop_map(|(labels, last)| format!("{}.{last}", labels.join(".")))
}

/// A line close enough to the syntaxes to reach deep into the parser.
fn any_line() -> impl Strategy<Value = String> {
    let marks = std::vec![
        "||",
        "@@",
        "^",
        "$",
        "important",
        "badfilter",
        "denyallow=",
        "dnsrewrite=",
        "ad-block.dns.adguard.com",
        ",",
        "|",
        " ",
        "0.0.0.0",
        "::1",
        "#",
        "/",
        "*.",
        "address=/",
        "local-zone:",
        "local-data:",
        "\"",
        "CNAME",
        ".",
        "always_null",
        "IN",
        "A",
    ];
    let mark = proptest::sample::select(marks).prop_map(str::to_owned);
    let piece = prop_oneof![any_name(), mark, "[ -~]{0,3}"];
    proptest::collection::vec(piece, 0..8).prop_map(|pieces| pieces.concat())
}

fn any_dialect() -> impl Strategy<Value = Dialect> {
    (
        prop_oneof![Just(Scope::Host), Just(Scope::Subtree)],
        prop_oneof![Just(TopLevel::Refuse), Just(TopLevel::Allow)],
    )
        .prop_map(|(plain, top_level)| Dialect { plain, top_level })
}

/// What every rule out of the parser must be, whatever went in.
fn assert_sound(item: &Item, dialect: Dialect) -> Result<(), TestCaseError> {
    let (Item::Rule(rule) | Item::Disable(rule)) = *item else {
        return Ok(());
    };
    let name = rule.name.as_str();
    prop_assert!(!name.is_empty() && name.len() <= 253, "{name}");
    for label in name.split('.') {
        prop_assert!((1..=63).contains(&label.len()), "{name}");
        let in_alphabet = |octet: u8| {
            octet.is_ascii_lowercase() || octet.is_ascii_digit() || octet == b'-' || octet == b'_'
        };
        prop_assert!(label.bytes().all(in_alphabet), "{name}");
    }
    if dialect.top_level == TopLevel::Refuse {
        prop_assert!(name.contains('.'), "{name} is a whole top-level name");
    }
    Ok(())
}

proptest! {
    #[test]
    fn any_bytes_are_read_without_a_panic(
        bytes in proptest::collection::vec(any::<u8>(), 0..200),
        dialect in any_dialect(),
    ) {
        // never more items than the line has octets, and every rule sound
        let mut items = 0_usize;
        for item in parse_line(&bytes, dialect) {
            assert_sound(&item, dialect)?;
            items = items.saturating_add(1);
        }
        prop_assert!(items <= bytes.len());
    }

    #[test]
    fn lines_near_the_syntaxes_give_sound_rules(line in any_line(), dialect in any_dialect()) {
        for item in parse_line(line.as_bytes(), dialect) {
            assert_sound(&item, dialect)?;
        }
        // reading is a function of the line: the same again gives the same
        let once: Vec<Item> = parse_line(line.as_bytes(), dialect).collect();
        let twice: Vec<Item> = parse_line(line.as_bytes(), dialect).collect();
        prop_assert_eq!(once, twice);
    }

    #[test]
    fn a_name_reads_the_same_in_every_syntax_that_can_hold_it(name in any_name()) {
        let lower = name.to_ascii_lowercase();
        let subtree = [format!("block subtree {lower}")];
        let descendants = [format!("block descendants {lower}")];
        let host = [format!("block host {lower}")];
        prop_assert_eq!(read(&format!("||{name}^")), &subtree);
        prop_assert_eq!(read(&format!("||{name}")), &subtree);
        prop_assert_eq!(read(&format!("||{name}^$dnsrewrite=ad-block.dns.adguard.com")), &subtree);
        prop_assert_eq!(read(&format!("*.{name}")), &descendants);
        prop_assert_eq!(read(&format!("address=/{name}/#")), &subtree);
        prop_assert_eq!(read(&format!("server=/{name}/#")), [format!("exclude subtree {lower}")]);
        prop_assert_eq!(read(&format!("local-zone: \"{name}.\" always_null")), &subtree);
        prop_assert_eq!(read(&format!("*.{name} CNAME .")), &descendants);
        prop_assert_eq!(read_as(&name, COVERING), &subtree);
        prop_assert_eq!(read(&name), &host);
        prop_assert_eq!(read(&format!("0.0.0.0 {name}")), &host);
        prop_assert_eq!(read(&format!("local-data: \"{name}. A 0.0.0.0\"")), &host);
        prop_assert_eq!(read(&format!("{name} CNAME .")), &host);
        prop_assert_eq!(read(&format!("@@||{name}^")), [format!("allow subtree {lower}")]);
    }

    #[test]
    fn no_other_rewrite_is_taken(name in any_name(), target in any_name()) {
        // a list must not choose the answer: only AdGuard's blocking page
        // is read, as a block
        prop_assume!(!target.eq_ignore_ascii_case("ad-block.dns.adguard.com"));
        prop_assert_eq!(read(&format!("||{name}^$dnsrewrite={target}")), ["skip rewrite"]);
        prop_assert_eq!(
            read(&format!("||{name}^$dnsrewrite=NOERROR;CNAME;{target}")),
            ["skip rewrite"]
        );
    }

    #[test]
    fn a_hosts_line_gives_a_rule_a_name(names in proptest::collection::vec(any_name(), 1..6)) {
        let line = format!("0.0.0.0 {}", names.join(" "));
        let expected: Vec<String> =
            names.iter().map(|name| format!("block host {}", name.to_ascii_lowercase())).collect();
        prop_assert_eq!(read(&line), expected);
    }
}

#[test]
fn type_options_are_never_silently_broadened() {
    for line in [
        "||ads.example^$dnstype=",
        "||ads.example^$dnstype=A|bad",
        "@@||ads.example^$dnstype=AAAA,dnstype=A",
        "||ads.example^$dnstype=~",
        "||ads.example^$dnstype=|TXT",
        "||ads.example^$dnstype=A,unknown",
    ] {
        assert_eq!(read(line), ["skip option"], "{line}");
    }
    for line in [
        "||*.example.org^$dnstype=~A|~AAAA",
        "*.example.org^$dnstype=~a|~aaaa",
    ] {
        let Some(Item::Rule(rule)) = parse_line(line.as_bytes(), USUAL).next() else {
            panic!("{line}")
        };
        assert_eq!(rule.scope, Scope::Descendants);
        assert!(!rule.types.contains(1));
        assert!(!rule.types.contains(28));
        assert!(rule.types.contains(5));
        assert!(rule.types.contains(65));
    }
}

#[test]
fn lowercase_is_borrowed_and_mixed_case_uses_only_the_scratch_prefix() {
    let mut scratch = [0xee; crate::MAX_NAME];
    let line = b"||ads.example^";
    let mut seen = 0_usize;
    crate::parse_line_into(line, USUAL, &mut scratch, |item| {
        let Item::Rule(rule) = item else {
            panic!("expected block")
        };
        assert!(core::ptr::eq(rule.name.as_ptr(), line[2..13].as_ptr()));
        seen = seen.saturating_add(1);
    });
    assert_eq!(seen, 1);
    assert_eq!(scratch, [0xee; crate::MAX_NAME]);
    crate::parse_line_into(b"||AdS.Example^", USUAL, &mut scratch, |item| {
        let Item::Rule(rule) = item else {
            panic!("expected block")
        };
        assert_eq!(rule.name, b"ads.example");
    });
    assert_eq!(&scratch[..11], b"ads.example");
    assert_eq!(scratch[11], 0xee);
}

proptest! {
    #[test]
    fn borrowed_and_owned_items_agree(line in proptest::collection::vec(any::<u8>(),0..128)) {
        for dialect in [USUAL,TOP_LEVEL] {
            let expected:Vec<_> = parse_line(&line,dialect).map(|item| item.map_name(|name|name.as_bytes().to_vec())).collect();
            let mut found = Vec::new();
            crate::parse_line_into(&line,dialect,&mut [0;crate::MAX_NAME],|item| found.push(item.map_name(<[u8]>::to_vec)));
            prop_assert_eq!(found,expected);
        }
    }
}
