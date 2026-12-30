//! `radar-log`: keeps hostapd's radar events (and the radar scan's).

use std::collections::HashSet;
use std::fs::{File, OpenOptions};
use std::io::{self, Write as _};

use milkflint_sys::kept::{self, RADAR_LOG, RADAR_LOG_RAM};
use milkflint_sys::{Cmd, Host, Root, Runner};

/// The log's size when it becomes the `.old` one.
const MAX: u64 = 65_536;

/// Where a log line's `[<s>.<ms>]` starts, after its local time
/// (`Sun Nov 29 20:00:00 2026 `).
const CTIME: usize = 25;

/// The number a text starts with, in its own characters, and the rest.
pub(super) fn number(text: &str) -> Option<(&str, &str)> {
    let end = text
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(text.len());
    text.split_at_checked(end).filter(|(n, _)| !n.is_empty())
}

/// A line's time and what follows it: `[<s>.<ms>] …` as `(s, ms, …)`.
pub(super) fn stamp(line: &str) -> Option<(&str, &str, &str)> {
    let (s, rest) = number(line.get(CTIME..)?.strip_prefix('[')?)?;
    let (ms, rest) = number(rest.strip_prefix('.')?)?;
    Some((s, ms, rest.strip_prefix("] ")?))
}

/// A system log line radar-log keeps, as its line in the radar log; `None`
/// for any other.
///
/// `<ctime> [<s>.<ms>] <facility>.<level> hostapd: <iface>: DFS-…` (or
/// `radar-scan:`, or an interface leaving the DFS state), without the
/// facility and the program.
pub fn radar_line(line: &str) -> Option<String> {
    let (s, ms, rest) = stamp(line)?;
    let (_, rest) = rest.split_once(' ')?;
    let event = rest
        .strip_prefix("hostapd: ")
        .or_else(|| rest.strip_prefix("radar-scan: "))?;
    let (iface, what) = event.split_once(": ")?;
    let dfs = what
        .strip_prefix("DFS-")
        .is_some_and(|e| e.starts_with(|c: char| c.is_ascii_uppercase()));
    let kept = dfs || what.starts_with("interface state DFS->");
    (kept && milkflint_core::names::is_device_name(iface)).then(|| {
        format!(
            "{}[{s}.{ms}] {event}\n",
            line.get(..CTIME).unwrap_or_default()
        )
    })
}

/// The radar log's folder, the other place's log moved into it first (the
/// Logs page's Keep after a restart changed: procd starts radar-log again
/// then, as its init script passes the switch).
fn here(root: &Root) -> &'static str {
    let log = kept::radar_log(root);
    let other = if log == RADAR_LOG {
        RADAR_LOG_RAM
    } else {
        RADAR_LOG
    };
    let folder = |p: &'static str| p.rsplit_once('/').map_or(p, |(d, _)| d);
    if let Err(e) = kept::move_files(root, folder(other), folder(log)) {
        tracing::warn!("{} to {}: {e}", folder(other), folder(log));
    }
    root.mkdir_all(folder(log));
    log
}

/// The radar log's text, the older part first.
pub(super) fn read(root: &Root, log: &str) -> String {
    let part = |path: &str| root.read_lossy(path).unwrap_or_default();
    part(&format!("{log}.old")) + &part(log)
}

/// What tells a log's lines apart: all but the local time in front, which
/// the time zone sets.
fn event(line: &str) -> Option<&str> {
    line.get(CTIME..)
}

/// `radar-log`: runs until logread stops (logd restarted): procd starts it
/// again.
///
/// The log ([`kept::radar_log`]) is in RAM unless the logs are kept after a
/// restart. Up to `MAX` bytes, then it becomes the `.old` one. logread first
/// gives what logd still has, which may be in the log already. Those lines
/// are known by themselves, not by their time: a router starts with its
/// clock behind the last boot's lines, until NTP sets it.
pub async fn run(host: Host<impl Runner>) -> u8 {
    let root = &host.root;
    let log = here(root);
    let had = read(root, log);
    let had: HashSet<&str> = had.lines().filter_map(event).collect();
    let cmd = Cmd::new("/sbin/logread").args(["-f", "-t", "-l", "1000000", "-e", "DFS-"]);
    let (Ok(mut out), Ok(mut lines)) = (open(root, log), host.runner.lines(cmd)) else {
        tracing::error!("can't open {log} or follow the system log");
        return 1;
    };
    while let Some(line) = lines.next().await {
        let Some(line) = radar_line(&line) else {
            continue;
        };
        if event(line.trim_end()).is_some_and(|e| had.contains(e)) {
            continue;
        }
        if out.write_all(line.as_bytes()).is_err() {
            tracing::error!("can't write {log}");
        }
        if out.metadata().map_or(0, |m| m.len()) >= MAX {
            drop(std::fs::rename(
                root.path(log),
                root.path(format!("{log}.old")),
            ));
            let Ok(new) = open(root, log) else { return 1 };
            out = new;
        }
    }
    0
}

fn open(root: &Root, log: &str) -> io::Result<File> {
    let path = root.path(log);
    OpenOptions::new().create(true).append(true).open(path)
}

#[cfg(test)]
mod tests {
    use milkflint_sys::{FakeClock, FakeRunner};

    use super::*;

    const LOGREAD: &str = "/sbin/logread -f -t -l 1000000 -e DFS-";

    fn host(root: &Root, lines: &[&str]) -> Host<FakeRunner> {
        let runner = FakeRunner::new().stream(LOGREAD, lines);
        Host::new(root.clone(), runner, FakeClock::new(0))
    }

    #[test]
    fn the_log_follows_the_logs_switch() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        // left on the storage by an older image: moved to RAM, as a router comes
        root.mkdir_all("/root/milkflint-wifi");
        std::fs::write(root.path(RADAR_LOG), "a\n").unwrap();
        std::fs::write(root.path(format!("{RADAR_LOG}.old")), "old\n").unwrap();
        assert_eq!(here(&root), RADAR_LOG_RAM);
        assert_eq!(read(&root, RADAR_LOG_RAM), "old\na\n");
        assert!(!root.exists("/root/milkflint-wifi"));
        // the logs kept after a restart: back on the storage
        root.mkdir_all("/etc/config");
        std::fs::write(
            root.path("/etc/config/milkflint"),
            "config logs 'logs'\n\toption persist '1'\n",
        )
        .unwrap();
        assert_eq!(here(&root), RADAR_LOG);
        assert_eq!(root.read(RADAR_LOG).unwrap().as_deref(), Some("a\n"));
        assert!(!root.exists("/tmp/milkflint-wifi"));
        // a boot with the settings broken by hand: it stays there
        std::fs::write(root.path("/etc/config/milkflint"), "config logs 'logs\n").unwrap();
        assert_eq!(here(&root), RADAR_LOG);
        assert_eq!(root.read(RADAR_LOG).unwrap().as_deref(), Some("a\n"));
    }

    #[test]
    fn lines_kept() {
        let line = |rest: &str| radar_line(&format!("Sun Nov 29 20:00:00 2026 {rest}"));
        assert_eq!(
            line("[1792851635.123] daemon.notice hostapd: phy1-ap0: DFS-CAC-START freq=5260 chan=52"),
            Some("Sun Nov 29 20:00:00 2026 [1792851635.123] phy1-ap0: DFS-CAC-START freq=5260 chan=52\n".to_owned())
        );
        assert!(
            line("[1.005] user.notice radar-scan: radarscan0: DFS-SCAN-END freq=5260").is_some()
        );
        assert!(
            line("[1.005] daemon.notice hostapd: phy1-ap0: interface state DFS->DISABLED")
                .is_some()
        );
        for other in [
            "[1.005] daemon.notice dnsmasq: phy1-ap0: DFS-CAC-START",
            "[1.005] daemon.notice hostapd: phy1-ap0: DFS-cac",
            "[1.005] daemon.notice hostapd: phy1-ap0: DFS-",
            "[1.005] daemon.notice hostapd: phy1 ap0: DFS-CAC-START",
            "[1.005] daemon.notice hostapd: DFS-CAC-START",
            "[1.005] hostapd",
            "[1.005]",
            "[1.] daemon.notice hostapd: phy1-ap0: DFS-CAC-START",
            "[1 005] daemon.notice hostapd: phy1-ap0: DFS-CAC-START",
            "1.005] daemon.notice hostapd: phy1-ap0: DFS-CAC-START",
            "",
        ] {
            assert_eq!(line(other), None, "{other}");
        }
        assert_eq!(radar_line("short"), None);
        // a line cut inside a character
        assert_eq!(radar_line("Sun Nov 29 20:00:00 2026é"), None);
    }

    #[tokio::test]
    async fn a_line_is_kept_once_whatever_the_clock_says() {
        const EARLIER: &str = "Sun Nov 29 20:00:00 2026 [1792851635.123] daemon.notice hostapd: phy1-ap0: DFS-CAC-START freq=5260";
        // the same line as another time zone writes it
        const AGAIN: &str = "Sun Nov 29 21:00:00 2026 [1792851635.123] daemon.notice hostapd: phy1-ap0: DFS-CAC-START freq=5260";
        // the next boot, before NTP: its clock is behind
        const BOOT: &str = "Sat Nov 28 08:00:00 2026 [1792742400.500] daemon.notice hostapd: phy1-ap0: DFS-CAC-START freq=5260";
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        let noise = "Sun Nov 29 20:00:00 2026 [1.005] daemon.notice x: DFS-";
        assert_eq!(run(host(&root, &[EARLIER, noise])).await, 0);
        assert_eq!(run(host(&root, &[AGAIN, BOOT])).await, 0);
        let log = read(&root, RADAR_LOG_RAM);
        let times: Vec<&str> = log.lines().filter_map(|l| Some(stamp(l)?.0)).collect();
        assert_eq!(times, ["1792851635", "1792742400"], "{log}");
    }

    #[tokio::test]
    async fn a_full_log_becomes_the_old_one() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        root.mkdir_all("/tmp/milkflint-wifi");
        // one odd byte, as a power cut may leave, hides nothing
        let mut full = b"\xff\n".to_vec();
        full.resize(65_530, b'x');
        std::fs::write(root.path(RADAR_LOG_RAM), full).unwrap();
        let line = |s: u32| {
            format!(
                "Sun Nov 29 20:00:00 2026 [{s}.005] daemon.notice hostapd: phy1-ap0: DFS-NOP-FINISHED"
            )
        };
        assert_eq!(run(host(&root, &[&line(1), &line(2)])).await, 0);
        let old = root.read_lossy(format!("{RADAR_LOG_RAM}.old")).unwrap();
        assert!(old.starts_with('\u{fffd}') && old.contains("[1.005]"));
        let new = root.read_or_empty(RADAR_LOG_RAM);
        assert_eq!(
            new,
            "Sun Nov 29 20:00:00 2026 [2.005] phy1-ap0: DFS-NOP-FINISHED\n"
        );
    }

    #[tokio::test]
    async fn it_ends_when_it_cant_read_or_write() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        let nothing = Host::new(root.clone(), FakeRunner::new(), FakeClock::new(0));
        assert_eq!(run(nothing).await, 1);
        std::fs::remove_file(root.path(RADAR_LOG_RAM)).unwrap();
        root.mkdir_all(RADAR_LOG_RAM);
        assert_eq!(run(host(&root, &[])).await, 1);
        // nowhere to move the other place's log to
        std::fs::remove_dir_all(root.path("/tmp/milkflint-wifi")).unwrap();
        std::fs::write(root.path("/tmp/milkflint-wifi"), "").unwrap();
        root.mkdir_all("/root/milkflint-wifi");
        std::fs::write(root.path(RADAR_LOG), "a\n").unwrap();
        assert_eq!(run(host(&root, &[])).await, 1);
        assert_eq!(root.read_or_empty(RADAR_LOG), "a\n");
    }
}
