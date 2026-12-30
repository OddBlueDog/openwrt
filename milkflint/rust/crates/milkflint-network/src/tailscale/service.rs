//! What the page asks for: the status, signing in and out, a ping, the
//! exit nodes there are and a check of the connection.
//!
//! Reading goes to tailscaled's socket ([`super::local`]); changing goes
//! through `tailscale`, which checks a change and says in words what's wrong
//! with it. An auth key reaches it on its stdin, never on its command line
//! or in a file.

use std::net::IpAddr;
use std::time::Duration;

use milkflint_core::SecretString;
use milkflint_sys::{Cmd, Host, Output, Runner, SystemRunner};
use serde::{Deserialize, Serialize};
use tokio::time::{sleep, timeout};

use super::local::Local;
use super::report::{Raw, RawCheck, RawPing, RawRelays};
use super::settings::{ControlServer, ExitNode, Settings};
use super::wire::{
    Applied, CheckReply, ExitNodes, LinkReply, LoginArgs, LoginReply, LogoutReply, PingArgs,
    PingReply, State, Status, Via,
};

/// The command line.
pub const TAILSCALE: &str = "/usr/sbin/tailscale";
/// What the keeper last did ([`super::keeper`]).
pub const STATE_FILE: &str = "/var/run/milkflint/tailscale.json";
/// Where `tailscale up` reads an auth key: its stdin.
const KEY_FLAG: &str = "--auth-key=file:/proc/self/fd/0";
/// Pings at most, while they go through a relay: the first ones do, until
/// the two ends have found a way to each other.
const PINGS: usize = 5;

/// How long a call waits for what. A sign-in is over within a minute, the
/// longest a page's call may take.
#[derive(Debug, Clone, Copy)]
pub struct Pace {
    /// For tailscaled to answer, just turned on.
    pub start: Duration,
    /// Signing in with a link: for the link.
    pub link: Duration,
    /// For a link that was there already to be replaced.
    pub replaced: Duration,
    /// Signing in with a key: for the tailnet.
    pub key: Duration,
    /// Between looks at the status, and between pings.
    pub step: Duration,
}

impl Default for Pace {
    fn default() -> Self {
        Self {
            start: Duration::from_secs(15),
            link: Duration::from_secs(25),
            replaced: Duration::from_secs(3),
            key: Duration::from_secs(35),
            step: Duration::from_millis(500),
        }
    }
}

/// Files, programs and tailscaled: the router's, or a test's.
#[derive(Debug)]
pub struct Env<R = SystemRunner> {
    /// Files and programs.
    pub host: Host<R>,
    /// tailscaled.
    pub local: Local,
    /// Its patience.
    pub pace: Pace,
}

impl<R> std::ops::Deref for Env<R> {
    type Target = Host<R>;

    fn deref(&self) -> &Self::Target {
        &self.host
    }
}

impl Env<SystemRunner> {
    /// The router's.
    pub fn system() -> Self {
        Self::new(Host::system())
    }
}

/// What the keeper last told Tailscale, and how it went.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Told {
    /// The router's id in the tailnet it was in.
    pub id: String,
    /// The flags.
    pub flags: Vec<String>,
    /// What it refused, in its words.
    pub error: Option<String>,
}

/// Why a Go program crashed: what its runtime says before the stack traces,
/// whose last line is only an address.
fn crash(text: &str) -> Option<&str> {
    text.lines().find_map(|l| {
        l.strip_prefix("fatal error: ")
            .or_else(|| l.strip_prefix("panic: "))
    })
}

/// What a program said went wrong: its last line that says something, or
/// what it crashed of, without `secret` should it be in there.
fn complaint(out: &Output, secret: Option<&SecretString>) -> String {
    let text = out.stderr_text();
    let crashed = crash(&text).map(|why| format!("it crashed ({})", why.trim()));
    let line = crashed.unwrap_or_else(|| last_line(&text));
    match secret.map(SecretString::expose).filter(|s| !s.is_empty()) {
        Some(s) => line.replace(s, "\u{2026}"),
        None => line,
    }
}

/// The last line that says something.
fn last_line(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .rfind(|l| !l.is_empty())
        .unwrap_or("it gave no reason")
        .to_owned()
}

impl LoginReply {
    const fn failed(error: &'static str, detail: Option<String>) -> Self {
        Self {
            ok: false,
            auth_url: None,
            error: Some(error),
            detail,
        }
    }

    const fn open(auth_url: Option<String>) -> Self {
        Self {
            ok: true,
            auth_url,
            error: None,
            detail: None,
        }
    }
}

impl<R: Runner> Env<R> {
    /// On `host`.
    pub fn new(host: Host<R>) -> Self {
        Self {
            local: Local::new(&host.root),
            host,
            pace: Pace::default(),
        }
    }

    /// The page's settings.
    pub fn settings(&self) -> Settings {
        Settings::read(self.uci("milkflint").as_ref(), self.uci("network").as_ref())
    }

    /// Tailscale is in this firmware.
    pub fn installed(&self) -> bool {
        self.root.exists(TAILSCALE)
    }

    /// `tailscale <args>`.
    pub async fn tailscale(&self, args: &[String], wait: Duration) -> Option<Output> {
        let cmd = Cmd::new(TAILSCALE).args(args).timeout(wait);
        self.run(cmd).await
    }

    /// Its status, with the other devices or without.
    pub async fn raw(&self, peers: bool) -> Option<Raw> {
        let path = if peers {
            "status"
        } else {
            "status?peers=false"
        };
        self.local.get(path).await
    }

    /// What the keeper last did.
    pub fn told(&self) -> Option<Told> {
        serde_json::from_value(self.root.read_json(STATE_FILE)?).ok()
    }

    /// `status`.
    pub async fn status(&self) -> Status {
        let settings = self.settings();
        let installed = self.installed();
        let wanted = installed && settings.wanted;
        let raw = if wanted { self.raw(true).await } else { None };
        let Some(raw) = raw else {
            return Status {
                installed,
                state: if wanted { State::Starting } else { State::Off },
                by_hand: installed && settings.untouched && self.raw(false).await.is_some(),
                version: None,
                sign_in: false,
                me: None,
                tailnet: None,
                exit_node: None,
                peers: Vec::new(),
                peers_total: 0,
                problems: Vec::new(),
                applied: None,
            };
        };
        let (peers, peers_total) = raw.peers();
        let told = self.told();
        // these settings, that is: a new choice isn't in use yet
        let current = told
            .as_ref()
            .is_some_and(|t| raw.id().as_ref() == Some(&t.id) && t.flags == settings.flags());
        let chosen = if current {
            &settings.exit_node
        } else {
            &ExitNode::None
        };
        Status {
            installed,
            state: raw.state(),
            by_hand: false,
            version: raw.version(),
            sign_in: raw.auth_url().is_some(),
            me: raw.me(&settings.routes),
            tailnet: raw.tailnet(),
            exit_node: raw.exit_in_use(chosen),
            peers,
            peers_total,
            problems: raw.problems(),
            applied: told.map(|t| Applied {
                ok: current && t.error.is_none(),
                error: if current { t.error } else { None },
            }),
        }
    }

    /// `link`: whoever opens it puts the router in a tailnet of theirs, so
    /// it isn't in `status`, which everyone who may look is given.
    pub async fn waiting_link(&self) -> LinkReply {
        let raw = if self.settings().wanted {
            self.raw(false).await
        } else {
            None
        };
        LinkReply {
            auth_url: raw.and_then(|r| r.auth_url()),
        }
    }

    /// `exit_nodes`.
    pub async fn exit_nodes(&self) -> ExitNodes {
        ExitNodes {
            nodes: self
                .raw(true)
                .await
                .map_or_else(Vec::new, |r| r.exit_nodes()),
        }
    }

    /// The status once tailscaled answers: a page that turns Tailscale on
    /// asks to sign in straight after.
    async fn answering(&self) -> Option<Raw> {
        let look = async {
            loop {
                if let Some(raw) = self.raw(false).await {
                    return raw;
                }
                sleep(self.pace.step).await;
            }
        };
        timeout(self.pace.start, look).await.ok()
    }

    /// The link of the sign-in under way, looked for at most this long.
    ///
    /// `old` is the one there was before, no good any more. A new sign-in
    /// first clears it, so whatever comes after that is the new one (some
    /// control servers give the same address each time).
    async fn link(&self, mut old: Option<String>, wait: Duration) -> Option<String> {
        let look = async {
            loop {
                // A missed read isn't evidence that tailscaled cleared the old link.
                match self.raw(false).await.map(|raw| raw.auth_url()) {
                    Some(Some(url)) if old.as_ref() != Some(&url) => return url,
                    Some(None) => old = None,
                    _ => {}
                }
                sleep(self.pace.step).await;
            }
        };
        timeout(wait, look).await.ok()
    }

    /// The link that takes the place of `old`; `old` if none does.
    ///
    /// tailscaled asks for no new link while nobody has opened the last one,
    /// unless that is days old: one that stays is still good.
    async fn next_link(&self, old: Option<String>) -> Option<String> {
        let Pace { link, replaced, .. } = self.pace;
        match self.link(old, replaced).await {
            Some(url) => Some(url),
            None => self.link(None, link.saturating_sub(replaced)).await,
        }
    }

    /// `login`: with a link to open, or an auth key.
    pub async fn login(&self, args: LoginArgs) -> LoginReply {
        let settings = self.settings();
        if !settings.wanted {
            return LoginReply::failed("off", None);
        }
        if settings.login_server == ControlServer::Unusable {
            return LoginReply::failed("server", None);
        }
        let Some(raw) = self.answering().await else {
            return LoginReply::failed("not_running", None);
        };
        let key = args
            .auth_key
            .map(|k| SecretString::new(k.expose().trim().to_owned()))
            .filter(|k| !k.is_empty());
        let renew = args.renew == Some(true);
        if renew && key.is_none() && raw.state() == State::Running {
            return self.renew(raw.auth_url()).await;
        }

        // a key that has expired is still a key: only this has it replaced
        let force = renew || (raw.signed_in() && raw.state() == State::NeedsLogin);
        let reply = self.up(&settings, &raw, key.as_ref(), force).await;
        let refused = reply.detail.as_deref().unwrap_or_default();
        if settings.ssh && refused.contains("SSH") {
            // the tailnet doesn't have it, which is no reason to stay out of
            // the tailnet: the keeper asks for it again, and the page shows
            // what Tailscale said
            let without = Settings {
                ssh: false,
                ..settings
            };
            return self.up(&without, &raw, key.as_ref(), force).await;
        }
        reply
    }

    /// A new key for a router that's connected, with a link to open.
    ///
    /// Nothing else changes, so Tailscale isn't told the settings again:
    /// `up` checks them all, and would refuse a new key because the exit
    /// node has gone.
    async fn renew(&self, old: Option<String>) -> LoginReply {
        let asked = self
            .local
            .ask("login-interactive", Duration::from_secs(10))
            .await;
        if !asked {
            return LoginReply::failed("not_running", None);
        }
        self.next_link(old).await.map_or_else(
            || LoginReply::failed("timeout", None),
            |url| LoginReply::open(Some(url)),
        )
    }

    /// `tailscale up`, with every setting so that the router joins as the
    /// page has it.
    ///
    /// It waits until the router is in the tailnet. For a link that's until
    /// someone opened it, so this ends as soon as there is one; tailscaled
    /// carries on by itself.
    async fn up(
        &self,
        settings: &Settings,
        before: &Raw,
        key: Option<&SecretString>,
        force: bool,
    ) -> LoginReply {
        let wait = if key.is_some() {
            self.pace.key
        } else {
            self.pace.link
        };
        let mut flags = vec!["up".to_owned(), "--reset".to_owned()];
        flags.extend(settings.flags());
        if let ControlServer::Own(address) = &settings.login_server {
            flags.push(format!("--login-server={address}"));
        }
        if force {
            flags.push("--force-reauth".to_owned());
        }
        flags.push(format!("--timeout={}s", wait.as_secs()));
        let slack = Duration::from_secs(5);
        let mut cmd = Cmd::new(TAILSCALE).timeout(wait.saturating_add(slack));
        if let Some(k) = key {
            flags.push(KEY_FLAG.to_owned());
            cmd = cmd.stdin(k.expose());
        }
        let up = self.run(cmd.args(flags));
        // a key needs no link
        let old = before.auth_url().filter(|_| key.is_none());
        let link = async {
            if force {
                self.link(old.clone(), wait).await
            } else {
                // the link nobody has opened yet stays, on a second try
                self.next_link(old.clone()).await
            }
        };
        let reply = tokio::select! {
            biased;
            Some(url) = link, if key.is_none() => LoginReply::open(Some(url)),
            out = up => finished(out.as_ref(), key),
        };
        if reply.error == Some("timeout") {
            return self.late(old).await;
        }
        reply
    }

    /// Where a sign-in stands that didn't end in time: it may only be
    /// waiting for someone, and the page says for whom.
    async fn late(&self, old: Option<String>) -> LoginReply {
        let Some(raw) = self.raw(false).await else {
            return LoginReply::failed("not_running", None);
        };
        match (raw.state(), raw.auth_url()) {
            (State::NeedsApproval | State::Running, _) => LoginReply::open(None),
            (State::NeedsLogin, Some(url)) if old.as_ref() != Some(&url) => {
                LoginReply::open(Some(url))
            }
            _ => LoginReply::failed("timeout", None),
        }
    }

    /// `logout`: the router leaves the tailnet, its key is no good any more.
    pub async fn logout(&self) -> LogoutReply {
        let out = self
            .tailscale(&["logout".to_owned()], Duration::from_secs(20))
            .await;
        LogoutReply {
            ok: out.as_ref().is_some_and(Output::success),
            detail: out.filter(|o| !o.success()).map(|o| complaint(&o, None)),
        }
    }

    /// `ping`: a few, until one goes straight there.
    pub async fn ping(&self, args: &PingArgs) -> PingReply {
        let address = args.address.as_deref().map(str::parse::<IpAddr>);
        let Some(Ok(address)) = address else {
            return PingReply::failed("address", None);
        };
        if self.raw(false).await.is_none() {
            return PingReply::failed("not_running", None);
        }
        let path = format!("ping?ip={address}&type=disco");
        let mut last = PingReply::failed("no_answer", None);
        for _ in 0..PINGS {
            let raw: Option<RawPing> = self.local.post(&path, Duration::from_secs(4)).await;
            match raw.map(|r| r.reply()) {
                Some(reply) => last = reply,
                // it answered before: what's known beats what isn't
                None if last.ok => break,
                None => continue,
            }
            if !last.ok || last.via == Some(Via::Direct) {
                break;
            }
            sleep(self.pace.step).await;
        }
        last
    }

    /// `check`: `tailscale netcheck`, its relays by name.
    pub async fn check(&self) -> CheckReply {
        let args = ["netcheck".to_owned(), "--format=json-line".to_owned()];
        let (out, relays) = tokio::join!(
            self.tailscale(&args, Duration::from_secs(30)),
            self.local.get::<RawRelays>("derpmap"),
        );
        out.filter(Output::success)
            .and_then(|o| serde_json::from_slice::<RawCheck>(&o.stdout).ok())
            .map_or_else(CheckReply::default, |c| {
                c.reply(&relays.unwrap_or_default())
            })
    }

    /// Tells Tailscale all the settings: `None` when it took them, else
    /// what it said.
    ///
    /// It takes all or none. Two of them, the exit node and SSH, it may
    /// refuse for what the tailnet is; then these are told apart from the
    /// rest, so that an exit node's leaving, say, doesn't hold back every
    /// other setting. The exit node in use stays until Tailscale takes another, so
    /// nothing goes out another way meanwhile.
    pub async fn tell(&self, settings: &Settings) -> Option<String> {
        let all = settings.flags();
        let error = self.set(&all).await?;
        let (apart, mut rest): (Vec<_>, Vec<_>) =
            all.into_iter().partition(|f| up_to_the_tailnet(f));
        if apart.is_empty() {
            return Some(error);
        }
        let mut errors: Vec<String> = Vec::new();
        // SSH first: Tailscale looks at the settings it has along with the
        // new ones. With SSH on from before (signing in takes it without
        // knowing the tailnet) it would refuse each of the others too.
        let (ssh, node): (Vec<_>, Vec<_>) = apart.into_iter().partition(|f| f == SSH_ON);
        if !ssh.is_empty()
            && let Some(e) = self.set(&ssh).await
        {
            if e.contains("SSH") {
                rest.push("--ssh=false".to_owned());
            }
            errors.push(e);
        }
        for flags in [rest, node] {
            if !flags.is_empty()
                && let Some(e) = self.set(&flags).await
                && !errors.contains(&e)
            {
                errors.push(e);
            }
        }
        (!errors.is_empty()).then(|| errors.join("; "))
    }

    /// `tailscale set <flags>`: `None` when it took them, else what it said.
    async fn set(&self, flags: &[String]) -> Option<String> {
        let args: Vec<String> = std::iter::once("set".to_owned())
            .chain(flags.iter().cloned())
            .collect();
        match self.tailscale(&args, Duration::from_secs(20)).await {
            Some(o) if o.success() => None,
            Some(o) => Some(complaint(&o, None)),
            None => Some("tailscale couldn't run".to_owned()),
        }
    }
}

const SSH_ON: &str = "--ssh=true";

/// A setting that's right as it is and still may be refused: an exit node
/// the tailnet no longer has, SSH where its policy doesn't have it.
fn up_to_the_tailnet(flag: &str) -> bool {
    flag == SSH_ON
        || flag
            .strip_prefix("--exit-node=")
            .is_some_and(|node| !node.is_empty())
}

/// How `tailscale up` ended.
fn finished(out: Option<&Output>, key: Option<&SecretString>) -> LoginReply {
    let Some(out) = out else {
        return LoginReply::failed("not_running", None);
    };
    if out.success() {
        return LoginReply::open(None);
    }
    let why = complaint(out, key);
    if crash(&out.stderr_text()).is_some() {
        return LoginReply::failed("crashed", Some(why));
    }
    if out.timed_out || why.contains("timeout waiting") {
        LoginReply::failed("timeout", None)
    } else if why.contains("change --login-server") {
        // connected by hand to a server the page hasn't been told of
        LoginReply::failed("other_server", None)
    } else {
        LoginReply::failed("refused", Some(why))
    }
}

#[cfg(test)]
#[allow(
    clippy::panic_in_result_fn,
    clippy::let_underscore_must_use,
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::too_many_lines,
    reason = "tests"
)]
mod tests;
