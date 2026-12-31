//! `milkflint.logs`' handlers: the files and programs they read.

pub mod counters;
pub mod keeper;
pub mod sample;

use std::collections::VecDeque;
use std::io::{BufRead, Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use milkflint_sys::uci::{Package, Uci, UciValue};
use milkflint_sys::{Cmd, Host, Root, Runner, Tz, kept};
use milkflint_ubus::{Call, HandlerError, NO_ARGS, Object};
use serde_json::{Value, json};

use super::model::lines::{banip_line, dnsmasq_lookup_line, has, without_epoch};
use super::model::read::{self, Reports};
use super::wire::{self, Lines, ReadArgs, Status};

/// The logs on the router's storage (`milkflint.logs.persist`).
pub const DISK: &str = "/root/milkflint-logs";
/// The logs in RAM.
pub const RAM: &str = "/tmp/milkflint-logs";
/// What the kernel saved before its last crashes (ramoops).
pub const PSTORE: &str = "/sys/fs/pstore";
/// KFENCE's counters, once it has run.
pub const KFENCE_STATS: &str = "/sys/kernel/debug/kfence/stats";
/// KFENCE's sample interval (0: off).
pub const KFENCE_INTERVAL: &str = "/sys/module/kfence/parameters/sample_interval";
/// The system log's reader.
pub const LOGREAD: &str = "/sbin/logread";
/// The kernel log's.
pub const DMESG: &str = "/bin/dmesg";
/// What banIP says of its last run, there since its first one.
const BANIP_RUN: &str = "/var/run/banIP/banIP.runtime.json";
/// The most a log reader's output is kept (logd's buffer at its biggest).
const MAX_OUTPUT: usize = 64 << 20;

/// `milkflint.logs` as the plugin read it (`cursor().get_all`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools, reason = "the switches")]
pub struct Settings {
    /// `persist == '1'`.
    pub persist: bool,
    /// `wifi != '0'`.
    pub wifi: bool,
    /// `wifi_channel != '0'`.
    pub channel: bool,
    /// `wifi_mu != '0'`.
    pub mu: bool,
    /// `wifi_rrm != '0'`.
    pub rrm: bool,
    /// `wifi_net != '0'`.
    pub net: bool,
    /// `radar != '0'`.
    pub radar: bool,
    /// `debug_counters == '1'`.
    pub counters: bool,
    /// `debug_snapshot == '1'`.
    pub snapshot: bool,
    /// `dns == '1'`.
    pub dns: bool,
    /// `kfence == '1'`.
    pub kfence: bool,
}

impl Settings {
    /// The section `milkflint.logs` (none, or a config libuci refuses: all
    /// defaults).
    pub fn load(root: &Root) -> Self {
        let package = Uci::new(root.clone()).load("milkflint").ok().flatten();
        let sec = package.as_ref().and_then(|p| p.section("logs"));
        let is = |o: &str, v: &str| matches!(sec.and_then(|s| s.get(o)), Some(UciValue::Single(x)) if x == v);
        Self {
            persist: is("persist", "1"),
            wifi: !is("wifi", "0"),
            channel: !is("wifi_channel", "0"),
            mu: !is("wifi_mu", "0"),
            rrm: !is("wifi_rrm", "0"),
            net: !is("wifi_net", "0"),
            radar: !is("radar", "0"),
            counters: is("debug_counters", "1"),
            snapshot: is("debug_snapshot", "1"),
            dns: is("dns", "1"),
            kfence: is("kfence", "1"),
        }
    }

    /// Where the Wi-Fi, debug and DNS logs are.
    pub const fn dir(&self) -> &'static str {
        if self.persist { DISK } else { RAM }
    }
}

/// The last `n` lines of a file that have anything in them (`None`: no such
/// file). It's read from its end, no further than they go back.
fn tail_file(path: &Path, n: usize) -> Option<Vec<Vec<u8>>> {
    const CHUNK: u64 = 64 * 1024;
    let mut f = std::fs::File::open(path).ok()?;
    let mut pos = f.metadata().ok()?.len();
    let mut chunks: Vec<Vec<u8>> = Vec::new();
    // How many of those lines end in what's read. One more than asked for,
    // and those asked for are there from their start.
    let mut ends: usize = 0;
    let mut after = b'\n';
    while pos > 0 && ends <= n {
        let step = pos.min(CHUNK);
        pos = pos.saturating_sub(step);
        let _ = f.seek(SeekFrom::Start(pos)).ok()?;
        let mut chunk = vec![0_u8; usize::try_from(step).unwrap_or(0)];
        f.read_exact(&mut chunk).ok()?;
        let next = chunk.iter().skip(1).chain([&after]);
        let ended = chunk
            .iter()
            .zip(next)
            .filter(|(b, next)| **b != b'\n' && **next == b'\n');
        ends = ends.saturating_add(ended.count());
        after = chunk.first().copied().unwrap_or(after);
        chunks.push(chunk);
    }
    chunks.reverse();
    Some(read::last(&chunks.concat(), n, |_| true))
}

/// The last `n` lines of `<path>.old` and `path`, one after the other, that
/// have anything in them.
fn tail_two(root: &Root, path: &str, n: usize) -> Vec<Vec<u8>> {
    let mut lines = tail_file(&root.path(path), n).unwrap_or_default();
    let rest = n.saturating_sub(lines.len());
    if rest == 0 {
        return lines;
    }
    let old = root.path(format!("{path}.old"));
    let mut out = tail_file(&old, rest).unwrap_or_default();
    out.append(&mut lines);
    out
}

/// Every line of `cat <path>.old <path>` (the two halves, as one stream).
fn each_saved_line(root: &Root, path: &str, mut each: impl FnMut(&[u8])) {
    fn reader(f: Option<std::fs::File>) -> Box<dyn Read> {
        match f {
            Some(f) => Box::new(f),
            None => Box::new(std::io::empty()),
        }
    }
    let open = |p: &str| std::fs::File::open(root.path(p)).ok();
    let old = reader(open(&format!("{path}.old")));
    let cur = reader(open(path));
    let mut reader = std::io::BufReader::with_capacity(64 * 1024, old.chain(cur));
    let mut line = Vec::new();
    loop {
        line.clear();
        match reader.read_until(b'\n', &mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => each(line.strip_suffix(b"\n").unwrap_or(&line)),
        }
    }
}

/// The last `n` non-empty lines of `cat <path>.old <path>` that `keep` says
/// yes to.
fn grep_saved(root: &Root, path: &str, n: usize, keep: impl Fn(&[u8]) -> bool) -> Vec<Vec<u8>> {
    let mut last: VecDeque<Vec<u8>> = VecDeque::with_capacity(n.min(5000));
    each_saved_line(root, path, |l| {
        if !l.is_empty() && keep(l) {
            if last.len() == n {
                drop(last.pop_front());
            }
            last.push_back(l.to_vec());
        }
    });
    last.into()
}

/// The last `n` non-empty lines of a program's output that `keep` says yes
/// to.
async fn tail_of<R: Runner>(
    host: &Host<R>,
    cmd: Cmd,
    n: usize,
    keep: impl Fn(&[u8]) -> bool,
) -> Vec<Vec<u8>> {
    let cmd = cmd.max_stdout(MAX_OUTPUT).timeout(Duration::from_secs(20));
    let out = host.run(cmd).await.unwrap_or_default();
    // cut at the limit: half a line isn't one
    let end = if out.truncated {
        memchr::memrchr(b'\n', &out.stdout).unwrap_or(0)
    } else {
        out.stdout.len()
    };
    read::last(out.stdout.get(..end).unwrap_or_default(), n, keep)
}

fn lossy(lines: Vec<Vec<u8>>) -> Vec<String> {
    lines
        .into_iter()
        .map(|l| {
            String::from_utf8(l)
                .unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
        })
        .collect()
}

/// The saved system log, when there is one. With the logs kept, there's none
/// yet until the keeper has written to it, nor when it can't.
fn saved_log(root: &Root, s: &Settings) -> Option<String> {
    let path = format!("{DISK}/system.log");
    (s.persist && root.exists(&path)).then_some(path)
}

/// The memory errors KFENCE reported, the last `keep` lines about them: in
/// the saved system log with the logs kept (back past the last restart),
/// otherwise in the kernel's own buffer.
async fn memory_errors<R: Runner>(host: &Host<R>, s: &Settings, keep: usize) -> Reports {
    let found = |from: &str| {
        let heading = format!(
            "---- a memory error KFENCE caught (the kernel kept running), from {from} ----"
        );
        Reports::new(heading, keep)
    };
    if let Some(saved) = saved_log(&host.root, s) {
        let mut reports = found("the saved kernel log");
        let root = host.root.clone();
        return tokio::task::spawn_blocking(move || {
            each_saved_line(&root, &saved, |l| {
                if has(l, b" kernel: ") {
                    reports.line(l);
                }
            });
            reports
        })
        .await
        .unwrap_or_default();
    }
    let mut reports = found("the kernel log since the last restart");
    let dmesg = host.run(Cmd::new(DMESG).max_stdout(MAX_OUTPUT)).await;
    for l in read::nonempty(&dmesg.unwrap_or_default().stdout) {
        reports.line(l);
    }
    reports
}

/// The crash reports, each under a line saying what it is and when the
/// kernel wrote it, and KFENCE's reports; the last `n` lines of them all.
async fn crash_lines<R: Runner>(host: &Host<R>, s: &Settings, n: usize) -> Vec<Vec<u8>> {
    let root = &host.root;
    let mut out: Vec<Vec<u8>> = Vec::new();
    let tz = Tz::load(root);
    for f in read::crash_files(&root.list(PSTORE)) {
        let path = root.path(format!("{PSTORE}/{f}"));
        let mtime = std::fs::metadata(&path)
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0));
        out.push(read::crash_heading(&f, &tz.local(mtime).ctime()).into_bytes());
        let text = std::fs::read(&path).unwrap_or_default();
        out.extend(read::nonempty(&text).map(<[u8]>::to_vec));
    }
    out.extend(memory_errors(host, s, n).await.into_lines());
    let skip = out.len().saturating_sub(n);
    out.into_iter().skip(skip).collect()
}

async fn read<R: Runner>(host: &Host<R>, args: ReadArgs) -> Lines {
    let n = read::wanted(args.lines);
    let root = &host.root;
    let s = Settings::load(root);
    let kind = args.kind.as_deref().unwrap_or_default();
    let hide_banip = args.hide_banip == Some(true);
    let lines = match (kind, saved_log(root, &s)) {
        ("wifi" | "debug" | "dns", _) => {
            let path = format!("{}/{kind}.log", s.dir());
            let root = root.clone();
            tokio::task::spawn_blocking(move || tail_two(&root, &path, n))
                .await
                .unwrap_or_default()
        }
        // "<ctime> [<epoch>.<ms>] <interface>: <event>": without the
        // epoch, which is only there for the radar log's own restarts
        ("radar", _) => {
            let root = root.clone();
            tokio::task::spawn_blocking(move || {
                tail_two(&root, kept::radar_log(&root), n)
                    .into_iter()
                    .map(|l| without_epoch(&l).into_owned())
                    .collect()
            })
            .await
            .unwrap_or_default()
        }
        ("crash", _) => crash_lines(host, &s, n).await,
        // banIP's own lines (its runs); its drops are on its page
        ("banip", Some(saved)) => {
            let root = root.clone();
            tokio::task::spawn_blocking(move || {
                grep_saved(&root, &saved, n, |l| has(l, b" banIP-"))
            })
            .await
            .unwrap_or_default()
        }
        ("banip", None) => {
            tail_of(host, Cmd::new(LOGREAD).args(["-e", "banIP-"]), n, |_| true).await
        }
        // (the keeper keeps banIP's drops out of the saved log)
        ("kernel", Some(saved)) => {
            let root = root.clone();
            tokio::task::spawn_blocking(move || {
                grep_saved(&root, &saved, n, |l| has(l, b" kernel: "))
            })
            .await
            .unwrap_or_default()
        }
        (_, Some(saved)) if hide_banip => {
            let root = root.clone();
            tokio::task::spawn_blocking(move || grep_saved(&root, &saved, n, |l| !banip_line(l)))
                .await
                .unwrap_or_default()
        }
        (_, Some(saved)) => {
            let root = root.clone();
            tokio::task::spawn_blocking(move || tail_two(&root, &saved, n))
                .await
                .unwrap_or_default()
        }
        ("kernel", None) => {
            tail_of(host, Cmd::new(DMESG), n, |l| !(hide_banip && banip_line(l))).await
        }
        // with the DNS log on, dnsmasq logs every lookup: the keeper keeps
        // those out of system.log, and they're left out here
        (_, None) if s.dns || hide_banip => {
            tail_of(host, Cmd::new(LOGREAD), n, |l| {
                !(s.dns && dnsmasq_lookup_line(l) || hide_banip && banip_line(l))
            })
            .await
        }
        (_, None) => {
            let cmd = Cmd::new(LOGREAD).args(["-l".to_owned(), n.to_string()]);
            tail_of(host, cmd, n, |_| true).await
        }
    };
    let (lines, truncated) = read::newest(lossy(lines));
    Lines { lines, truncated }
}

/// Whether KFENCE watches allocations now; `None` when the kernel has
/// none. Its stats only appear once it has run.
fn kfence_active(root: &Root) -> Option<bool> {
    let stats = root
        .read_bytes(KFENCE_STATS)
        .ok()
        .flatten()
        .unwrap_or_default();
    read::kfence_enabled(&stats).or_else(|| root.exists(KFENCE_INTERVAL).then_some(false))
}

/// Whether banIP's lines may be in the log: it's on, or it has run since the
/// last restart.
fn banip_logs<R: Runner>(host: &Host<R>) -> bool {
    let on = |p: Package| p.get_str("global", "ban_enabled") == Some("1");
    host.root.exists(BANIP_RUN) || host.uci("banip").is_some_and(on)
}

/// Both halves' size.
fn bytes(root: &Root, path: &str) -> u64 {
    let size = |p: &str| std::fs::metadata(root.path(p)).map_or(0, |m| m.len());
    size(path).saturating_add(size(&format!("{path}.old")))
}

async fn status<R: Runner>(host: &Host<R>, call: Call) -> Status {
    let root = &host.root;
    let s = Settings::load(root);
    let svc: Option<Value> = call
        .bus()
        .call("service", "list", &json!({ "name": "milkflint-logs" }))
        .await
        .ok();
    let recording = svc
        .as_ref()
        .and_then(|v| v.get("milkflint-logs"))
        .and_then(|v| v.get("instances"))
        .and_then(Value::as_object)
        .is_some_and(|i| {
            i.values()
                .any(|inst| inst.get("running") == Some(&Value::Bool(true)))
        });
    let dir = s.dir();
    let crash_reports = read::crash_files(&root.list(PSTORE))
        .iter()
        .filter(|f| f.starts_with("dmesg"))
        .count();
    Status {
        persist: s.persist,
        wifi: s.wifi,
        channel: s.channel,
        mu: s.mu,
        rrm: s.rrm,
        net: s.net,
        radar: s.radar,
        counters: s.counters,
        snapshot: s.snapshot,
        dns: s.dns,
        banip: banip_logs(host),
        kfence: s.kfence,
        kfence_active: kfence_active(root),
        recording,
        dir,
        system_bytes: saved_log(root, &s).map(|path| bytes(root, &path)),
        wifi_bytes: s.wifi.then(|| bytes(root, &format!("{dir}/wifi.log"))),
        radar_bytes: s.radar.then(|| bytes(root, kept::radar_log(root))),
        debug_bytes: (s.counters || s.snapshot).then(|| bytes(root, &format!("{dir}/debug.log"))),
        dns_bytes: s.dns.then(|| bytes(root, &format!("{dir}/dns.log"))),
        crash_reports,
        memory_reports: memory_errors(host, &s, 0).await.count(),
    }
}

/// The feature's object, on this host.
pub fn objects_with<R: Runner + 'static>(host: Host<R>) -> Vec<Object> {
    let host = Arc::new(host);
    vec![
        Object::new("milkflint.logs")
            .method_on(&host, "read", wire::READ, |h, _, args| async move {
                Ok::<_, HandlerError>(read(&h, args).await)
            })
            .method_on(&host, "status", NO_ARGS, |h, call, (): ()| async move {
                Ok::<_, HandlerError>(status(&h, call).await)
            }),
    ]
}

#[cfg(test)]
#[allow(
    clippy::panic_in_result_fn,
    clippy::let_underscore_must_use,
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    clippy::indexing_slicing,
    reason = "tests"
)]
mod tests {
    use super::*;
    use milkflint_sys::{FakeClock, FakeRunner, Output};
    use milkflint_ubus::testing::FakeUbusd;
    use milkflint_ubus::{ArgType, Bus};

    async fn setup(runner: FakeRunner) -> (tempfile::TempDir, Root, FakeUbusd, Bus, Bus) {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        let fake = FakeUbusd::start().unwrap();
        let host = Host::new(root.clone(), runner, FakeClock::new(0));
        let server = Bus::start_at(fake.path(), objects_with(host));
        server.connected(Duration::from_secs(5)).await.unwrap();
        let client = Bus::start_at(fake.path(), Vec::new());
        client.connected(Duration::from_secs(5)).await.unwrap();
        (dir, root, fake, server, client)
    }

    fn write(root: &Root, path: &str, text: &str) {
        std::fs::create_dir_all(root.path(path).parent().unwrap()).unwrap();
        std::fs::write(root.path(path), text).unwrap();
    }

    async fn call(client: &Bus, args: Value) -> Value {
        client.call("milkflint.logs", "read", &args).await.unwrap()
    }

    #[tokio::test]
    async fn the_wifi_log_with_its_older_half() {
        let (_d, root, _f, _s, client) = setup(FakeRunner::new()).await;
        write(&root, "/tmp/milkflint-logs/wifi.log.old", "o1\no2\n\no3\n");
        write(&root, "/tmp/milkflint-logs/wifi.log", "n1\nn2\n");
        // (the empty line isn't one of them)
        for (n, lines) in [
            (3, json!(["o3", "n1", "n2"])),
            (4, json!(["o2", "o3", "n1", "n2"])),
            (6, json!(["o1", "o2", "o3", "n1", "n2"])),
        ] {
            let got = call(&client, json!({"kind": "wifi", "lines": n})).await;
            assert_eq!(got, json!({"lines": lines, "truncated": false}));
        }
        let got = call(&client, json!({"kind": "wifi", "lines": 1})).await;
        assert_eq!(got, json!({"lines": ["n2"], "truncated": false}));
        // missing: nothing
        let got = call(&client, json!({"kind": "dns"})).await;
        assert_eq!(got, json!({"lines": [], "truncated": false}));
    }

    #[tokio::test]
    async fn the_system_log_kept_on_storage() {
        let (_d, root, _f, _s, client) = setup(FakeRunner::new()).await;
        write(
            &root,
            "/etc/config/milkflint",
            "config logs 'logs'\n\toption persist '1'\n",
        );
        write(
            &root,
            "/root/milkflint-logs/system.log.old",
            "Sun kern.info kernel: a\nSun daemon.info x: b\n",
        );
        write(
            &root,
            "/root/milkflint-logs/system.log",
            "Sun kern.info kernel: c\nSun user.info banIP-1.9[2]: run\n",
        );
        let got = call(&client, json!({"kind": "kernel", "lines": 5})).await;
        assert_eq!(
            got["lines"],
            json!(["Sun kern.info kernel: a", "Sun kern.info kernel: c"])
        );
        let got = call(&client, json!({"kind": "banip"})).await;
        assert_eq!(got["lines"], json!(["Sun user.info banIP-1.9[2]: run"]));
        let got = call(&client, json!({"lines": 3})).await;
        assert_eq!(
            got["lines"],
            json!([
                "Sun daemon.info x: b",
                "Sun kern.info kernel: c",
                "Sun user.info banIP-1.9[2]: run"
            ])
        );
    }

    #[tokio::test]
    async fn logread_and_dmesg_without_a_saved_log() {
        let runner = FakeRunner::new()
            .answer("/sbin/logread -l 2", Output::ok("a\n\nb\n"))
            .answer("/bin/dmesg", Output::ok("[1] k1\n[2] k2\n[3] k3\n"))
            .answer("/sbin/logread", Output::ok("x daemon.info dnsmasq[5]: 12 1.2.3.4/53 query[A] a from b\nx daemon.info dnsmasq[5]: started, version 2.91\n"));
        let (_d, root, _f, _s, client) = setup(runner).await;
        let got = call(&client, json!({"kind": "system", "lines": 2})).await;
        assert_eq!(got["lines"], json!(["a", "b"]));
        let got = call(&client, json!({"kind": "kernel", "lines": 2})).await;
        assert_eq!(got["lines"], json!(["[2] k2", "[3] k3"]));
        write(
            &root,
            "/etc/config/milkflint",
            "config logs 'logs'\n\toption dns '1'\n",
        );
        let got = call(&client, json!({})).await;
        assert_eq!(
            got["lines"],
            json!(["x daemon.info dnsmasq[5]: started, version 2.91"])
        );
    }

    /// The same lines, asked of the RAM log and of the kept one, are the
    /// same ones back: what's left out never takes a line's place.
    #[tokio::test]
    async fn a_saved_log_and_the_live_one_give_the_same_lines() {
        const DAY: &str = "Thu Dec 31 12:00:00 2026";
        let at = |rest: &str| format!("{DAY} {rest}");
        let kernel = |t: &str| at(&format!("kern.info kernel: [ 1.0] {t}"));
        let drop = kernel("banIP/inbound/drop/x.v4: IN=eth1");
        let run = at("user.info banIP-1.9[7]: run");
        let mention = at("daemon.info x: banIP-1.9 and banIP/inbound in a sentence");
        let started = at("daemon.info dnsmasq[5]: started, version 2.91");
        let lookup = at("daemon.info dnsmasq[5]: 12 1.2.3.4/53 query[A] a from b");
        let (a, b) = (at("daemon.info x: a"), at("daemon.info x: b"));
        let (up, down) = (kernel("eth1: up"), kernel("eth1: down"));
        // the older half and the newer: blanks, lookups, drops and runs last
        let old = [&a, "", &up, &mention, "", ""];
        let new = [&started, &down, &b, "", &run, &run, "", ""].map(str::to_owned);
        let old = old.map(str::to_owned);
        let live = [
            &old[..],
            std::slice::from_ref(&lookup),
            &new[..],
            &[drop, lookup.clone()],
        ]
        .concat();
        let dmesg = ["[ 1.0] eth1: up", "", "[ 1.0] eth1: down", "", ""];
        let dropped = "[ 1.0] banIP/inbound/drop/x.v4: IN=eth1";
        let text = |lines: &[String]| lines.join("\n") + "\n";
        let runs: String = format!("{run}\n\n{run}\n\n");

        let config = |persist: &str| {
            format!("config logs 'logs'\n\toption dns '1'\n\toption persist '{persist}'\n")
        };
        let asks = [
            ("system", 4, true, vec![&mention, &started, &down, &b]),
            ("system", 2, true, vec![&down, &b]),
            (
                "system",
                9,
                true,
                vec![&a, &up, &mention, &started, &down, &b],
            ),
            ("banip", 2, false, vec![&run, &run]),
            ("banip", 1, false, vec![&run]),
        ];
        let mut runner = FakeRunner::new();
        for (kind, ..) in &asks {
            runner = if *kind == "banip" {
                runner.answer("/sbin/logread -e banIP-", Output::ok(runs.clone()))
            } else {
                runner.answer("/sbin/logread", Output::ok(text(&live)))
            };
        }
        for _ in 0..2 {
            let said = format!("{}\n{dropped}\n{dropped}\n", dmesg.join("\n"));
            runner = runner.answer("/bin/dmesg", Output::ok(said));
        }
        let (_d, root, _f, _s, client) = setup(runner).await;
        write(&root, &format!("{DISK}/system.log.old"), &text(&old));
        write(&root, &format!("{DISK}/system.log"), &text(&new));
        for persist in ["0", "1"] {
            write(&root, "/etc/config/milkflint", &config(persist));
            for (kind, n, hide, want) in &asks {
                let ask = json!({"kind": kind, "lines": n, "hide_banip": hide});
                let got = call(&client, ask).await;
                assert_eq!(got["lines"], json!(want), "{kind} {n}, persist {persist}");
            }
        }
        // the kernel's: dmesg's have no time, and the drops are only there
        for (persist, want) in [("0", &dmesg[..]), ("1", &[&up, &down])] {
            write(&root, "/etc/config/milkflint", &config(persist));
            let want: Vec<&&str> = want.iter().filter(|l| !l.is_empty()).collect();
            for n in [2, 1] {
                let ask = json!({"kind": "kernel", "lines": n, "hide_banip": true});
                let got = call(&client, ask).await;
                assert_eq!(got["lines"], json!(want[2 - n..]), "{n}, persist {persist}");
            }
        }
    }

    /// The kernel log with the logs kept but none saved: before the keeper's
    /// first line, and when it can't write. It's the live one then, and
    /// `system_bytes` says so.
    #[tokio::test]
    async fn the_kernel_log_before_any_is_saved() {
        let live = Output::ok("[ 1.0] k1\n[ 2.0] banIP/inbound/drop/x: IN=eth1\n");
        let mut runner = FakeRunner::new();
        // a read and a status each
        for _ in 0..4 {
            runner = runner.answer("/bin/dmesg", live.clone());
        }
        let (_d, root, _f, _s, client) = setup(runner).await;
        write(
            &root,
            "/etc/config/milkflint",
            "config logs 'logs'\n\toption persist '1'\n",
        );
        let saved = format!("{DISK}/system.log");
        let kernel = "Sun kern.info kernel: saved\n";
        for (what, files, line, size) in [
            ("first boot", vec![], "[ 1.0] k1", Value::Null),
            // full when the log was started afresh: only its older half
            (
                "not started again",
                vec![(".old", kernel)],
                "[ 1.0] k1",
                Value::Null,
            ),
            ("saved", vec![("", kernel)], kernel.trim_end(), json!(56)),
        ] {
            for (half, text) in files {
                write(&root, &format!("{saved}{half}"), text);
            }
            let ask = json!({"kind": "kernel", "hide_banip": true});
            let got = call(&client, ask).await;
            let lines = got["lines"].as_array().unwrap();
            assert_eq!(lines.last(), Some(&json!(line)), "{what}");
            let st: Value = client
                .call("milkflint.logs", "status", &json!({}))
                .await
                .unwrap();
            assert_eq!(
                (&st["persist"], &st["system_bytes"]),
                (&json!(true), &size),
                "{what}"
            );
        }
    }

    /// More than is taken of a program's output: the line it was cut in
    /// isn't given as if it were whole.
    #[tokio::test]
    async fn a_line_cut_at_the_limit_is_left_out() {
        let cut = |stdout: &str| Output {
            truncated: true,
            ..Output::ok(stdout)
        };
        let runner = FakeRunner::new()
            .answer("/bin/dmesg", cut("[1] k1\n[2] k2\n[3] k"))
            .answer("/bin/dmesg", cut("[1] k1\n[2] k2\n"))
            .answer("/bin/dmesg", cut("[1] k"));
        let (_d, _root, _f, _s, client) = setup(runner).await;
        let ask = json!({"kind": "kernel", "lines": 2});
        for want in [
            json!(["[1] k1", "[2] k2"]),
            json!(["[1] k1", "[2] k2"]),
            json!([]),
        ] {
            assert_eq!(call(&client, ask.clone()).await["lines"], want);
        }
    }

    /// Its last lines, from the RAM log and from a kept one that has no
    /// older half yet; bytes that aren't UTF-8 don't lose the line.
    #[tokio::test]
    async fn the_last_of_banips_lines() {
        let said = b"x banIP-1[2]: a\nx banIP-1[2]: b\nx banIP-1[2]: \xff cut".to_vec();
        let runner = FakeRunner::new().answer("/sbin/logread -e banIP-", Output::ok(said.clone()));
        let (_d, root, _f, _s, client) = setup(runner).await;
        let want = json!(["x banIP-1[2]: b", "x banIP-1[2]: \u{fffd} cut"]);
        let ask = json!({"kind": "banip", "lines": 2});
        assert_eq!(call(&client, ask.clone()).await["lines"], want);
        write(
            &root,
            "/etc/config/milkflint",
            "config logs 'logs'\n\toption persist '1'\n",
        );
        std::fs::create_dir_all(root.path(DISK)).unwrap();
        std::fs::write(root.path(format!("{DISK}/system.log")), said).unwrap();
        assert_eq!(call(&client, ask).await["lines"], want);
    }

    /// Left out before the last lines are taken, from each place a log is
    /// read; its own log keeps them.
    #[tokio::test]
    async fn banip_hidden_from_the_system_and_kernel_logs() {
        const DROP: &str = "banIP/inbound/drop/x.v4: IN=eth1";
        const DAY: &str = "Thu Dec 31 12:00:00 2026";
        let drop = format!("{DAY} kern.warn kernel: [ 9.5] {DROP}\n");
        let run = format!("{DAY} user.info banIP-1.9[7]: run\n");
        let lookup = format!("{DAY} daemon.info dnsmasq[5]: 12 1.2.3.4/53 query[A] a from b\n");
        let said = |t: &str| format!("{DAY} daemon.info x: {t}\n");
        let log = [
            said("a"),
            said("b"),
            run.clone(),
            lookup.clone(),
            drop.repeat(3),
        ]
        .concat();
        let runner = FakeRunner::new()
            .answer("/sbin/logread -l 2", Output::ok(drop.repeat(2)))
            .answer("/sbin/logread", Output::ok(log.clone()))
            .answer("/sbin/logread", Output::ok(log.clone()))
            .answer(
                "/bin/dmesg",
                Output::ok(format!(
                    "[ 1.0] k1\n[ 2.0] k2\n[ 9.5] {DROP}\n[ 9.6] {DROP}\n"
                )),
            );
        let (_d, root, _f, _s, client) = setup(runner).await;
        let system = |hide: bool| json!({"kind": "system", "lines": 2, "hide_banip": hide});
        let line = |t: &str| said(t).trim_end().to_owned();
        let shown = call(&client, system(false)).await;
        assert_eq!(shown["lines"], json!([drop.trim_end(), drop.trim_end()]));
        let got = call(&client, system(true)).await;
        assert_eq!(got["lines"], json!([line("b"), lookup.trim_end()]));
        let kernel = json!({"kind": "kernel", "lines": 2, "hide_banip": true});
        let got = call(&client, kernel).await;
        assert_eq!(got["lines"], json!(["[ 1.0] k1", "[ 2.0] k2"]));
        // with the DNS log on, the lookups go too
        let logs = |options: &str| format!("config logs 'logs'\n{options}");
        write(&root, "/etc/config/milkflint", &logs("\toption dns '1'\n"));
        let got = call(&client, system(true)).await;
        assert_eq!(got["lines"], json!([line("a"), line("b")]));
        // the saved log, over both its halves
        write(
            &root,
            "/etc/config/milkflint",
            &logs("\toption persist '1'\n"),
        );
        let saved = format!("{DISK}/system.log");
        write(&root, &format!("{saved}.old"), &said("a"));
        write(&root, &saved, &format!("{}\n{}", said("b"), run.repeat(3)));
        let got = call(&client, system(true)).await;
        assert_eq!(got["lines"], json!([line("a"), line("b")]));
        let got = call(&client, system(false)).await;
        assert_eq!(got["lines"], json!([run.trim_end(), run.trim_end()]));
        let banip = json!({"kind": "banip", "lines": 1, "hide_banip": true});
        let got = call(&client, banip).await;
        assert_eq!(got["lines"], json!([run.trim_end()]));
    }

    #[test]
    fn banips_lines_may_be_in_the_log_once_it_is_on_or_has_run() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        let host = Host::new(root.clone(), FakeRunner::new(), FakeClock::new(0));
        let set = |v: &str| format!("config banip 'global'\n\toption ban_enabled '{v}'\n");
        assert!(!banip_logs(&host));
        write(&root, "/etc/config/banip", &set("0"));
        assert!(!banip_logs(&host));
        write(&root, "/etc/config/banip", &set("1"));
        assert!(banip_logs(&host));
        // turned off since: what it logged is still there
        write(&root, "/etc/config/banip", &set("0"));
        write(&root, BANIP_RUN, "{}");
        assert!(banip_logs(&host));
    }

    #[tokio::test]
    async fn radar_lines_without_their_epoch() {
        let (_d, root, _f, _s, client) = setup(FakeRunner::new()).await;
        write(
            &root,
            kept::RADAR_LOG_RAM,
            "Sun Nov 29 18:52:01 2026 [1795978321.057] phy1-ap0: DFS-CAC-START\n",
        );
        let got = call(&client, json!({"kind": "radar"})).await;
        assert_eq!(
            got["lines"],
            json!(["Sun Nov 29 18:52:01 2026 phy1-ap0: DFS-CAC-START"])
        );
    }

    #[tokio::test]
    async fn a_long_debug_log_fits_one_reply() {
        let (_d, root, _f, _s, client) = setup(FakeRunner::new()).await;
        let mut text = String::new();
        for i in 1..=5000 {
            std::fmt::Write::write_fmt(
                &mut text,
                format_args!("ui-test long line {i:04} {}\n", "x".repeat(227)),
            )
            .unwrap();
        }
        write(&root, "/tmp/milkflint-logs/debug.log", &text);
        let got = call(&client, json!({"kind": "debug", "lines": 5000})).await;
        let lines = got["lines"].as_array().unwrap();
        assert_eq!(got["truncated"], true);
        assert!(lines.len() < 5000);
        assert!(
            lines
                .last()
                .unwrap()
                .as_str()
                .unwrap()
                .starts_with("ui-test long line 5000 ")
        );
    }

    #[tokio::test]
    async fn crashes_and_status() {
        const NAME: &[(&str, ArgType)] = &[("name", ArgType::String)];
        let runner = FakeRunner::new()
            .answer("/bin/dmesg", Output::ok("[ 1.0] BUG: KFENCE: use-after-free read in f\n[ 1.0] at x\n[ 1.0] ==================================================================\n"))
            .answer("/bin/dmesg", Output::ok("[ 1.0] BUG: KFENCE: use-after-free read in f\n"));
        let (_d, root, fake, _s, client) = setup(runner).await;
        write(&root, "/etc/TZ", "UTC0\n");
        write(&root, "/sys/fs/pstore/dmesg-ramoops-0", "Oops\n\npanic\n");
        let running = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let procd = Arc::clone(&running);
        let list = move |_: Call, asked: Value| {
            assert_eq!(asked, json!({ "name": "milkflint-logs" }));
            let on = procd.load(std::sync::atomic::Ordering::Relaxed);
            let reply = json!({ "milkflint-logs": { "instances": { "main": { "running": on } } } });
            std::future::ready(Ok::<_, HandlerError>(reply))
        };
        let service = Object::new("service").method("list", NAME, list);
        let procd = Bus::start_at(fake.path(), vec![service]);
        procd.connected(Duration::from_secs(5)).await.unwrap();
        let got = call(&client, json!({"kind": "crash", "lines": 20})).await;
        let lines: Vec<String> = serde_json::from_value(got["lines"].clone()).unwrap();
        assert!(
            lines[0].starts_with("---- dmesg-ramoops-0: the kernel log of a crash, recorded "),
            "{lines:?}"
        );
        assert_eq!(&lines[1..3], ["Oops", "panic"]);
        assert_eq!(
            lines[3],
            "---- a memory error KFENCE caught (the kernel kept running), from the kernel log since the last restart ----"
        );
        assert_eq!(lines.len(), 7);
        let st: Value = client
            .call("milkflint.logs", "status", &json!({}))
            .await
            .unwrap();
        assert_eq!(st["crash_reports"], 1);
        assert_eq!(st["memory_reports"], 1);
        assert_eq!(st["kfence_active"], Value::Null);
        assert_eq!(st["recording"], false);
        assert_eq!(st["dir"], RAM);
        assert_eq!(st["banip"], false);
        assert_eq!(st["system_bytes"], Value::Null);
        assert_eq!(st["wifi_bytes"], 0);
        assert_eq!(st["debug_bytes"], Value::Null);
        running.store(true, std::sync::atomic::Ordering::Relaxed);
        let st: Value = client
            .call("milkflint.logs", "status", &json!({}))
            .await
            .unwrap();
        assert_eq!(st["recording"], true);
    }

    #[tokio::test]
    async fn memory_errors_from_before_the_last_restart() {
        // (no dmesg: nothing is asked of the kernel's own buffer)
        let (_d, root, _f, _s, client) = setup(FakeRunner::new()).await;
        write(
            &root,
            "/etc/config/milkflint",
            "config logs 'logs'\n\toption persist '1'\n",
        );
        write(
            &root,
            "/root/milkflint-logs/system.log.old",
            "Sun kern.err kernel: BUG: KFENCE: out-of-bounds write in g\nSun user.info x: BUG: KFENCE: not the kernel's\n",
        );
        write(
            &root,
            "/root/milkflint-logs/system.log",
            "Sun kern.err kernel: at g+0x1\nSun kern.err kernel: ====================\nSun kern.info kernel: after\n",
        );
        let got = call(&client, json!({"kind": "crash"})).await;
        assert_eq!(
            got["lines"],
            json!([
                "---- a memory error KFENCE caught (the kernel kept running), from the saved kernel log ----",
                "Sun kern.err kernel: BUG: KFENCE: out-of-bounds write in g",
                "Sun kern.err kernel: at g+0x1",
                "Sun kern.err kernel: ===================="
            ])
        );
        let st: Value = client
            .call("milkflint.logs", "status", &json!({}))
            .await
            .unwrap();
        assert_eq!(st["memory_reports"], 1);
        assert_eq!(st["dir"], DISK);
        assert!(st["system_bytes"].as_u64() > Some(200));
    }

    #[test]
    fn settings_as_the_plugin_read_them() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        let s = Settings::load(&root);
        assert!(!s.persist && s.wifi && s.channel && s.radar && !s.dns && !s.kfence);
        write(
            &root,
            "/etc/config/milkflint",
            "config logs 'logs'\n\toption wifi '0'\n\tlist persist '1'\n\toption kfence '1'\n",
        );
        let s = Settings::load(&root);
        assert!(!s.wifi && !s.persist && s.kfence);
    }

    #[test]
    fn tails_of_files_read_from_their_end() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("f");
        let mut text = Vec::new();
        for i in 0..50_000 {
            text.extend_from_slice(format!("line {i}\n").as_bytes());
        }
        std::fs::write(&p, &text).unwrap();
        assert_eq!(tail_file(&p, 2).unwrap(), [b"line 49998", b"line 49999"]);
        let all = tail_file(&p, 60_000).unwrap();
        assert_eq!(all.len(), 50_000);
        assert_eq!(
            (all[0].as_slice(), all[7].as_slice()),
            (&b"line 0"[..], &b"line 7"[..])
        );
        std::fs::write(&p, "a\nb").unwrap();
        assert_eq!(tail_file(&p, 1).unwrap(), [b"b"]);
        assert_eq!(tail_file(&p, 0).unwrap(), [b""; 0]);
        std::fs::write(&p, "").unwrap();
        assert_eq!(tail_file(&p, 1).unwrap(), [b""; 0]);
        assert_eq!(tail_file(&dir.path().join("none"), 1), None);
    }

    /// Lines, and runs of empty ones, that end anywhere about where one
    /// chunk read meets the next: as many as asked for, each of them whole.
    #[test]
    fn a_tail_is_the_same_wherever_its_chunks_meet() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("f");
        let long = "x".repeat(150_000);
        for end in 0..6 {
            for blanks in [1, 2, 3, 65_536, 65_537] {
                let gap = "\n".repeat(blanks);
                let last = "z".repeat(65_536 - end);
                let text = format!("one{gap}two{gap}{long}{gap}{last}{gap}");
                std::fs::write(&p, &text).unwrap();
                let all = ["one", "two", &long, &last];
                for n in 1..=5 {
                    let got = tail_file(&p, n).unwrap();
                    let want = &all[4_usize.saturating_sub(n)..];
                    assert!(
                        got == want.iter().map(|l| l.as_bytes()).collect::<Vec<_>>(),
                        "{end} {blanks} {n}"
                    );
                }
            }
        }
    }
}
