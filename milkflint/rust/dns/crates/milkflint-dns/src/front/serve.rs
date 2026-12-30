//! The front's role, from start to stop.
//!
//! The rules a lookup is decided by borrow what they are made from: the
//! index borrows its mapping, the user's rules and the protected names
//! borrow the files they were read from. So the role is three loops, one
//! inside the other, and each owns what the one inside it borrows:
//!
//! 1. one index: mapped, validated once, used until another is loaded;
//! 2. one set of settings and rules, read until they are read again;
//! 3. the events ([`Shell::serve`]), until the router's side asks for one
//!    of those two to change, or the front is to stop.
//!
//! What the front holds (`mfdns_front::Front`: the lookups in flight, the
//! TCP connections, the statistics) lives outside all three, so a lookup
//! passed on under one index is answered under the next, and neither a
//! new index nor new settings lose the statistics.
//!
//! Who is filtered how (the policy file) is read with them at a start,
//! and again on its own when the router's side says it has changed: a
//! device's new address costs no more than that.
//!
//! An index is loaded when the update tool names its checksum. It is
//! mapped, then validated, so what is validated is what is used, and it
//! takes the old one's place only if it is whole and is the one named;
//! otherwise the old one stays and the answer says why. With no index
//! file at the start, the front answers at once and filters by the user's
//! rules alone until one is loaded.
//!
//! An index that is whole can still be one the front cannot live with.
//! So before serving a new index (one it is told to load, or the one
//! before taking the place of one set aside), the front writes a marker
//! naming it (`<index>.loading`), and takes it away once the index has
//! served for [`TRUSTED_AFTER`], at the first request from the router's
//! side after that (its monitor asks every few seconds), or when it is
//! stopped. An index found with no marker at a start has been trusted,
//! and is not marked again: a front that ends soon after a start for
//! another reason keeps it. A front that starts and finds the marker
//! naming the index it is to use stopped while that index was new: it
//! sets the index aside as `<index>.quarantined`, refuses to load it
//! again, and starts with the one before it, `<index>.previous`, which the
//! update tool keeps when it puts a new index in place.
//!
//! Log lines go to the standard error, which procd hands to the system
//! log: counts and checksums, never a name or an address.

use core::time::Duration;
use std::io::Write;
use std::path::{Path, PathBuf};

use mfdns_ctl::{Refusal, Request, Response};
use mfdns_front::Front;
use mfdns_index::{Exact, Index, Validated};
use mfdns_policy::{Apps, Policy, Profiles};
use mfdns_sys::clock::Clock;
use mfdns_sys::mapped::Mapped;
use mfdns_sys::signals::Signals;

use super::bound::Bound;
use super::shell::{Next, Shell};
use super::{Settings, Unusable, read_rules};
use crate::args::FrontFiles;
use crate::run::{Failure, INDEX_LIMIT};

/// Writes one line to the log.
fn log(line: core::fmt::Arguments<'_>) {
    // with no log to write to, there is no one to tell
    let _logged: std::io::Result<()> = writeln!(std::io::stderr().lock(), "front: {line}");
}

/// How long an index serves before its marker is taken away.
pub(super) const TRUSTED_AFTER: Duration = Duration::from_secs(30);

/// The files beside the index.
struct Beside {
    /// The index before the one in use, kept by the update tool.
    previous: PathBuf,
    /// The marker of an index not yet trusted.
    loading: PathBuf,
    /// An index the front stopped while loading.
    quarantined: PathBuf,
}

impl Beside {
    fn of(index: &Path) -> Self {
        let with = |end: &str| {
            let mut name = index.as_os_str().to_os_string();
            name.push(end);
            PathBuf::from(name)
        };
        Self {
            previous: with(".previous"),
            loading: with(".loading"),
            quarantined: with(".quarantined"),
        }
    }
}

/// The checksum a marker names, if it is one.
fn marked(marker: &Path) -> Option<u64> {
    let text = mfdns_sys::file::read(marker, 64).ok()?;
    let text = core::str::from_utf8(&text).ok()?;
    u64::from_str_radix(text.trim(), 16).ok()
}

/// Writes the marker of the index with `checksum`, about to be served.
fn mark(marker: &Path, checksum: u64) {
    if let Err(error) =
        mfdns_sys::file::write_atomically(marker, format!("{checksum:016x}\n").as_bytes())
    {
        log(format_args!(
            "the index's marker could not be written: {error}"
        ));
    }
}

/// Each mapping passes validation here exactly once, while the old
/// mapping and its borrowed view remain available on refusal.
fn load(path: &Path) -> Result<Validated<Mapped>, Refusal> {
    let mapped = Mapped::open(path, INDEX_LIMIT).map_err(|error| match error {
        mfdns_sys::Error::TooLarge { .. } => Refusal::NotAnIndex,
        _ => Refusal::NoIndex,
    })?;
    Validated::new(mapped).map_err(|_| Refusal::NotAnIndex)
}

/// The starting index, whether to mark it, and any quarantined checksum.
type Start = (Option<(Validated<Mapped>, bool)>, Option<u64>);

/// The index to start with: the file, trusted, unless the marker names
/// it, in which case it is set aside and the one before it takes its
/// place, new. A marker naming no index in place is taken away.
fn at_start(index: &Path, beside: &Beside) -> Start {
    let loaded = match load(index) {
        Ok(loaded) => loaded,
        Err(refusal) => {
            log(format_args!(
                "no index in use ({refusal:?}): your rules alone until one is loaded"
            ));
            return (None, None);
        }
    };
    let checksum = loaded.checksum();
    match marked(&beside.loading) {
        Some(other) if other == checksum => {}
        found => {
            if found.is_some()
                && let Err(error) = mfdns_sys::file::remove(&beside.loading)
            {
                log(format_args!(
                    "a marker of another index could not be removed: {error}"
                ));
            }
            return (Some((loaded, false)), None);
        }
    }
    drop(loaded);
    log(format_args!(
        "index {checksum:016x} set aside: the front stopped while it was new"
    ));
    if let Err(error) = mfdns_sys::file::rename(index, &beside.quarantined) {
        log(format_args!("it could not be moved aside: {error}"));
    }
    let previous = mfdns_sys::file::rename(&beside.previous, index)
        .ok()
        .and_then(|()| load(index).ok())
        .map(|mapped| (mapped, true));
    if previous.is_none() {
        log(format_args!(
            "no index before it to use: your rules alone until one is loaded"
        ));
    }
    (previous, Some(checksum))
}

/// Reads the settings and the user's rules again. The ports are opened
/// at the start alone: settings that change them are refused, and the
/// front has to be started again for them.
fn reread(
    files: &FrontFiles,
    settings: &Settings,
) -> Result<(Settings, mfdns_build::OwnRules), Failure> {
    let read = Settings::read(&files.settings)?;
    if read.listeners() != settings.listeners() {
        return Err(Failure::Front(Unusable::PortsChanged));
    }
    Ok((read, read_rules(&files.rules)?))
}

/// Reads the settings and rules again for [`Request::Reload`]: what the
/// router's side is answered.
fn reload(
    files: &FrontFiles,
    settings: &mut Settings,
    rules: &mut mfdns_build::OwnRules,
    front: &mut Front,
) -> Response {
    match reread(files, settings) {
        Ok((read, compiled)) => {
            front.set_levels(read.levels());
            *settings = read;
            *rules = compiled;
            log(format_args!(
                "settings read again; {} rules of your own, {} lines not understood",
                rules.report.rules,
                rules.report.not_taken()
            ));
            Response::Done
        }
        Err(failure) => {
            log(format_args!("settings not read again: {failure}"));
            Response::Refused(Refusal::BadConfig)
        }
    }
}

/// Reads the policy file again for [`Request::ReloadPolicies`].
fn rebind(files: &FrontFiles, bound: &mut Bound) -> Response {
    match Bound::read(&files.policies) {
        Ok(read) => {
            *bound = read;
            Response::Done
        }
        Err(failure) => {
            log(format_args!("policies not read again: {failure}"));
            Response::Refused(Refusal::BadPolicies)
        }
    }
}

/// What [`serve_under`] may change between events: the settings, the
/// user's rules and the policies (each read again when asked), and the
/// control connection waiting to hear that a new index is in use
/// (answered first).
type Serving<'s> = (
    &'s mut Settings,
    &'s mut mfdns_build::OwnRules,
    &'s mut Bound,
    &'s mut Option<usize>,
);

/// Serves under `index` until the router's side asks for an index to be
/// loaded (its checksum and the connection waiting for the answer) or the
/// front is to stop (`None`).
fn serve_under(
    shell: &mut Shell,
    front: &mut Front,
    files: &FrontFiles,
    (settings, rules, bound, loaded_for): Serving<'_>,
    index: Option<Index<'_>>,
) -> Result<Option<(u64, usize)>, Failure> {
    loop {
        let protected = settings.protected();
        let own = Exact::validate(&rules.table, 0)
            .map_err(|error| Failure::Front(Unusable::Rules(error)))?;
        let clock = shell.clock();
        let profiles = bound.profiles(index, |seconds| clock.of_monotonic(seconds));
        let apps = bound.apps();
        let policy = Policy {
            settings: settings.policy(&protected),
            own,
            index,
            profiles: Profiles {
                list: &profiles,
                clients: bound.clients(),
                subnets: bound.subnets(),
            },
            apps: Apps(&apps),
        };
        if let Some(asker) = loaded_for.take()
            && let Some(status) = front.control(shell.now(), &Request::Ping, &policy)
        {
            shell.answer_asker(asker, &status);
        }
        match shell.serve(front, &policy)? {
            Next::Reload { asker } => {
                let response = reload(files, settings, rules, front);
                shell.answer_asker(asker, &response);
            }
            Next::ReloadPolicies { asker } => {
                let response = rebind(files, bound);
                shell.answer_asker(asker, &response);
            }
            Next::Load { checksum, asker } => return Ok(Some((checksum, asker))),
            Next::Stop => return Ok(None),
        }
    }
}

/// The front's role: serves until SIGTERM or SIGINT.
pub(crate) fn run(files: &FrontFiles) -> Result<(), Failure> {
    // first: no thread may start with the stop signals unblocked
    let signals = Signals::stopping()?;
    let clock = Clock::start();
    let mut settings = Settings::read(&files.settings)?;
    let mut rules = read_rules(&files.rules)?;
    // without them everyone is filtered alike, which beats not at all: the
    // router's side finds the file is not what it wrote, and writes it again
    let mut bound = Bound::read(&files.policies).unwrap_or_else(|failure| {
        log(format_args!("started without policies: {failure}"));
        Bound::default()
    });
    let mut front = Front::new(settings.levels(), mfdns_sys::random_u64()?);
    let mut shell = Shell::open(clock, signals, settings.listeners(), &files.control)?;
    let ports: Vec<u16> = settings.listeners().iter().map(|port| port.port).collect();
    log(format_args!(
        "listening on {ports:?}; {} rules of your own, {} lines not understood",
        rules.report.rules,
        rules.report.not_taken()
    ));
    let beside = Beside::of(&files.index);
    let (started_with, quarantined) = at_start(&files.index, &beside);
    front.set_quarantined(quarantined);
    let mut mapped = started_with.map(|(mapped, new)| {
        if new {
            mark(&beside.loading, mapped.checksum());
            shell.trust_after(beside.loading.clone(), TRUSTED_AFTER);
        }
        mapped
    });
    // a control connection waiting to hear which index is in use
    let mut loaded_for = None;
    loop {
        let index = mapped
            .as_ref()
            .map(Validated::view)
            .transpose()
            .map_err(Failure::Index)?;
        if let Some(index) = index {
            log(format_args!(
                "index {:016x} in use: {} entries, {} lists",
                index.checksum(),
                index.header().entries,
                index.header().lists
            ));
        }
        // served until a new index is mapped, or the front is to stop
        let (new, checksum, asker) = loop {
            let state = (&mut settings, &mut rules, &mut bound, &mut loaded_for);
            let next = serve_under(&mut shell, &mut front, files, state, index)?;
            let Some((checksum, asker)) = next else {
                // stopped, not failed: the index in use was not to blame
                if let Err(error) = mfdns_sys::file::remove(&beside.loading) {
                    log(format_args!(
                        "the index's marker could not be removed: {error}"
                    ));
                }
                log(format_args!("stopping"));
                return Ok(());
            };
            if quarantined == Some(checksum) {
                log(format_args!(
                    "index {checksum:016x} not loaded: it was set aside"
                ));
                shell.answer_asker(asker, &Response::Refused(Refusal::Quarantined));
                continue;
            }
            let candidate = load(&files.index).and_then(|new| {
                if new.checksum() == checksum {
                    Ok(new)
                } else {
                    Err(Refusal::WrongIndex)
                }
            });
            match candidate {
                Ok(new) => break (new, checksum, asker),
                Err(refusal) => {
                    log(format_args!(
                        "index {checksum:016x} not loaded ({refusal:?}): the one in use stays"
                    ));
                    shell.answer_asker(asker, &Response::Refused(refusal));
                }
            }
        };
        mark(&beside.loading, checksum);
        shell.trust_after(beside.loading.clone(), TRUSTED_AFTER);
        mapped = Some(new);
        loaded_for = Some(asker);
    }
}
