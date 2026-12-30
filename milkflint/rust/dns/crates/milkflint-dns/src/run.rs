//! The commands: each wires the blocks together and prints what came out.

use core::fmt;
use std::io::Write;
use std::path::{Path, PathBuf};

use mfdns_build::{BuildError, Builder, Limits, ListReport, Skip};
use mfdns_fetch::{Failure as FetchFailure, Fetcher, Uclient};
use mfdns_index::{Exact, Index, IndexError, ListSet, SipKey};
use mfdns_policy::{
    Action, Apps, BlockedWith, Cause, Decision, Filtering, Match, Mode, PROTECTED, Policy, Profile,
    Profiles, Screen, Settings, Switch, Through, Verdict,
};
use mfdns_sys::clock::Clock;
use mfdns_wire::{Answer, Authority, Name, NameError, Rcode, RecordType, Reply, Ttl};

use crate::args::{Command, ListArg, Source, Usage};

/// The largest index `explain` reads, or the front maps: several times
/// that of the largest selection the filter is sized for.
pub(crate) const INDEX_LIMIT: u64 = 256 * 1024 * 1024;

/// Why a command did not finish.
#[derive(Debug)]
pub(crate) enum Failure {
    System(mfdns_sys::Error),
    Build(BuildError),
    /// The file is not an index.
    Index(IndexError),
    /// What was typed is not a domain name.
    Name(NameError),
    /// The output could not be written.
    Output(std::io::Error),
    /// A line of the file of lists is not a list.
    Lists(Usage),
    /// The front's settings or rules cannot be used.
    #[cfg(target_os = "linux")]
    Front(crate::front::Unusable),
    /// The front runs on Linux, and this is not.
    #[cfg(not(target_os = "linux"))]
    NotHere,
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::System(error) => write!(f, "{error}"),
            Self::Build(error) => write!(f, "{error}"),
            Self::Index(error) => write!(f, "not an index that can be used: {error}"),
            Self::Name(error) => write!(f, "not a domain name: {error}"),
            Self::Output(error) => write!(f, "writing the output: {error}"),
            Self::Lists(Usage(what)) => write!(f, "in the file of lists: {what}"),
            #[cfg(target_os = "linux")]
            Self::Front(error) => write!(f, "{error}"),
            #[cfg(not(target_os = "linux"))]
            Self::NotHere => f.write_str("the front runs on Linux alone"),
        }
    }
}

impl From<mfdns_sys::Error> for Failure {
    fn from(error: mfdns_sys::Error) -> Self {
        Self::System(error)
    }
}

impl From<BuildError> for Failure {
    fn from(error: BuildError) -> Self {
        Self::Build(error)
    }
}

impl From<std::io::Error> for Failure {
    fn from(error: std::io::Error) -> Self {
        Self::Output(error)
    }
}

/// The program that fetches a list's address when none is named.
const FETCHER: &str = "/bin/uclient-fetch";

/// The longest file of lists read.
const LISTS_LIMIT: u64 = 1024 * 1024;

/// Runs `command`, writing what it has to say to `out`.
pub(crate) fn run(command: Command, out: &mut dyn Write) -> Result<(), Failure> {
    match command {
        Command::Build {
            index,
            protect,
            mut lists,
            lists_file,
            fetcher,
        } => {
            if let Some(file) = lists_file {
                lists.extend(read_lists(&file)?);
            }
            let fetcher = fetcher.unwrap_or_else(|| PathBuf::from(FETCHER));
            build(index.as_deref(), &protect, &lists, &fetcher, out)
        }
        Command::Explain { index, name, kind } => explain(&index, &name, kind, out),
        #[cfg(target_os = "linux")]
        Command::Front(files) => crate::front::serve::run(&files),
        #[cfg(not(target_os = "linux"))]
        Command::Front(_) => Err(Failure::NotHere),
    }
}

/// The lists of a file of them, one a line; blank lines and lines that
/// start with `#` say nothing.
fn read_lists(file: &Path) -> Result<Vec<ListArg>, Failure> {
    let text = mfdns_sys::file::read(file, LISTS_LIMIT)?;
    let text = String::from_utf8(text).map_err(|_| Failure::Lists(Usage("not text".to_owned())))?;
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| crate::args::list(line).map_err(Failure::Lists))
        .collect()
}

/// One line a list, of `key=value` fields, and one more for each reason
/// that names were left out: made to be read by a script as well. `source`
/// says where its bytes came from: `file`, or the number of the address
/// that gave them, from 1.
fn print_list(
    name: &str,
    source: &str,
    report: Option<&ListReport>,
    out: &mut dyn Write,
) -> Result<(), Failure> {
    let Some(report) = report else {
        writeln!(out, "list name={name} failed=rule-limit")?;
        return Ok(());
    };
    writeln!(
        out,
        "list name={name} source={source} lines={} rules={} exceptions={} disabled={} \
         protected={} over-limit={} not-taken={}",
        report.lines,
        report.rules,
        report.exceptions,
        report.disabled,
        report.protected,
        report.over_limit,
        report.not_taken(),
    )?;
    for skip in Skip::ALL {
        let count = report.skipped.get(skip.index()).copied().unwrap_or(0);
        if count > 0 {
            writeln!(
                out,
                "skipped name={name} reason={} count={count}",
                skip.as_str()
            )?;
        }
    }
    Ok(())
}

fn build(
    index: Option<&Path>,
    protect: &[String],
    lists: &[ListArg],
    fetcher: &Path,
    out: &mut dyn Write,
) -> Result<(), Failure> {
    // the key is made anew for every build, from the system's random source
    let key = SipKey::new(mfdns_sys::random_u64()?, mfdns_sys::random_u64()?);
    let protected: Vec<&str> = PROTECTED
        .iter()
        .copied()
        .chain(protect.iter().map(String::as_str))
        .collect();
    let specs = lists.iter().map(|list| list.spec.clone()).collect();
    let mut builder = Builder::new(key, specs, &protected, Limits::DEFAULT)?;
    let clock = Clock::start();
    let now = || clock.now();
    let mut uclient = Uclient::new(fetcher.to_path_buf(), mfdns_fetch::Limits::DEFAULT, &now);
    for (number, list) in lists.iter().enumerate() {
        let name = &list.spec.name;
        match &list.source {
            Source::File(file) => {
                let mut reader = builder.read(number)?;
                if mfdns_sys::file::read_in_pieces(file, |piece| reader.feed(piece)).is_ok() {
                    print_list(name, "file", reader.finish_complete().as_ref(), out)?;
                } else {
                    // left out as one whose addresses all failed: the
                    // others filter
                    writeln!(out, "list name={name} failed=unreadable")?;
                }
            }
            Source::Urls(urls) => {
                if let Some(failure) = fetch(&mut builder, number, urls, &mut uclient, out, name)? {
                    // the list is left out; whoever ran the build decides
                    // what that means for the index
                    writeln!(out, "list name={name} failed={}", failure.as_str())?;
                }
            }
        }
    }
    let Some(index) = index else {
        let report = builder.count_only()?;
        writeln!(
            out,
            "index file=--dry-run bytes=0 lists={} rules={} entries={} peak={} checksum=none",
            lists.len(),
            report.rules,
            report.entries,
            report.peak_bytes
        )?;
        return Ok(());
    };
    let built = mfdns_sys::file::write_atomically_with(
        index,
        |file| builder.finish_to(file).map_err(Failure::Build),
        |temporary, meta| {
            let mapped = mfdns_sys::mapped::Mapped::open(temporary, INDEX_LIMIT)?;
            let validated = Index::validate(mapped.bytes()).map_err(Failure::Index)?;
            if validated.checksum() != meta.checksum {
                return Err(Failure::Index(IndexError::Checksum));
            }
            Ok(())
        },
    )?;
    let checksum = built.checksum;
    writeln!(
        out,
        "index file={} bytes={} lists={} rules={} entries={} peak={} checksum={checksum:016x}",
        index.display(),
        built.bytes,
        lists.len(),
        built.report.rules,
        built.report.entries,
        built.report.peak_bytes,
    )?;
    Ok(())
}

/// Reads list `number` from the first of `urls` that gives the whole of
/// it, and prints its report; `Some` failure, the last address's, if none
/// did. What an address gave before it failed leaves no trace.
fn fetch(
    builder: &mut Builder,
    number: usize,
    urls: &[String],
    fetcher: &mut dyn Fetcher,
    out: &mut dyn Write,
    name: &str,
) -> Result<Option<FetchFailure>, Failure> {
    let mut last = None;
    for (tried, url) in urls.iter().enumerate() {
        let mut reader = builder.read(number)?;
        match fetcher.fetch(url, &mut |piece| reader.feed(piece)) {
            Ok(_) => {
                let source = tried.saturating_add(1).to_string();
                print_list(name, &source, reader.finish_complete().as_ref(), out)?;
                return Ok(None);
            }
            Err(failure) => last = Some(failure),
        }
    }
    Ok(last)
}

/// The settings a router starts with: what `explain` assumes.
const DEFAULTS: Settings<'static> = Settings {
    mode: Mode::Block,
    filtering: Filtering::On,
    blocked_with: BlockedWith::NullAddress,
    ttl: Ttl::from_secs(10),
    keep_browsers: Switch::On,
    private_relay_off: Switch::On,
    protected: &[],
};

fn explain(
    index: &Path,
    typed: &str,
    kind: RecordType,
    out: &mut dyn Write,
) -> Result<(), Failure> {
    let file = mfdns_sys::file::read(index, INDEX_LIMIT)?;
    let lists = Index::validate(&file).map_err(Failure::Index)?;
    let name = Name::from_text(typed.as_bytes()).map_err(Failure::Name)?;
    let policy = Policy {
        settings: DEFAULTS,
        own: Exact::EMPTY,
        index: Some(lists),
        profiles: Profiles::default(),
        apps: Apps::default(),
    };
    let decision = policy.examine(&name, kind, &Profile::EVERYONE);
    let explained = Explained {
        decision,
        name: &name,
        index: lists,
    };
    writeln!(out, "{name} type {}: {explained}", kind.0)?;
    Ok(())
}

/// A decision in words.
struct Explained<'a> {
    decision: Decision,
    name: &'a Name,
    index: Index<'a>,
}

impl Explained<'_> {
    /// Whose rule it was and where it matched: "by ads, malware on
    /// tracker.net".
    fn matched(&self, found: Match, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match found.cause {
            Cause::OwnRule => f.write_str("by your own rule")?,
            Cause::Lists(lists) => self.lists(lists, f)?,
            // the command has no apps: they are a device's, set while serving
            Cause::Apps(_) => f.write_str("by an app block")?,
        }
        f.write_str(" on ")?;
        // the rule's suffix: the last `labels` labels of the name asked
        let labels = self.name.labels().count();
        let skipped = labels.saturating_sub(usize::from(found.labels));
        let through = match found.through {
            Through::Name => "",
            Through::Alias => " (a CNAME target)",
        };
        for (position, label) in self.name.labels().skip(skipped).enumerate() {
            let dot = if position == 0 { "" } else { "." };
            write!(
                f,
                "{dot}{}",
                String::from_utf8_lossy(label).to_ascii_lowercase()
            )?;
        }
        f.write_str(through)
    }

    fn lists(&self, lists: ListSet, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("by ")?;
        for (position, list) in lists.iter().enumerate() {
            let comma = if position == 0 { "" } else { ", " };
            write!(f, "{comma}{}", self.index.list_name(list).unwrap_or("?"))?;
        }
        Ok(())
    }
}

/// An answer made here, in words.
const fn answered(reply: Reply) -> &'static str {
    match (reply.rcode, reply.answer, reply.authority) {
        (Rcode::NXDOMAIN, ..) => "answered here: no such name",
        (_, Answer::A(_) | Answer::Aaaa(_), _) => "answered here with the null address",
        (_, Answer::Hinfo, _) => "answered here with the one record a query for ANY gets",
        (_, Answer::Empty, Authority::Soa | Authority::Empty) => "answered here with no records",
    }
}

impl fmt::Display for Explained<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.decision.verdict {
            Verdict::Special(special) => write!(f, "special ({special:?})")?,
            Verdict::Blocked(found) => {
                f.write_str("blocked ")?;
                self.matched(found, f)?;
            }
            Verdict::Observed(found) => {
                f.write_str("would be blocked ")?;
                self.matched(found, f)?;
            }
            Verdict::Allowed(found) => {
                f.write_str("allowed ")?;
                self.matched(found, f)?;
            }
            Verdict::Unlisted => f.write_str("not listed")?,
            Verdict::Paused => f.write_str("not looked at: the filter is paused")?,
            // `explain` asks for no profile, so for no safe results
            Verdict::Rewritten(_) => f.write_str("asked for under another name")?,
        }
        f.write_str("; ")?;
        f.write_str(match self.decision.action {
            Action::Answer(reply) => answered(reply),
            Action::Forward(Screen::Aliases) => {
                "passed to the resolver, and the CNAME targets of its answer checked"
            }
            // no profile, no apps
            Action::Forward(Screen::Apps | Screen::Nothing) | Action::Rewrite(_) => {
                "passed to the resolver"
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use mfdns_sys::file::{remove, write_atomically};

    use super::*;

    /// An output that takes `0` writes, then no more.
    struct Full(usize);

    impl Write for Full {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0 = self
                .0
                .checked_sub(1)
                .ok_or(std::io::ErrorKind::StorageFull)?;
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// Wherever the output stops taking what is said, the command fails.
    #[test]
    fn an_output_that_is_full_is_a_failure() {
        let own = |name: &str| {
            std::env::temp_dir().join(format!("milkflint-dns-{}-{name}", std::process::id()))
        };
        let (list, index) = (own("list"), own("index"));
        write_atomically(&list, b"||ads.example^\n||bad*.example^\n").unwrap();
        let build = |to: Option<&PathBuf>| Command::Build {
            index: to.cloned(),
            protect: Vec::new(),
            lists: vec![crate::args::list(&format!("block:ads={}", list.display())).unwrap()],
            lists_file: None,
            fetcher: None,
        };
        let explain = || Command::Explain {
            index: index.clone(),
            name: "ads.example".to_owned(),
            kind: RecordType(1),
        };
        // (explain comes last: it reads the index the one before it made)
        let commands: [&dyn Fn() -> Command; 3] =
            [&|| build(None), &|| build(Some(&index)), &explain];
        for command in commands {
            let mut writes = 0;
            while let Err(failure) = run(command(), &mut Full(writes)) {
                let said = failure.to_string();
                assert!(said.starts_with("writing the output: "), "{said}");
                writes += 1;
            }
            assert!(writes > 3, "{writes}");
        }
        remove(&list).unwrap();
        remove(&index).unwrap();
    }

    /// What `explain` never meets on its own settings, in words all the
    /// same.
    #[test]
    fn every_verdict_has_its_words() {
        let builder = Builder::new(SipKey::new(1, 2), Vec::new(), &[], Limits::DEFAULT).unwrap();
        assert!(builder.report(0).is_none());
        let built = builder.finish().unwrap();
        let name = Name::from_text(b"www.example").unwrap();
        let said = |verdict, screen| {
            Explained {
                decision: Decision {
                    verdict,
                    action: Action::Forward(screen),
                },
                name: &name,
                index: Index::validate(&built.file).unwrap(),
            }
            .to_string()
        };
        let found = |cause, through| Match {
            cause,
            labels: 1,
            through,
        };
        let on = "passed to the resolver";
        let own = found(Cause::OwnRule, Through::Alias);
        assert_eq!(
            said(Verdict::Observed(own), Screen::Nothing),
            format!("would be blocked by your own rule on example (a CNAME target); {on}")
        );
        assert_eq!(
            said(Verdict::Paused, Screen::Apps),
            format!("not looked at: the filter is paused; {on}")
        );
    }
}
