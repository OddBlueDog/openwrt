//! The command line.

use std::path::PathBuf;

use mfdns_build::{Dialect, ListSpec, Role, TopLevel};
use mfdns_rules::Scope;
use mfdns_wire::RecordType;

/// How the program is used: printed when the arguments make no command.
pub(crate) const USAGE: &str = "\
usage: milkflint-dns build <index> [--protect <name>]... [--lists <file>] [--fetcher <program>] <list>...
       milkflint-dns build --dry-run [same options and lists]\n       milkflint-dns explain <index> <name> [<type>]
       milkflint-dns front --settings <file> --policies <file> --rules <file> --index <file>
                          --control <socket>

build reads the lists and writes the index of what they block.
  --dry-run  print counts without writing an index\n  <list>     <role>[,subtree][,tlds]:<name>=<source>
             role: block, or allow for an allowlist
             subtree: a bare name in the list covers what is under it
             tlds: the list may hold rules on whole top-level names
             source: a file, or https:// addresses tried in turn, between |
  --protect  a name no list may block, nor anything under it
  --lists    more <list>s, one a line: an address that holds a key stays
             off the command line, where every user can read it
  --fetcher  what fetches an address, called as uclient-fetch is;
             /bin/uclient-fetch if left out

explain says what the filter does with a lookup of <name>, and why.
  <type>     DNS type name (A, AAAA, HTTPS, etc.) or number, default A

front answers the devices' lookups (on the router, on Linux).
  --settings  the settings file the router's side writes
  --policies  who is filtered how, from the same side; no file is everyone
              alike
  --rules     your own rules, one a line; no file is no rules
  --index     the index to use, and where a new one is loaded from;
              no file is no index until one is loaded
  --control   the socket the router's side asks on
";

/// Where a list's bytes are.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Source {
    /// A file.
    File(PathBuf),
    /// Addresses to fetch it from, each tried in turn until one gives
    /// the whole list.
    Urls(Vec<String>),
}

/// A list on the command line: how it is read and where its bytes are.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct ListArg {
    pub(crate) spec: ListSpec,
    pub(crate) source: Source,
}

/// Where the front's files are: each one named, none built in.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct FrontFiles {
    /// The settings, as the router's side writes them.
    pub(crate) settings: PathBuf,
    /// Who is filtered how, as the router's side writes it.
    pub(crate) policies: PathBuf,
    /// The user's own rules.
    pub(crate) rules: PathBuf,
    /// The index.
    pub(crate) index: PathBuf,
    /// The control socket.
    pub(crate) control: PathBuf,
}

/// What the program was asked to do.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Command {
    /// Build an index from lists.
    Build {
        /// Where the index is written, or None for a count-only trial.
        index: Option<PathBuf>,
        /// Names no list may block, beside the built-in ones.
        protect: Vec<String>,
        lists: Vec<ListArg>,
        /// A file of more lists, one a line.
        lists_file: Option<PathBuf>,
        /// What fetches an address, if not `uclient-fetch`.
        fetcher: Option<PathBuf>,
    },
    /// Say what is done with a lookup.
    Explain {
        /// The index to look into.
        index: PathBuf,
        /// The name asked about, as typed.
        name: String,
        kind: RecordType,
    },
    /// Answer devices' lookups.
    Front(FrontFiles),
}

/// The arguments make no command; what is wrong with them.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Usage(pub(crate) String);

fn usage<T>(what: impl Into<String>) -> Result<T, Usage> {
    Err(Usage(what.into()))
}

/// Reads `<role>[,subtree][,tlds]:<name>=<source>`. What is said of a
/// list it refuses never repeats its source, which may hold a key.
pub(crate) fn list(argument: &str) -> Result<ListArg, Usage> {
    let parts = argument
        .split_once(':')
        .and_then(|(how, rest)| Some((how, rest.split_once('=')?)));
    let Some((how, (name, file))) = parts else {
        return usage("a list is <role>[,subtree][,tlds]:<name>=<source>");
    };
    // the part before the source, to say which list is meant
    let argument = argument
        .split_once('=')
        .map_or(argument, |(before, _)| before);
    let mut flags = how.split(',');
    let role = match flags.next() {
        Some("block") => Role::Block,
        Some("allow") => Role::Allow,
        _ => return usage(format!("{argument}: a list's role is block or allow")),
    };
    let mut dialect = Dialect {
        plain: Scope::Host,
        top_level: TopLevel::Refuse,
    };
    for flag in flags {
        match flag {
            "subtree" => dialect.plain = Scope::Subtree,
            "tlds" => dialect.top_level = TopLevel::Allow,
            other => return usage(format!("{argument}: {other} is neither subtree nor tlds")),
        }
    }
    if name.is_empty() || file.is_empty() {
        return usage(format!("{argument}: a list needs a name and a source"));
    }
    // an address of any kind is fetched, and only https:// is
    let source = if file.contains("://") {
        let urls: Vec<String> = file.split('|').map(str::to_owned).collect();
        if !urls
            .iter()
            .all(|url| url.len() > "https://".len() && url.starts_with("https://"))
        {
            return usage(format!("{argument}: each address is https://"));
        }
        Source::Urls(urls)
    } else {
        Source::File(PathBuf::from(file))
    };
    Ok(ListArg {
        spec: ListSpec {
            name: name.to_owned(),
            role,
            dialect,
        },
        source,
    })
}

/// Accepts the same names as `$dnstype`, or a wire type number.
fn kind(argument: &str) -> Result<RecordType, Usage> {
    mfdns_rules::Types::wire_code(argument.as_bytes())
        .or_else(|| argument.parse().ok().filter(|code| *code != 0))
        .map(RecordType)
        .ok_or_else(|| {
            Usage(format!(
                "{argument}: expected a DNS type name or a number from 1 to 65535"
            ))
        })
}

/// Reads the front's `--option <file>` pairs, each exactly once, in any
/// order.
fn front<'a>(mut rest: impl Iterator<Item = &'a str>) -> Result<FrontFiles, Usage> {
    const OPTIONS: [&str; 5] = [
        "--settings",
        "--policies",
        "--rules",
        "--index",
        "--control",
    ];
    let mut given: [Option<PathBuf>; 5] = Default::default();
    while let Some(option) = rest.next() {
        let Some(slot) = OPTIONS
            .iter()
            .position(|known| *known == option)
            .and_then(|at| given.get_mut(at))
        else {
            return usage(format!(
                "front: {option} is not one of {}",
                OPTIONS.join(", ")
            ));
        };
        if slot.is_some() {
            return usage(format!("front: {option} is given twice"));
        }
        let Some(file) = rest.next() else {
            return usage(format!("front: {option} needs a file"));
        };
        *slot = Some(PathBuf::from(file));
    }
    let missing: Vec<&str> = OPTIONS
        .iter()
        .zip(&given)
        .filter(|(_, file)| file.is_none())
        .map(|(option, _)| *option)
        .collect();
    if let [
        Some(settings),
        Some(policies),
        Some(rules),
        Some(index),
        Some(control),
    ] = given
    {
        Ok(FrontFiles {
            settings,
            policies,
            rules,
            index,
            control,
        })
    } else {
        usage(format!("front: {} missing", missing.join(", ")))
    }
}

/// Reads the arguments after the program's name.
pub(crate) fn parse(arguments: &[String]) -> Result<Command, Usage> {
    let mut rest = arguments.iter().map(String::as_str);
    match rest.next() {
        Some("build") => {
            let Some(index) = rest.next() else {
                return usage("build: which file is the index to be written to?");
            };
            let mut protect = Vec::new();
            let mut lists = Vec::new();
            let (mut lists_file, mut fetcher) = (None, None);
            while let Some(argument) = rest.next() {
                match argument {
                    "--protect" => {
                        let Some(name) = rest.next() else {
                            return usage("--protect: which name?");
                        };
                        protect.push(name.to_owned());
                    }
                    "--lists" | "--fetcher" => {
                        let Some(file) = rest.next() else {
                            return usage(format!("{argument}: which file?"));
                        };
                        let slot = if argument == "--lists" {
                            &mut lists_file
                        } else {
                            &mut fetcher
                        };
                        if slot.replace(PathBuf::from(file)).is_some() {
                            return usage(format!("{argument} is given twice"));
                        }
                    }
                    _ => lists.push(list(argument)?),
                }
            }
            Ok(Command::Build {
                index: (index != "--dry-run").then(|| PathBuf::from(index)),
                protect,
                lists,
                lists_file,
                fetcher,
            })
        }
        Some("explain") => {
            let (Some(index), Some(name)) = (rest.next(), rest.next()) else {
                return usage("explain: which index, and which name?");
            };
            let kind = rest.next().map_or(Ok(RecordType::A), kind)?;
            if let Some(extra) = rest.next() {
                return usage(format!("explain: {extra} is one argument too many"));
            }
            Ok(Command::Explain {
                index: PathBuf::from(index),
                name: name.to_owned(),
                kind,
            })
        }
        Some("front") => front(rest).map(Command::Front),
        Some(other) => usage(format!("{other}: not a command")),
        None => usage("which command?"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(arguments: &[&str]) -> Result<Command, String> {
        let owned: Vec<String> = arguments
            .iter()
            .map(|argument| (*argument).to_owned())
            .collect();
        parse(&owned).map_err(|Usage(what)| what)
    }

    fn list_of(name: &str, role: Role, plain: Scope, top_level: TopLevel, file: &str) -> ListArg {
        let spec = ListSpec {
            name: name.to_owned(),
            role,
            dialect: Dialect { plain, top_level },
        };
        ListArg {
            spec,
            source: Source::File(PathBuf::from(file)),
        }
    }

    #[test]
    fn a_build_with_every_kind_of_list() {
        let command = parsed(&[
            "build",
            "/tmp/index",
            "block:ads=/tmp/ads.txt",
            "--protect",
            "lan",
            "block,subtree:names=names.txt",
            "block,tlds,subtree:tlds=a=b.txt",
            "allow:mine=/etc/mine",
            "--protect",
            "router.lan",
            "--lists",
            "/var/run/job",
            "block:far=https://a.example/l.txt|https://b.example/l.txt?key=k",
            "--fetcher",
            "/tmp/fake-fetch",
        ]);
        let lists = vec![
            list_of(
                "ads",
                Role::Block,
                Scope::Host,
                TopLevel::Refuse,
                "/tmp/ads.txt",
            ),
            list_of(
                "names",
                Role::Block,
                Scope::Subtree,
                TopLevel::Refuse,
                "names.txt",
            ),
            // only the first `=` parts the name from the file
            list_of(
                "tlds",
                Role::Block,
                Scope::Subtree,
                TopLevel::Allow,
                "a=b.txt",
            ),
            list_of(
                "mine",
                Role::Allow,
                Scope::Host,
                TopLevel::Refuse,
                "/etc/mine",
            ),
            // addresses, the second its mirror
            ListArg {
                source: Source::Urls(vec![
                    "https://a.example/l.txt".to_owned(),
                    "https://b.example/l.txt?key=k".to_owned(),
                ]),
                ..list_of("far", Role::Block, Scope::Host, TopLevel::Refuse, "")
            },
        ];
        let protect = vec!["lan".to_owned(), "router.lan".to_owned()];
        assert_eq!(
            command,
            Ok(Command::Build {
                index: Some(PathBuf::from("/tmp/index")),
                protect,
                lists,
                lists_file: Some(PathBuf::from("/var/run/job")),
                fetcher: Some(PathBuf::from("/tmp/fake-fetch")),
            })
        );
        // no lists at all is an index of nothing
        assert_eq!(
            parsed(&["build", "out"]),
            Ok(Command::Build {
                index: Some(PathBuf::from("out")),
                protect: vec![],
                lists: vec![],
                lists_file: None,
                fetcher: None,
            })
        );
    }

    #[test]
    fn an_explain_with_and_without_a_type() {
        let explain = |kind| Command::Explain {
            index: PathBuf::from("index"),
            name: "Example.com".to_owned(),
            kind,
        };
        assert_eq!(
            parsed(&["explain", "index", "Example.com"]),
            Ok(explain(RecordType::A))
        );
        assert_eq!(
            parsed(&["explain", "index", "Example.com", "a"]),
            Ok(explain(RecordType::A))
        );
        assert_eq!(
            parsed(&["explain", "index", "Example.com", "HTTPS"]),
            Ok(explain(RecordType(65)))
        );
        assert_eq!(
            parsed(&["explain", "index", "Example.com", "AAAA"]),
            Ok(explain(RecordType::AAAA))
        );
        assert_eq!(
            parsed(&["explain", "index", "Example.com", "65"]),
            Ok(explain(RecordType(65)))
        );
        assert_eq!(
            parsed(&["explain", "index", "Example.com", "65535"]),
            Ok(explain(RecordType(65535)))
        );
    }

    #[test]
    fn the_fronts_files_in_any_order() {
        let files = FrontFiles {
            settings: PathBuf::from("/var/run/s"),
            policies: PathBuf::from("/var/run/p"),
            rules: PathBuf::from("/etc/rules"),
            index: PathBuf::from("/tmp/index"),
            control: PathBuf::from("/var/run/c.sock"),
        };
        assert_eq!(
            parsed(&[
                "front",
                "--settings",
                "/var/run/s",
                "--policies",
                "/var/run/p",
                "--rules",
                "/etc/rules",
                "--index",
                "/tmp/index",
                "--control",
                "/var/run/c.sock",
            ]),
            Ok(Command::Front(files))
        );
        let reordered = parsed(&[
            "front",
            "--control",
            "c",
            "--index",
            "i",
            "--rules",
            "r",
            "--settings",
            "s",
            "--policies",
            "p",
        ]);
        assert_eq!(
            reordered,
            Ok(Command::Front(FrontFiles {
                settings: PathBuf::from("s"),
                policies: PathBuf::from("p"),
                rules: PathBuf::from("r"),
                index: PathBuf::from("i"),
                control: PathBuf::from("c"),
            }))
        );
    }

    #[test]
    fn what_makes_no_front() {
        let cases: [(&[&str], &str); 5] = [
            (
                &["front"],
                "front: --settings, --policies, --rules, --index, --control missing",
            ),
            (
                &["front", "--settings", "s", "--index", "i"],
                "front: --policies, --rules, --control missing",
            ),
            (
                &["front", "--settings", "s", "--settings", "t"],
                "front: --settings is given twice",
            ),
            (&["front", "--rules"], "front: --rules needs a file"),
            (
                &["front", "--port", "53"],
                "front: --port is not one of --settings, --policies, --rules, --index, --control",
            ),
        ];
        for (arguments, expected) in cases {
            assert_eq!(parsed(arguments), Err(expected.to_owned()), "{arguments:?}");
        }
    }

    #[test]
    fn what_makes_no_command() {
        let cases: [(&[&str], &str); 21] = [
            (&[], "which command?"),
            (&["serve"], "serve: not a command"),
            (
                &["build"],
                "build: which file is the index to be written to?",
            ),
            (&["build", "out", "--protect"], "--protect: which name?"),
            (&["build", "out", "--lists"], "--lists: which file?"),
            (
                &["build", "out", "--fetcher", "a", "--fetcher", "b"],
                "--fetcher is given twice",
            ),
            (
                &["build", "out", "ads.txt"],
                "a list is <role>[,subtree][,tlds]:<name>=<source>",
            ),
            (
                &["build", "out", "block:ads"],
                "a list is <role>[,subtree][,tlds]:<name>=<source>",
            ),
            // what is said of a list never repeats its source
            (
                &["build", "out", "deny:ads=https://x.example/?key=secret"],
                "deny:ads: a list's role is block or allow",
            ),
            (
                &["build", "out", ":ads=f"],
                ":ads: a list's role is block or allow",
            ),
            (
                &["build", "out", "block,wide:ads=f"],
                "block,wide:ads: wide is neither subtree nor tlds",
            ),
            (
                &["build", "out", "block:=f"],
                "block:: a list needs a name and a source",
            ),
            (
                &["build", "out", "block:ads="],
                "block:ads: a list needs a name and a source",
            ),
            (
                &["build", "out", "block:ads=https://"],
                "block:ads: each address is https://",
            ),
            (
                &[
                    "build",
                    "out",
                    "block:ads=https://a.example/|http://b.example/",
                ],
                "block:ads: each address is https://",
            ),
            (
                &["build", "out", "block:ads=https://a.example/|"],
                "block:ads: each address is https://",
            ),
            (
                &["explain", "index"],
                "explain: which index, and which name?",
            ),
            (
                &["explain", "index", "x", "UNKNOWN"],
                "UNKNOWN: expected a DNS type name or a number from 1 to 65535",
            ),
            (
                &["explain", "index", "x", "0"],
                "0: expected a DNS type name or a number from 1 to 65535",
            ),
            (
                &["explain", "index", "x", "a", "b"],
                "explain: b is one argument too many",
            ),
            (&["front", "--rules"], "front: --rules needs a file"),
        ];
        for (arguments, expected) in cases {
            assert_eq!(parsed(arguments), Err(expected.to_owned()), "{arguments:?}");
        }
        assert_eq!(
            parsed(&["explain", "index", "x", "65536"]),
            Err("65536: expected a DNS type name or a number from 1 to 65535".to_owned())
        );
    }
}
