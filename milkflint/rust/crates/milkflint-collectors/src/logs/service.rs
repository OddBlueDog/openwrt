//! `milkflint.logs`' handlers: the files and programs they read.

pub mod counters;
pub mod keeper;
pub mod sample;

use std::collections::VecDeque;
use std::io::{BufRead, Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use milkflint_sys::uci::{Uci, UciValue};
use milkflint_sys::{Cmd, Host, Root, Runner, Tz, kept};
use milkflint_ubus::{Call, HandlerError, NO_ARGS, Object};
use serde_json::{Value, json};

use super::model::lines::{dnsmasq_lookup_line, has, without_epoch};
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

/// The last `n` lines of a file, as `tail -n` (`None`: no such file),
/// read from its end in `O(bytes_read)`.
fn tail_file(path: &Path, n: usize) -> Option<Vec<u8>> {
    const CHUNK: u64 = 64 * 1024;
    let mut f = std::fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    let mut chunks: Vec<Vec<u8>> = Vec::new();
    let mut total_bytes: usize = 0;
    let mut lines: usize = 0;
    let mut pos = len;
    while pos > 0 && lines < n {
        let step = pos.min(CHUNK);
        pos = pos.saturating_sub(step);
        let _ = f.seek(SeekFrom::Start(pos)).ok()?;
        let mut chunk = vec![0_u8; usize::try_from(step).unwrap_or(0)];
        f.read_exact(&mut chunk).ok()?;
        let count_slice = if chunks.is_empty() {
            chunk.strip_suffix(b"\n").unwrap_or(&chunk)
        } else {
            &chunk
        };
        lines = lines.saturating_add(memchr::memchr_iter(b'\n', count_slice).count());
        total_bytes = total_bytes.saturating_add(chunk.len());
        chunks.push(chunk);
    }
    let mut buf = Vec::with_capacity(total_bytes);
    for chunk in chunks.into_iter().rev() {
        buf.extend_from_slice(&chunk);
    }
    Some(read::tail(&buf, n).to_vec())
}

/// The plugin's `tail(path, n)`: the last `n` non-empty lines of `path`'s
/// tail, then of `<path>.old`'s for the rest.
fn tail_two(root: &Root, path: &str, n: usize) -> Vec<Vec<u8>> {
    let cur = tail_file(&root.path(path), n).unwrap_or_default();
    let mut lines: Vec<Vec<u8>> = read::nonempty(&cur).map(<[u8]>::to_vec).collect();
    if lines.len() >= n {
        return lines;
    }
    let rest = n.saturating_sub(lines.len());
    let old = tail_file(&root.path(format!("{path}.old")), rest).unwrap_or_default();
    let mut out: Vec<Vec<u8>> = read::nonempty(&old).map(<[u8]>::to_vec).collect();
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

/// `cat <path>.old <path> | grep <needle> | tail -n <n>`, empty lines left
/// out.
fn grep_saved(root: &Root, path: &str, needle: &[u8], n: usize) -> Vec<Vec<u8>> {
    let mut last: VecDeque<Vec<u8>> = VecDeque::with_capacity(n.min(5000));
    each_saved_line(root, path, |l| {
        if has(l, needle) {
            if last.len() == n {
                drop(last.pop_front());
            }
            last.push_back(l.to_vec());
        }
    });
    last.into_iter().filter(|l| !l.is_empty()).collect()
}

/// The last `n` non-empty lines of a program's output (`<cmd> | tail -n
/// <n>`), the lines `keep` says yes to.
async fn tail_of<R: Runner>(
    host: &Host<R>,
    cmd: Cmd,
    n: usize,
    keep: impl Fn(&[u8]) -> bool,
) -> Vec<Vec<u8>> {
    let out = host
        .run(cmd.max_stdout(MAX_OUTPUT).timeout(Duration::from_secs(20)))
        .await
        .map_or_else(Vec::new, |o| o.stdout);
    let kept: Vec<&[u8]> = out.split(|b| *b == b'\n').filter(|l| keep(l)).collect();
    // tail's lines: a final newline doesn't make one more
    let total = if out.ends_with(b"\n") || out.is_empty() {
        kept.len()
            .saturating_sub(usize::from(kept.last().is_some_and(|l| l.is_empty())))
    } else {
        kept.len()
    };
    kept.into_iter()
        .take(total)
        .skip(total.saturating_sub(n))
        .filter(|l| !l.is_empty())
        .map(<[u8]>::to_vec)
        .collect()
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
    let saved = format!("{DISK}/system.log");
    if s.persist && host.root.exists(&saved) {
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
    let saved = format!("{DISK}/system.log");
    let persisted = s.persist && root.exists(&saved);
    let lines = match kind {
        "wifi" | "debug" | "dns" => {
            let path = format!("{}/{kind}.log", s.dir());
            let root = root.clone();
            tokio::task::spawn_blocking(move || tail_two(&root, &path, n))
                .await
                .unwrap_or_default()
        }
        // "<ctime> [<epoch>.<ms>] <interface>: <event>": without the
        // epoch, which is only there for the radar log's own restarts
        "radar" => {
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
        "crash" => crash_lines(host, &s, n).await,
        // banIP's own lines (its runs); its drops are on its page
        "banip" if persisted => {
            let root = root.clone();
            tokio::task::spawn_blocking(move || grep_saved(&root, &saved, b" banIP-", n))
                .await
                .unwrap_or_default()
        }
        "banip" => tail_of(host, Cmd::new(LOGREAD).args(["-e", "banIP-"]), n, |_| true).await,
        "kernel" if persisted => {
            let root = root.clone();
            tokio::task::spawn_blocking(move || grep_saved(&root, &saved, b" kernel: ", n))
                .await
                .unwrap_or_default()
        }
        _ if persisted => {
            let root = root.clone();
            tokio::task::spawn_blocking(move || tail_two(&root, &saved, n))
                .await
                .unwrap_or_default()
        }
        "kernel" => tail_of(host, Cmd::new(DMESG), n, |_| true).await,
        // with the DNS log on, dnsmasq logs every lookup: the keeper keeps
        // those out of system.log, and they're left out here
        _ if s.dns => tail_of(host, Cmd::new(LOGREAD), n, |l| !dnsmasq_lookup_line(l)).await,
        _ => {
            tail_of(
                host,
                Cmd::new(LOGREAD).args(["-l".to_owned(), n.to_string()]),
                usize::MAX,
                |_| true,
            )
            .await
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
        kfence: s.kfence,
        kfence_active: kfence_active(root),
        recording,
        dir,
        system_bytes: s
            .persist
            .then(|| bytes(root, &format!("{DISK}/system.log"))),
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
        // as `tail -n 2 wifi.log.old`: the empty line counts, then goes
        let got = call(&client, json!({"kind": "wifi", "lines": 4})).await;
        assert_eq!(
            got,
            json!({"lines": ["o3", "n1", "n2"], "truncated": false})
        );
        let got = call(&client, json!({"kind": "wifi", "lines": 5})).await;
        assert_eq!(
            got,
            json!({"lines": ["o2", "o3", "n1", "n2"], "truncated": false})
        );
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
        assert_eq!(tail_file(&p, 2).unwrap(), b"line 49998\nline 49999\n");
        assert_eq!(tail_file(&p, 60_000).unwrap(), text);
        std::fs::write(&p, "a\nb").unwrap();
        assert_eq!(tail_file(&p, 1).unwrap(), b"b");
        assert_eq!(tail_file(&dir.path().join("none"), 1), None);
    }
}
