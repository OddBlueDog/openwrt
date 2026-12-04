//! A run on the router: the configs, routes and devices read, tc asked what's
//! there, and the plan put in place in three batches.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::sync::Arc;
use std::time::Duration;

use milkflint_core::fs::FileLock;
use milkflint_sys::uci::Uci;
use milkflint_sys::{Cmd, Root, Runner, SystemRunner};
use serde_json::{Value, json};

use super::model::{self, NetDev, Plan, Qdisc, Settings};

/// tc (`tc-tiny` or `tc-full`).
pub const TC: &str = "/sbin/tc";
/// ip.
pub const IP: &str = "/sbin/ip";
/// logger.
pub const LOGGER: &str = "/usr/bin/logger";
/// What the last run put in place.
pub const STATE: &str = "/var/run/milkflint/speed-limits.json";
/// Held for a run: hotplug events come in bursts.
pub const LOCK: &str = "/var/run/milkflint/speed-limits.lock";
/// The log's tag.
const TAG: &str = "milkflint-speed-limits";

/// Files and programs: the router's, or a test's.
#[derive(Debug)]
pub struct Env<R: Runner = SystemRunner> {
    /// Files.
    pub root: Root,
    /// Programs.
    pub runner: Arc<R>,
}

impl Env<SystemRunner> {
    /// The router's.
    pub fn system() -> Self {
        Self {
            root: Root::system(),
            runner: Arc::new(SystemRunner),
        }
    }
}

impl<R: Runner> Env<R> {
    async fn run(&self, cmd: Cmd) -> Option<milkflint_sys::Output> {
        self.runner.run(cmd).await.ok()
    }

    /// `logger -t milkflint-speed-limits msg` (the Logs page shows it).
    pub async fn log(&self, msg: &str) {
        drop(self.run(Cmd::new(LOGGER).args(["-t", TAG, msg])).await);
    }

    /// `prog -force -batch -` with `lines` on stdin: `None` when it all
    /// went in, else what it said went wrong.
    async fn batch(&self, prog: &str, lines: &str) -> Option<String> {
        if lines.is_empty() {
            return None;
        }
        let cmd = Cmd::new(prog)
            .args(["-force", "-batch", "-"])
            .stdin(lines.as_bytes().to_vec())
            .timeout(Duration::from_secs(30));
        match self.run(cmd).await {
            Some(o) if o.success() => None,
            Some(o) => Some(o.stderr_text()),
            None => Some(format!("{prog} couldn't run")),
        }
    }
}

/// What the last run left in place, from [`STATE`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct State {
    /// The ports it put a clsact on.
    pub ports: BTreeSet<String>,
    /// The ifbs it made.
    pub ifbs: BTreeSet<String>,
    /// The plan's setup when it all went in (empty when something failed,
    /// so the next run does it all again).
    pub setup: String,
    /// The plan's summary, logged when it changes.
    pub summary: String,
}

impl State {
    /// From the file's JSON.
    pub fn from_json(v: Option<&Value>) -> Self {
        let names = |key: &str| -> BTreeSet<String> {
            v.and_then(|v| v.get(key))
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|n| n.as_str().map(str::to_owned))
                .collect()
        };
        let text = |key: &str| {
            v.and_then(|v| v.get(key))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned()
        };
        Self {
            ports: names("ports"),
            ifbs: names("ifbs"),
            setup: text("setup"),
            summary: text("summary"),
        }
    }

    /// As the file has it.
    pub fn to_json(&self) -> Value {
        json!({
            "ports": self.ports,
            "ifbs": self.ifbs,
            "setup": self.setup,
            "summary": self.summary,
        })
    }
}

/// The network devices (`/sys/class/net`).
pub fn netdevs(root: &Root) -> BTreeMap<String, NetDev> {
    root.list("/sys/class/net")
        .into_iter()
        .map(|name| {
            let base = format!("/sys/class/net/{name}");
            let dev = NetDev {
                ether: root.read_line(format!("{base}/type")).as_deref() == Some("1"),
                ports: root
                    .exists(format!("{base}/bridge"))
                    .then(|| root.list(format!("{base}/brif"))),
                brport: root.exists(format!("{base}/brport")),
                lowers: root
                    .list(&base)
                    .into_iter()
                    .filter_map(|e| e.strip_prefix("lower_").map(str::to_owned))
                    .collect(),
                vlan: root
                    .read_or_empty(format!("{base}/uevent"))
                    .lines()
                    .any(|l| l == "DEVTYPE=vlan"),
            };
            (name, dev)
        })
        .collect()
}

/// The settings, and the device names on the internet side, from the
/// configs.
pub fn configs(root: &Root) -> (Settings, BTreeSet<String>) {
    let uci = Uci::new(root.clone());
    let load = |p: &str| uci.load(p).ok().flatten();
    let (milkflint, firewall, network) = (load("milkflint"), load("firewall"), load("network"));
    (
        model::settings(milkflint.as_ref(), firewall.as_ref()),
        model::wan_devices(network.as_ref(), firewall.as_ref()),
    )
}

/// The three batches a run sends, and the states before and after.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Steps {
    /// `ip -batch`: the ifbs made and brought up.
    pub links: String,
    /// `tc -batch`: the old filters taken off, then the plan's setup.
    pub tc: String,
    /// `ip -batch`: the ifbs no longer wanted deleted.
    pub unlinks: String,
    /// Written before the batches: everything either run owns, so a run
    /// cut short is cleaned up by the next.
    pub during: State,
    /// Written after, when it all went in.
    pub after: State,
}

/// What it takes to go from `was` to `plan`, with the devices and qdiscs
/// there now; `None` when it's in place already.
pub fn steps(
    plan: &Plan,
    was: &State,
    devs: &BTreeMap<String, NetDev>,
    qdiscs: &[Qdisc],
) -> Option<Steps> {
    let ifbs: BTreeSet<String> = plan.ifbs.iter().map(|i| i.name.clone()).collect();
    let ports: BTreeSet<String> = plan.ports.iter().cloned().collect();
    let in_place = plan.setup == was.setup
        && ports == was.ports
        && ifbs == was.ifbs
        && ports.iter().all(|p| model::has_clsact(qdiscs, p))
        && ifbs
            .iter()
            .all(|i| devs.contains_key(i) && model::has_cake(qdiscs, i));
    if in_place {
        return None;
    }
    let mut s = Steps::default();
    for i in &plan.ifbs {
        if !devs.contains_key(&i.name) {
            writeln!(s.links, "link add name {} type ifb", i.name).unwrap_or(());
        }
        writeln!(s.links, "link set dev {} up", i.name).unwrap_or(());
    }
    // only a clsact this run's state says it made: another's is left be
    for p in &was.ports {
        if model::has_clsact(qdiscs, p) {
            writeln!(s.tc, "qdisc del dev {p} clsact").unwrap_or(());
        }
    }
    s.tc.push_str(&plan.setup);
    for i in was.ifbs.difference(&ifbs) {
        if devs.contains_key(i) {
            writeln!(s.unlinks, "link del dev {i}").unwrap_or(());
        }
    }
    s.during = State {
        ports: was.ports.union(&ports).cloned().collect(),
        ifbs: was.ifbs.union(&ifbs).cloned().collect(),
        setup: String::new(),
        summary: was.summary.clone(),
    };
    s.after = State {
        ports,
        ifbs,
        setup: plan.setup.clone(),
        summary: plan.summary.clone(),
    };
    Some(s)
}

/// The ports another ingress qdisc holds: those of `lan` with an `ingress`
/// (never this feature's), or a `clsact` the last run didn't make.
pub fn taken(lan: &model::Lan, was: &State, qdiscs: &[Qdisc]) -> BTreeSet<String> {
    lan.ports
        .iter()
        .filter(|p| {
            qdiscs.iter().any(|q| {
                &q.dev == *p
                    && (q.kind == "ingress" || (q.kind == "clsact" && !was.ports.contains(*p)))
            })
        })
        .cloned()
        .collect()
}

/// The first lines of an error, on one line.
fn short(err: &str) -> String {
    err.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .take(3)
        .collect::<Vec<_>>()
        .join(" / ")
}

/// What a run worked out, for `speed-limits plan`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    /// The plan.
    pub plan: Plan,
    /// What it took; `None`: in place already.
    pub steps: Option<Steps>,
    /// What went wrong, if anything.
    pub errors: Vec<String>,
}

/// One run: `clear` takes everything away whatever the settings; `dry`
/// only works out what it would do.
pub async fn run<R: Runner>(env: &Env<R>, clear: bool, dry: bool) -> Outcome {
    let was = State::from_json(env.root.read_json(STATE).as_ref());
    let (mut settings, wan) = configs(&env.root);
    if clear {
        settings.limits.clear();
    }
    // nothing set and nothing left from before: no need to ask tc
    if model::off_reason(&settings).is_some() && was.ports.is_empty() && was.ifbs.is_empty() {
        let plan = model::plan(&settings, &model::Lan::default(), &BTreeSet::new());
        if !dry && plan.summary != was.summary && !was.summary.is_empty() {
            env.log(&format!("speed limits: {}", plan.summary)).await;
            write_state(
                env,
                &State {
                    summary: plan.summary.clone(),
                    ..State::default()
                },
            );
        }
        return Outcome {
            plan,
            steps: None,
            errors: Vec::new(),
        };
    }
    let route = env.root.read_or_empty("/proc/net/route");
    let route6 = env.root.read_or_empty("/proc/net/ipv6_route");
    let devs = netdevs(&env.root);
    let lan = model::lan(&model::routes(&route, &route6), &devs, &wan);
    let shown = env
        .run(Cmd::new(TC).args(["-j", "qdisc", "show"]))
        .await
        .map_or_default(|o| o.stdout_text());
    let qdiscs = model::qdiscs(&shown);
    let plan = model::plan(&settings, &lan, &taken(&lan, &was, &qdiscs));
    let steps = steps(&plan, &was, &devs, &qdiscs);
    if dry {
        return Outcome {
            plan,
            steps,
            errors: Vec::new(),
        };
    }
    let mut errors = Vec::new();
    if let Some(s) = &steps {
        write_state(env, &s.during);
        for (prog, lines) in [(IP, &s.links), (TC, &s.tc), (IP, &s.unlinks)] {
            if let Some(e) = env.batch(prog, lines).await {
                errors.push(format!("{prog}: {}", short(&e)));
            }
        }
        let mut after = s.after.clone();
        if !errors.is_empty() {
            after.setup.clear();
        }
        write_state(env, &after);
        if after.summary != was.summary {
            env.log(&format!("speed limits: {}", after.summary)).await;
        }
        for e in &errors {
            env.log(&format!("speed limits: {e}")).await;
        }
    }
    Outcome {
        plan,
        steps,
        errors,
    }
}

fn write_state<R: Runner>(env: &Env<R>, s: &State) {
    drop(env.root.write_json(STATE, &s.to_json(), 0o644));
}

/// [`run`] under [`LOCK`], so runs from a burst of hotplug events take
/// turns.
pub async fn locked_run<R: Runner>(env: &Env<R>, clear: bool, dry: bool) -> Outcome {
    let path = env.root.path(LOCK);
    if let Some(dir) = path.parent() {
        drop(std::fs::create_dir_all(dir));
    }
    let lock = if dry {
        None
    } else {
        FileLock::acquire(&path).ok()
    };
    let out = run(env, clear, dry).await;
    drop(lock);
    out
}
