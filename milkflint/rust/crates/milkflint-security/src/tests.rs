//! What several features' tests share.

use std::io;
use std::time::Duration;

use milkflint_sys::signal::Signal;
use milkflint_sys::uci::fake;
use milkflint_sys::{Cmd, FakeRunner, Lines, Output, RawLines, Root, Runner, SystemRunner};
use milkflint_ubus::testing::FakeUbusd;
use milkflint_ubus::{Bus, Call, HandlerError, NO_ARGS, Object};
use serde_json::{Value, json};

type Act = Box<dyn Fn(&Cmd) + Send + Sync>;

/// A [`FakeRunner`] some of whose programs do something too: a builder that
/// writes its index, an init whose stop ends a process.
#[derive(Default)]
pub(crate) struct Doing {
    pub(crate) fake: FakeRunner,
    acts: Vec<(&'static str, Act)>,
    quiet: Option<&'static str>,
    saves_in: Option<Root>,
}

impl std::fmt::Debug for Doing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.fake.fmt(f)
    }
}

impl Doing {
    pub(crate) fn new(fake: FakeRunner) -> Self {
        Self {
            fake,
            acts: Vec::new(),
            quiet: None,
            saves_in: None,
        }
    }

    /// `uci batch` changes the configs under `root`, and complains as the
    /// router's does.
    pub(crate) fn saving(mut self, root: &Root) -> Self {
        self.saves_in = Some(root.clone());
        self
    }

    /// Every command whose [`Cmd::display`] starts with `prefix` does `act`
    /// before it answers.
    pub(crate) fn on(
        mut self,
        prefix: &'static str,
        act: impl Fn(&Cmd) + Send + Sync + 'static,
    ) -> Self {
        self.acts.push((prefix, Box::new(act)));
        self
    }

    /// The program whose command starts with `prefix` runs on and says
    /// nothing, as `logread -f` does on a quiet router.
    pub(crate) const fn quiet(mut self, prefix: &'static str) -> Self {
        self.quiet = Some(prefix);
        self
    }

    fn act(&self, cmd: &Cmd) {
        let line = cmd.display();
        for (_, act) in self.acts.iter().filter(|(p, _)| line.starts_with(p)) {
            act(cmd);
        }
    }
}

impl Runner for Doing {
    async fn run(&self, cmd: Cmd) -> io::Result<Output> {
        self.act(&cmd);
        if let Some(root) = &self.saves_in
            && cmd.display() == "/sbin/uci batch"
        {
            return Ok(fake::batch(root, &cmd.stdin_text(), None));
        }
        self.fake.run(cmd).await
    }

    fn lines(&self, cmd: Cmd) -> io::Result<Lines> {
        self.act(&cmd);
        if self.quiet.is_some_and(|p| cmd.display().starts_with(p)) {
            return SystemRunner.lines(Cmd::new("/bin/sleep").arg("60"));
        }
        self.fake.lines(cmd)
    }

    fn raw_lines(&self, cmd: Cmd) -> io::Result<RawLines> {
        self.act(&cmd);
        self.fake.raw_lines(cmd)
    }

    fn start(&self, cmd: Cmd) -> io::Result<()> {
        self.act(&cmd);
        self.fake.start(cmd)
    }
}

/// `objects` served on a pretend ubusd, and a client of it.
pub(crate) async fn served(objects: Vec<Object>) -> (FakeUbusd, Bus, Bus) {
    let fake = FakeUbusd::start().unwrap();
    let server = Bus::start_at(fake.path(), objects);
    server.connected(Duration::from_secs(5)).await.unwrap();
    let client = Bus::start_at(fake.path(), Vec::new());
    client.connected(Duration::from_secs(5)).await.unwrap();
    (fake, server, client)
}

/// Waits until `done`; fails when it isn't within ten seconds.
pub(crate) async fn until(mut done: impl FnMut() -> bool) {
    let waited = tokio::time::Instant::now();
    while !done() {
        assert!(waited.elapsed() < Duration::from_secs(10), "it never came");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

/// A signal to this very process, which must listen for it by now.
pub(crate) fn signal_self(signal: Signal) {
    milkflint_sys::signal::send_pid(i64::from(std::process::id()), signal);
}

/// netifd, with the home network `192.168.1.1/24` on its `lan`.
pub(crate) fn netifd() -> Object {
    Object::new("network.interface").method("dump", NO_ARGS, |_: Call, (): ()| async move {
        Ok::<Value, HandlerError>(json!({ "interface": [
            { "interface": "lan", "up": true, "l3_device": "br-lan",
              "ipv4-address": [ { "address": "192.168.1.1", "mask": 24 } ] },
        ] }))
    })
}

/// Has every write of `path` fail from now on, as on a full flash: it can
/// still be read, and what is there stays.
///
/// A folder's permissions alone would not stop a test that runs as root.
pub(crate) fn full_flash(root: &Root, path: &str) {
    let at = root.path(path);
    std::fs::create_dir_all(at.parent().unwrap()).unwrap();
    std::fs::create_dir_all(root.full_marker(path)).unwrap();
}

#[test]
fn simulated_full_flash_stays_full_across_retries_and_unrelated_writes() {
    let dir = tempfile::tempdir().unwrap();
    let root = Root::at(dir.path());
    root.write_atomic("/settings", b"before", 0o600).unwrap();
    full_flash(&root, "/settings");
    for _ in 0..32 {
        root.write_atomic("/other", b"ok", 0o600).unwrap();
        assert_eq!(
            root.write_atomic("/settings", b"after", 0o600)
                .unwrap_err()
                .kind(),
            io::ErrorKind::StorageFull
        );
    }
    assert_eq!(root.read_or_empty("/settings"), "before");
}

/// Whether this is the container `rust/coverage` runs the tests in, where a
/// tool may be run on the system itself.
pub(crate) fn in_container() -> bool {
    std::env::var_os("MILKFLINT_LINUX").is_some()
}

/// What the daemon serves for these features, by name.
#[test]
fn the_objects_on_the_bus() {
    use crate::{adguardhome, banip, device_control, dns, dnsfilter, https};
    let all = [
        adguardhome::service::objects(),
        banip::service::objects(),
        device_control::service::objects(),
        dns::objects(),
        dnsfilter::service::objects(),
        https::objects(),
    ];
    let names: Vec<String> = all.iter().flatten().map(|o| o.name().to_owned()).collect();
    assert_eq!(
        names,
        [
            "milkflint.adguardhome",
            "milkflint.banip",
            "milkflint.devicecontrol",
            "milkflint.dns",
            "milkflint.dnsfilter",
            "milkflint.https"
        ]
    );
}

/// The tools as the inits and the package updater run them, on the system's
/// own files: only in the container, whose system nobody minds.
#[test]
fn the_tools_on_a_system_without_the_features() {
    use crate::{adguardhome, banip, dnsfilter};
    if !in_container() {
        return;
    }
    let args = |words: &[&str]| {
        words
            .iter()
            .map(Into::into)
            .collect::<Vec<std::ffi::OsString>>()
    };
    let root = Root::system();
    let mut out = Vec::new();

    // no filter there: nothing to update, its settings written all the same
    assert_eq!(dnsfilter::main(&args(&["prepare"]), &mut out), 0);
    assert!(root.exists(dnsfilter::model::SETTINGS));
    assert_eq!(dnsfilter::main(&args(&["update", "now"]), &mut out), 0);
    assert_eq!(out, b"");
    assert_eq!(dnsfilter::main(&args(&["update"]), &mut out), 2);
    assert!(out.starts_with(b"usage: dnsfilter prepare"));

    // the hooks: AdGuard Home's redirect is paused, banIP has no settings
    out.clear();
    for hook in [adguardhome::pkg_hook::main, banip::service::pkg_hook::main] {
        assert_eq!(hook(&args(&[]), &mut out), 2);
        assert_eq!(hook(&args(&["before", "1.0"]), &mut out), 0);
        assert_eq!(hook(&args(&["other", "1.0"]), &mut out), 2);
    }
    assert_eq!(out, b"");
    assert!(root.exists(adguardhome::model::PAUSE));

    // no banIP: nothing to keep in step; no such package
    assert_eq!(banip::service::sync::main(&args(&["custom"])), 0);
    assert!(root.exists(banip::service::OWN_FEEDS));
    assert_eq!(banip::service::sync::main(&args(&[])), 0);
    assert_eq!(banip::service::install::main(&args(&["other"])), 2);
    // no log to follow
    let ended = tokio::runtime::Runtime::new().unwrap().block_on(async {
        banip::service::monitor::run_until(Box::pin(std::future::pending())).await
    });
    assert_eq!(ended, 1);

    // the firewall's rules noted, and compared after a change
    let config = |forwarding: &str| {
        let zones = "config zone\n\toption name 'a'\nconfig zone\n\toption name 'b'\n";
        std::fs::create_dir_all("/etc/config").unwrap();
        std::fs::write("/etc/config/firewall", format!("{zones}{forwarding}")).unwrap();
    };
    let policy = || root.read_or_empty("/var/run/milkflint/firewall-policy.json");
    config("config forwarding\n\toption src 'a'\n\toption dest 'b'\n");
    assert_eq!(crate::firewall_cut::main(&args(&["init"])), 0);
    assert!(policy().contains(r#""forwardings":[{"src":"a""#));
    config("");
    assert_eq!(crate::firewall_cut::main(&[]), 0);
    assert!(policy().contains(r#""forwardings":[]"#));
}

/// The CGIs read their request from the environment; there is none here.
#[test]
fn a_cgi_without_a_request_answers_what_it_takes() {
    use crate::{adguardhome, device_control};
    for main in [adguardhome::cgi::main, device_control::cgi::main] {
        let mut out = Vec::new();
        assert_eq!(main(&mut out), 0);
        let text = String::from_utf8(out).unwrap();
        assert!(text.starts_with("Status: 405 "), "{text}");
    }
    // the VPN's dnsproxy: no tunnel in the settings, no arguments
    let mut out = Vec::new();
    assert_eq!(adguardhome::vpn_args::main(&mut out), 0);
    assert_eq!(out, b"");
}
