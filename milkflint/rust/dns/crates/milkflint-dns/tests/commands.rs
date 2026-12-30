//! The executable itself, run the way a script or a person runs it.

#![cfg(test)]
#![expect(
    clippy::disallowed_methods,
    reason = "the test writes the list files the commands read, and damages an index"
)]
#![expect(
    clippy::shadow_unrelated,
    reason = "a test goes through its cases one after another under the same names"
)]

use std::path::PathBuf;
use std::process::Command;

// the package's own dependencies, which this test has no use for
use mfdns_build as _;
use mfdns_fetch as _;
use mfdns_index as _;
use mfdns_policy as _;
use mfdns_rules as _;
use mfdns_sys as _;
use mfdns_wire as _;
use simple_dns as _;
#[cfg(target_os = "linux")]
use {mfdns_ctl as _, mfdns_front as _, mfdns_stats as _};

const ADS: &str = "! Title: ads\n||tracker.net^\n||ads.example.com^\n@@||cdn.tracker.net^\n\
                   ||allowed.example^\n||printer.lan^\n||bad*.example^\n";
const MALWARE: &str = "||Tracker.NET^\n";
const MINE: &str = "allowed.example\n";

/// A file of this test's own in the build's temporary directory.
fn scratch(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("milkflint-dns-{name}"))
}

/// Runs the program: its exit status, what it printed, and what it said
/// went wrong.
fn run(arguments: &[&str]) -> (i32, String, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_milkflint-dns"))
        .args(arguments)
        .output()
        .unwrap();
    let text = |bytes: Vec<u8>| String::from_utf8(bytes).unwrap();
    (
        output.status.code().unwrap(),
        text(output.stdout),
        text(output.stderr),
    )
}

/// Builds the three lists into `index` and returns what `build` printed.
fn build(index: &str) -> String {
    let files = [("ads", ADS), ("malware", MALWARE), ("mine", MINE)].map(|(name, text)| {
        let file = scratch(&format!("{index}-{name}.txt"));
        std::fs::write(&file, text).unwrap();
        file.display().to_string()
    });
    let [ads, malware, mine] = files.map(|file| file);
    let index_file = scratch(index).display().to_string();
    let (status, printed, errors) = run(&[
        "build",
        &index_file,
        "--protect",
        "lan",
        &format!("block:ads={ads}"),
        &format!("block:malware={malware}"),
        &format!("allow:mine={mine}"),
    ]);
    assert_eq!((status, errors.as_str()), (0, ""), "{printed}");
    printed
}

/// The value of `key=` on a line of `key=value` fields.
fn field<'a>(line: &'a str, key: &str) -> &'a str {
    line.split(' ')
        .find_map(|pair| pair.strip_prefix(key)?.strip_prefix('='))
        .unwrap()
}

#[test]
fn build_reports_each_list_and_the_index() {
    let printed = build("report");
    let lines: Vec<&str> = printed.lines().collect();
    let [ads, skipped, malware, mine, index] = lines.as_slice() else {
        panic!("five lines, not:\n{printed}");
    };
    assert_eq!(
        *ads,
        "list name=ads source=file lines=7 rules=3 exceptions=1 disabled=0 protected=1 over-limit=0 not-taken=2"
    );
    assert_eq!(*skipped, "skipped name=ads reason=inner-wildcard count=1");
    assert_eq!(
        *malware,
        "list name=malware source=file lines=1 rules=1 exceptions=0 disabled=0 protected=0 over-limit=0 not-taken=0"
    );
    assert_eq!(
        *mine,
        "list name=mine source=file lines=1 rules=1 exceptions=0 disabled=0 protected=0 over-limit=0 not-taken=0"
    );
    // tracker.net, ads.example.com and allowed.example, example.com and cdn.tracker.net
    assert!(index.starts_with("index file="), "{index}");
    assert_eq!(
        (
            field(index, "lists"),
            field(index, "rules"),
            field(index, "entries")
        ),
        ("3", "3", "5")
    );
    let written = std::fs::read(scratch("report")).unwrap();
    assert_eq!(field(index, "bytes"), written.len().to_string());
    assert_eq!(field(index, "checksum").len(), 16);
    assert!(field(index, "peak").parse::<usize>().unwrap() >= written.len());
}

#[test]
fn every_build_has_a_key_of_its_own() {
    let first = build("key-one");
    let second = build("key-two");
    let checksum = |printed: &str| field(printed.lines().last().unwrap(), "checksum").to_owned();
    assert_ne!(checksum(&first), checksum(&second));
    let (one, two) = (
        std::fs::read(scratch("key-one")).unwrap(),
        std::fs::read(scratch("key-two")).unwrap(),
    );
    assert_eq!(one.len(), two.len());
    // the 16 bytes of the key, in the header, are what differ first
    assert_eq!(one[..32], two[..32]);
    assert_ne!(one[32..48], two[32..48]);
}

/// A stand-in for `uclient-fetch`: serves `served` for addresses on
/// `good.example` (as gzip for `/gz`), a web page for `portal.example`,
/// and fails for anything else, as an unreachable host does.
fn fetcher(served: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let list = scratch("served.txt");
    std::fs::write(&list, served).unwrap();
    let path = scratch("fetcher");
    let script = format!(
        "#!/bin/sh\n\
         for url; do :; done\n\
         case \"$url\" in\n\
         https://good.example/gz*) gzip -c '{list}' ;;\n\
         https://good.example/*) cat '{list}' ;;\n\
         https://portal.example/*) echo '<html>sign in</html>' ;;\n\
         *) exit 4 ;;\n\
         esac\n",
        list = list.display()
    );
    std::fs::write(&path, script).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

#[test]
fn build_fetches_addresses_in_turn_and_says_which_gave_each_list() {
    let fake = fetcher("||ads.example.com^\n||tracker.net^\n");
    let index = scratch("fetched").display().to_string();
    // from a file of lists, so the addresses (one holds a key) are never
    // on the command line
    let job = scratch("fetched-job");
    std::fs::write(
        &job,
        "# the job\n\
         block:mirrored=https://down.example/l?key=s3cret|https://good.example/l\n\
         \n\
         block:packed=https://good.example/gz\n\
         block:portal=https://portal.example/l\n\
         block:gone=https://down.example/a|https://down.example/b\n",
    )
    .unwrap();
    let (status, printed, errors) = run(&[
        "build",
        &index,
        "--fetcher",
        &fake.display().to_string(),
        "--lists",
        &job.display().to_string(),
    ]);
    assert_eq!((status, errors.as_str()), (0, ""), "{printed}");
    let lines: Vec<&str> = printed.lines().collect();
    assert!(
        lines[0].starts_with("list name=mirrored source=2 lines=2 rules=2 "),
        "{printed}"
    );
    assert!(
        lines[1].starts_with("list name=packed source=1 lines=2 rules=2 "),
        "{printed}"
    );
    assert_eq!(lines[2], "list name=portal failed=html");
    assert_eq!(lines[3], "list name=gone failed=network");
    assert!(lines[4].starts_with("index file="), "{printed}");
    // the two lists that came, merged; the two that did not, left out
    assert_eq!(field(lines[4], "lists"), "4");
    assert_eq!(field(lines[4], "rules"), "2");
    // and no address is ever repeated
    assert!(!printed.contains("https://"), "{printed}");

    // a line of the file that is no list stops the build, naming no address
    std::fs::write(&job, "block:x=http://plain.example/?key=s3cret\n").unwrap();
    let (status, printed, errors) = run(&["build", &index, "--lists", &job.display().to_string()]);
    assert_eq!((status, printed.as_str()), (1, ""));
    assert_eq!(
        errors,
        "milkflint-dns: in the file of lists: block:x: each address is https://\n"
    );
}

#[test]
fn explain_says_what_is_done_and_why() {
    let _: String = build("explain");
    let index = scratch("explain").display().to_string();
    let cases: [(&[&str], &str); 9] = [
        (
            &["X.Tracker.net"],
            "X.Tracker.net. type 1: blocked by ads, malware on tracker.net; answered here with the null \
             address",
        ),
        (
            &["cdn.tracker.net", "aaaa"],
            "cdn.tracker.net. type 28: allowed by ads on cdn.tracker.net; passed to the resolver",
        ),
        (
            &["www.ads.example.com.", "65"],
            "www.ads.example.com. type 65: blocked by ads on ads.example.com; answered here with no \
             records",
        ),
        (
            &["allowed.example"],
            "allowed.example. type 1: allowed by mine on allowed.example; passed to the resolver",
        ),
        (
            &["example.org"],
            "example.org. type 1: not listed; passed to the resolver, and the CNAME targets of its answer \
             checked",
        ),
        // the list has it, and it is under a protected name
        (
            &["printer.lan"],
            "printer.lan. type 1: not listed; passed to the resolver, and the CNAME targets of its answer \
             checked",
        ),
        (
            &["mask.icloud.com"],
            "mask.icloud.com. type 1: special (PrivateRelay); answered here: no such name",
        ),
        (
            &["tracker.net", "255"],
            "tracker.net. type 255: special (Any); answered here with the one record a query for ANY gets",
        ),
        (
            &["_dns.resolver.arpa", "64"],
            "_dns.resolver.arpa. type 64: special (Discovery); answered here with no records",
        ),
    ];
    for (asked, expected) in cases {
        let arguments = [&["explain", index.as_str()], asked].concat();
        assert_eq!(
            run(&arguments),
            (0, format!("{expected}\n"), String::new()),
            "{asked:?}"
        );
    }
}

#[test]
fn a_wrong_command_line_prints_the_usage() {
    for arguments in [
        &[][..],
        &["serve"],
        &["build"],
        &["explain", "index"],
        &["build", "out", "ads.txt"],
    ] {
        let (status, printed, errors) = run(arguments);
        assert_eq!((status, printed.as_str()), (2, ""), "{arguments:?}");
        assert!(errors.starts_with("milkflint-dns: "), "{errors}");
        assert!(
            errors.contains("usage: milkflint-dns build <index>"),
            "{errors}"
        );
    }
    let (_, _, errors) = run(&["serve"]);
    assert!(
        errors.starts_with("milkflint-dns: serve: not a command\n\nusage:"),
        "{errors}"
    );
}

#[test]
fn what_cannot_be_done_fails_and_says_why() {
    let index = scratch("never-written").display().to_string();
    let missing = scratch("no-such-list.txt").display().to_string();

    // a list's name too long for an index
    let long = "x".repeat(256);
    let (status, _, errors) = run(&["build", &index, &format!("block:{long}={missing}")]);
    assert_eq!(status, 1);
    assert_eq!(
        errors,
        "milkflint-dns: list 0: a list's name is 1 to 255 bytes\n"
    );
    assert!(std::fs::read(scratch("never-written")).is_err());
    let (status, _, errors) = run(&["build", &index, "--protect", "Lan"]);
    assert_eq!(
        (status, errors.as_str()),
        (1, "milkflint-dns: \"Lan\" is not a lower-case host name\n")
    );

    // an index with one bit wrong is not looked into
    let _: String = build("damaged");
    let file = scratch("damaged");
    let mut bytes = std::fs::read(&file).unwrap();
    bytes[70] ^= 1;
    std::fs::write(&file, &bytes).unwrap();
    let damaged = file.display().to_string();
    let (status, printed, errors) = run(&["explain", &damaged, "tracker.net"]);
    assert_eq!((status, printed.as_str()), (1, ""));
    assert_eq!(
        errors,
        "milkflint-dns: not an index that can be used: the checksum does not match\n"
    );
    let (status, _, errors) = run(&["explain", &missing, "tracker.net"]);
    assert_eq!(status, 1);
    assert!(
        errors.starts_with(&format!("milkflint-dns: {missing}: ")),
        "{errors}"
    );

    // and what is typed must be a name
    let _: String = build("names");
    let good = scratch("names").display().to_string();
    let (status, _, errors) = run(&["explain", &good, "a..b"]);
    assert_eq!(status, 1);
    assert_eq!(
        errors,
        "milkflint-dns: not a domain name: an empty label or one of more than 63 octets\n"
    );
}

/// An upgrade from a version that did not keep a pasted list's text leaves
/// the list turned on and its file gone: the others are built all the same.
#[test]
fn a_list_whose_file_cannot_be_read_is_left_out_alone() {
    let index = scratch("one-gone").display().to_string();
    let gone = scratch("no-such-list.txt").display().to_string();
    // a folder opens, and fails when it is read
    let folder = env!("CARGO_TARGET_TMPDIR");
    let there = scratch("one-there.txt");
    std::fs::write(&there, MALWARE).unwrap();
    let (status, printed, errors) = run(&[
        "build",
        &index,
        &format!("block:gone={gone}"),
        &format!("allow:folder={folder}"),
        &format!("block:there={}", there.display()),
    ]);
    assert_eq!((status, errors.as_str()), (0, ""), "{printed}");
    let lines: Vec<&str> = printed.lines().collect();
    assert_eq!(lines[0], "list name=gone failed=unreadable");
    assert_eq!(lines[1], "list name=folder failed=unreadable");
    assert!(lines[2].starts_with("list name=there source=file lines=1 rules=1 "));
    assert_eq!(field(lines[3], "rules"), "1");
    let (_, verdict, _) = run(&["explain", &index, "tracker.net"]);
    assert!(verdict.contains("by there on tracker.net"), "{verdict}");
}

#[test]
fn the_cli_reports_a_capped_list_and_installs_none_of_its_rules() {
    let path = scratch("capped.txt");
    let index = scratch("capped.idx");
    let text = "||wide.example^\n".to_owned() + &"@@||except.wide.example^\n".repeat(16_385);
    std::fs::write(&path, text).unwrap();
    let (status, printed, errors) = run(&[
        "build",
        index.to_str().unwrap(),
        &format!("block:partial={}", path.display()),
    ]);
    assert_eq!(status, 0, "{errors}");
    assert!(printed.contains("list name=partial failed=rule-limit"));
    let (_, verdict, _) = run(&["explain", index.to_str().unwrap(), "wide.example"]);
    assert!(verdict.contains("not listed"), "{verdict}");
}

#[test]
fn trial_counts_the_same_rules_and_skips_without_a_file() {
    let source = scratch("trial-list");
    std::fs::write(&source, ADS).unwrap();
    let list = format!("block:ads={}", source.display());
    let index = scratch("trial-output");
    let (status, trial, errors) = run(&["build", "--dry-run", "--protect", "lan", &list]);
    assert_eq!((status, errors.as_str()), (0, ""));
    let (_, full, _) = run(&["build", index.to_str().unwrap(), "--protect", "lan", &list]);
    assert_eq!(
        trial.lines().take(2).collect::<Vec<_>>(),
        full.lines().take(2).collect::<Vec<_>>()
    );
    let summary = trial.lines().last().unwrap();
    for key in ["lists", "rules", "entries"] {
        assert_eq!(
            field(summary, key),
            field(full.lines().last().unwrap(), key)
        );
    }
    assert_eq!(field(summary, "bytes"), "0");
    assert_eq!(field(summary, "checksum"), "none");
}
