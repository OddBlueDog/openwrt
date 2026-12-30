//! What the DNS filter's tools and monitor do to the system: its files,
//! the front's settings, the schedule in root's crontab, and the control
//! socket.

use std::ops::Deref;
use std::time::Duration;

use mfdns_ctl::{Request, Response};
use milkflint_sys::vpn::{Configs, ForwarderMode, forwarders};
use milkflint_sys::{Cmd, Host, Runner, SystemRunner, uci};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::UnixStream;

use super::model::{
    self, BUILD_DIR, BUILD_USER, CRON, FRONT_DIR, FRONT_USER, JOB_DIR, SETTINGS, SETTINGS_DIR,
    TunnelPort,
};
use super::policies;
use crate::apps::{KEPT_PATH, KeptFile};

/// The front's program name, as `/proc/<pid>/comm` has it.
pub(super) const FRONT_COMM: &str = "milkflint-dns";

/// Where the filter's tools and monitor reach the system.
#[derive(Debug)]
pub struct Env<R = SystemRunner>(pub Host<R>);

impl<R> Deref for Env<R> {
    type Target = Host<R>;

    fn deref(&self) -> &Host<R> {
        &self.0
    }
}

impl Env<SystemRunner> {
    /// The router's.
    pub fn system() -> Self {
        Self(Host::system())
    }
}

impl<R: Runner> Env<R> {
    /// Who is kept from which apps, as Device control's service last wrote
    /// it, with the times to come moved to the steady clock, the one the
    /// front reads.
    pub fn kept(&self) -> KeptFile {
        let mut kept: KeptFile = self
            .root
            .read(KEPT_PATH)
            .ok()
            .flatten()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        let now = self.now();
        let steady = self.steady();
        for of in kept.values_mut().filter(|of| of.soon != 0) {
            of.soon_at = steady.saturating_add(of.soon_at.saturating_sub(now).max(0));
        }
        kept
    }

    /// The people and networks with choices of their own, now.
    pub fn groups(&self) -> Vec<policies::Group> {
        policies::groups(self.uci("milkflint").as_ref(), &self.kept())
    }

    /// A line in the system log, as `logger -t dnsfilter` writes it:
    /// counts and states, never a name, an address or a list's address.
    pub async fn log(&self, line: &str) {
        self.0.log("dnsfilter", line).await;
    }

    /// Gives `path` to `owner` (`user:group`): a link itself, never what
    /// it points to.
    pub async fn chown(&self, owner: &str, path: &str) -> bool {
        let path = self.root.path(path);
        let cmd = Cmd::new("/bin/chown")
            .arg("-h")
            .arg(owner)
            .arg(path)
            .timeout(Duration::from_secs(10));
        self.succeeds(cmd).await
    }

    /// Sets `path`'s mode.
    pub fn chmod(&self, path: &str, mode: u32) {
        use std::os::unix::fs::PermissionsExt as _;
        drop(std::fs::set_permissions(
            self.root.path(path),
            std::fs::Permissions::from_mode(mode),
        ));
    }

    /// The directories the roles work in, each its own user's alone, and
    /// the ones the front reads, root's.
    pub async fn prepare(&self) {
        for (dir, user, mode) in [
            (FRONT_DIR, FRONT_USER, 0o750),
            (BUILD_DIR, BUILD_USER, 0o700),
        ] {
            self.root.mkdir_all(dir);
            let _: bool = self.chown(&format!("{user}:{user}"), dir).await;
            self.chmod(dir, mode);
        }
        self.root.mkdir_all("/var/run/milkflint");
        self.root.mkdir_all(SETTINGS_DIR);
        self.chmod(SETTINGS_DIR, 0o755);
        // the job: root's, read by the builder's group alone
        self.root.mkdir_all(JOB_DIR);
        let _: bool = self.chown(&format!("root:{BUILD_USER}"), JOB_DIR).await;
        self.chmod(JOB_DIR, 0o750);
        self.root.mkdir_all("/etc/milkflint/dnsfilter");
    }

    /// The VPN tunnels whose DNS forwarder runs, as the VPN service chooses
    /// them (its settings and its watchers' state files), with their front
    /// ports.
    ///
    /// Not one whose forwarder only refuses while the tunnel is down, with
    /// "Use VPN's DNS" off: its down table sends the lookups there before
    /// the filter's sees them, and a port more would have the front started
    /// again at every drop.
    pub fn tunnels(&self) -> Vec<TunnelPort> {
        let cfg = Configs::load(&self.root);
        let running = forwarders(&cfg, |t| self.root.read(t.state_file()).ok().flatten());
        let tunnels: Vec<_> = running
            .into_iter()
            .filter(|(t, mode)| *mode == ForwarderMode::Normal || cfg.use_vpn_dns(t))
            .map(|(t, _)| t)
            .collect();
        model::tunnel_ports(&tunnels)
    }

    /// Writes the front's settings from UCI, and gives their ports in a
    /// word: the monitor starts the front again when it changes, as the
    /// front opens its ports only at its start. None if they can't be
    /// written, or a config they come from can't be read: the front keeps
    /// those it has.
    pub fn write_settings(&self, tunnels: &[TunnelPort]) -> Option<String> {
        let unread = uci::unreadable(&self.root, &["milkflint", "dhcp", "system"]).is_some();
        if unread && self.root.exists(SETTINGS) {
            return None;
        }
        let config = model::front_config(
            self.uci("milkflint").as_ref(),
            self.uci("dhcp").as_ref(),
            self.uci("system").as_ref(),
            tunnels,
        );
        self.root.mkdir_all(SETTINGS_DIR);
        self.root
            .write_atomic(SETTINGS, &config.encode(), 0o644)
            .ok()
            .map(|()| model::ports_word(&config))
    }

    /// The schedule's block in root's crontab, as the settings want it:
    /// none while the filter is off (`on` false: not wanted, as in an
    /// access point) or the schedule is `never`. It stays as it is while
    /// they can't be read.
    pub async fn sync_schedule(&self, on: bool) {
        if on && uci::unreadable(&self.root, &["milkflint"]).is_some() {
            return;
        }
        let milkflint = self.uci("milkflint");
        let m = milkflint.as_ref();
        let spec = (on && model::enabled(m))
            .then(|| {
                let get = |o: &str| m.and_then(|p| p.get_str("dnsfilter", o));
                let schedule = get("schedule").unwrap_or("daily");
                milkflint_sys::schedule::cron_spec(Some(schedule), get("time"), get("day"))
            })
            .flatten();
        let line = spec.map(|s| format!("{s} /usr/libexec/milkflint/dnsfilter update scheduled"));
        crate::crontab::sync(self, CRON, line.as_deref()).await;
    }

    /// The front's process, from its procd instance's pid: the jail's
    /// child when it runs in one, else the instance itself.
    pub fn front_process(&self, instance: u32) -> Option<u32> {
        let comm = |pid: u32| self.root.read_line(format!("/proc/{pid}/comm"));
        if comm(instance).as_deref() == Some(FRONT_COMM) {
            return Some(instance);
        }
        self.root.list("/proc").into_iter().find_map(|entry| {
            let pid: u32 = entry.parse().ok()?;
            let stat = self.root.read_line(format!("/proc/{pid}/stat"))?;
            (model::stat_parent(&stat) == Some(instance)
                && comm(pid).as_deref() == Some(FRONT_COMM))
            .then_some(pid)
        })
    }

    /// Asks the front `request` over its control socket, within
    /// `within`: `None` if it is not there or does not answer in time.
    pub async fn ask(&self, request: &Request, within: Duration) -> Option<Response> {
        let path = self.root.path(model::CONTROL);
        let exchange = async {
            let mut stream = UnixStream::connect(path).await.ok()?;
            stream.write_all(&request.encode()).await.ok()?;
            let mut prefix = [0_u8; mfdns_ctl::PREFIX_LEN];
            let _: usize = stream.read_exact(&mut prefix).await.ok()?;
            let len = mfdns_ctl::frame_len(prefix).ok()?;
            let mut body = vec![0_u8; len];
            let _: usize = stream.read_exact(&mut body).await.ok()?;
            Response::decode(&body).ok()
        };
        tokio::time::timeout(within, exchange).await.ok().flatten()
    }
}
