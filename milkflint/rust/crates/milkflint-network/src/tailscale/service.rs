//! What the page asks for: the status, signing in and out, a ping, the
//! exit nodes there are and a check of the connection.
//!
//! Reading goes to tailscaled's socket ([`super::local`]); changing goes
//! through `tailscale`, which checks a change and says in words what's wrong
//! with it. An auth key reaches it on its stdin, never on its command line
//! or in a file.

use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use milkflint_core::SecretString;
use milkflint_sys::uci::{Package, Uci};
use milkflint_sys::{Cmd, Output, Root, Runner, SystemRunner};
use serde::{Deserialize, Serialize};
use tokio::time::{Instant, sleep};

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
            key: Duration::from_secs(35),
            step: Duration::from_millis(500),
        }
    }
}

/// Files, programs and tailscaled: the router's, or a test's.
#[derive(Debug)]
pub struct Env<R: Runner = SystemRunner> {
    /// Files.
    pub root: Root,
    /// Programs.
    pub runner: Arc<R>,
    /// tailscaled.
    pub local: Local,
    /// Its patience.
    pub pace: Pace,
}

impl Env<SystemRunner> {
    /// The router's.
    pub fn system() -> Self {
        Self::new(Root::system(), SystemRunner)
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
    /// On `root`, with `runner`.
    pub fn new(root: Root, runner: R) -> Self {
        Self {
            local: Local::new(&root),
            root,
            runner: Arc::new(runner),
            pace: Pace::default(),
        }
    }

    /// `/etc/config/<name>`.
    pub fn config(&self, name: &str) -> Option<Package> {
        Uci::new(self.root.clone()).load(name).ok().flatten()
    }

    /// The page's settings.
    pub fn settings(&self) -> Settings {
        Settings::read(
            self.config("milkflint").as_ref(),
            self.config("network").as_ref(),
        )
    }

    /// Tailscale is in this firmware.
    pub fn installed(&self) -> bool {
        self.root.exists(TAILSCALE)
    }

    /// `tailscale <args>`.
    pub async fn tailscale(&self, args: &[String], wait: Duration) -> Option<Output> {
        let cmd = Cmd::new(TAILSCALE).args(args).timeout(wait);
        self.runner.run(cmd).await.ok()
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
        let current = told.as_ref().is_some_and(|t| t.flags == settings.flags());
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
                error: t.error,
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
        let until = Instant::now().checked_add(self.pace.start)?;
        loop {
            if let Some(raw) = self.raw(false).await {
                return Some(raw);
            }
            if Instant::now() >= until {
                return None;
            }
            sleep(self.pace.step).await;
        }
    }

    /// The link of the sign-in under way, looked for until `until`.
    ///
    /// `old` is the one there was before, no good any more. A new sign-in
    /// first clears it, so whatever comes after that is the new one (some
    /// control servers give the same address each time).
    async fn link(&self, mut old: Option<String>, until: Instant) -> Option<String> {
        while Instant::now() < until {
            let url = self.raw(false).await.and_then(|r| r.auth_url());
            if url.is_none() {
                old = None;
            } else if url != old {
                return url;
            }
            sleep(self.pace.step).await;
        }
        None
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
            return self.renew().await;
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
    async fn renew(&self) -> LoginReply {
        let asked = self
            .local
            .ask("login-interactive", Duration::from_secs(10))
            .await;
        let until = Instant::now().checked_add(self.pace.link);
        let (true, Some(until)) = (asked, until) else {
            return LoginReply::failed("not_running", None);
        };
        self.link(None, until).await.map_or_else(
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
        let Some(until) = Instant::now().checked_add(wait) else {
            return LoginReply::failed("timeout", None);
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
        let up = self.runner.run(cmd.args(flags));
        let link = async {
            if key.is_some() {
                return None;
            }
            self.link(before.auth_url(), until).await
        };
        let reply = tokio::select! {
            biased;
            Some(url) = link => LoginReply::open(Some(url)),
            out = up => finished(out.ok().as_ref(), key),
        };
        if reply.error == Some("timeout") {
            return self.late().await;
        }
        reply
    }

    /// Where a sign-in stands that didn't end in time: it may only be
    /// waiting for someone, and the page says for whom.
    async fn late(&self) -> LoginReply {
        let Some(raw) = self.raw(false).await else {
            return LoginReply::failed("not_running", None);
        };
        match (raw.state(), raw.auth_url()) {
            (State::NeedsApproval | State::Running, _) => LoginReply::open(None),
            (State::NeedsLogin, Some(url)) => LoginReply::open(Some(url)),
            _ => LoginReply::failed("timeout", None),
        }
    }

    /// `logout`: the router leaves the tailnet, its key is no good any more.
    pub async fn logout(&self) -> LogoutReply {
        let out = self
            .tailscale(&["logout".to_owned()], Duration::from_secs(20))
            .await;
        match out {
            Some(o) if o.success() => LogoutReply {
                ok: true,
                detail: None,
            },
            Some(o) => LogoutReply {
                ok: false,
                detail: Some(complaint(&o, None)),
            },
            None => LogoutReply {
                ok: false,
                detail: None,
            },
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
            let Some(raw) = raw else {
                // it answered before: what's known beats what isn't
                if last.ok {
                    break;
                }
                continue;
            };
            last = raw.reply();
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
        let (apart, rest): (Vec<_>, Vec<_>) = all.into_iter().partition(|f| up_to_the_tailnet(f));
        if apart.is_empty() {
            return Some(error);
        }
        let mut errors: Vec<String> = Vec::new();
        for flags in std::iter::once(rest).chain(apart.into_iter().map(|f| vec![f])) {
            if let Some(e) = self.set(&flags).await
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

/// A setting that's right as it is and still may be refused: an exit node
/// the tailnet no longer has, SSH where its policy doesn't have it.
fn up_to_the_tailnet(flag: &str) -> bool {
    flag == "--ssh=true"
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
