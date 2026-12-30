//! A run on the router: the configs, routes and devices read, tc asked what's
//! there, and the plan put in place in three batches.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::io;
use std::time::Duration;

use milkflint_core::fs::FileLock;
use milkflint_sys::{Cmd, Host, Output, Root, Runner, uci};
use serde_json::{Value, json};

use super::model::{self, NetDev, Plan, Qdisc, Settings};

/// tc (`tc-tiny` or `tc-full`).
pub const TC: &str = "/sbin/tc";
/// ip.
pub const IP: &str = "/sbin/ip";
/// What the last run put in place.
pub const STATE: &str = "/var/run/milkflint/speed-limits.json";
/// Held for a run: hotplug events come in bursts.
pub const LOCK: &str = "/var/run/milkflint/speed-limits.lock";
/// The log's tag.
const TAG: &str = "milkflint-speed-limits";

/// `prog -force -batch -` with `lines` on stdin: `None` when it all went
/// in, else what it said went wrong.
async fn batch<R: Runner>(host: &Host<R>, prog: &str, lines: &str) -> Option<String> {
    if lines.is_empty() {
        return None;
    }
    let cmd = Cmd::new(prog)
        .args(["-force", "-batch", "-"])
        .stdin(lines.as_bytes().to_vec())
        .timeout(Duration::from_secs(30));
    match host.run(cmd).await {
        Some(o) if o.success() => None,
        Some(o) => Some(o.stderr_text()),
        None => Some(format!("{prog} couldn't run")),
    }
}

/// A line for the Logs page.
async fn log<R: Runner>(host: &Host<R>, msg: &str) {
    host.log(TAG, &format!("speed limits: {msg}")).await;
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
pub fn configs<R>(host: &Host<R>) -> (Settings, BTreeSet<String>) {
    let (milkflint, firewall, network) = (
        host.uci("milkflint"),
        host.uci("firewall"),
        host.uci("network"),
    );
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

impl Outcome {
    /// A run that changed nothing.
    const fn untouched(plan: Plan, errors: Vec<String>) -> Self {
        Self {
            plan,
            steps: None,
            errors,
        }
    }
}

/// One run: `clear` takes everything away whatever the settings; `dry`
/// only works out what it would do. Settings that can't be read don't say
/// that there are no limits: those in place stay.
pub async fn run<R: Runner>(host: &Host<R>, clear: bool, dry: bool) -> Outcome {
    if !clear
        && !dry
        && let Some(e) = uci::unreadable(&host.root, &["milkflint", "firewall", "network"])
    {
        let stay = "couldn't read the settings, so the limits in place stay";
        log(host, &format!("{stay}: {e}")).await;
        return Outcome::untouched(Plan::default(), vec![e.to_string()]);
    }
    let was = State::from_json(host.root.read_json(STATE).as_ref());
    let (mut settings, wan) = configs(host);
    if clear {
        settings.limits.clear();
    }
    // nothing set and nothing left from before: no need to ask tc
    if model::off_reason(&settings).is_some() && was.ports.is_empty() && was.ifbs.is_empty() {
        let plan = model::plan(&settings, &model::Lan::default(), &BTreeSet::new());
        if !dry && plan.summary != was.summary && !was.summary.is_empty() {
            log(host, &plan.summary).await;
            drop(write_state(
                host,
                &State {
                    summary: plan.summary.clone(),
                    ..State::default()
                },
            ));
        }
        return Outcome::untouched(plan, Vec::new());
    }
    let route = host.root.read_or_empty("/proc/net/route");
    let route6 = host.root.read_or_empty("/proc/net/ipv6_route");
    let devs = netdevs(&host.root);
    let lan = model::lan(&model::routes(&route, &route6), &devs, &wan);
    let shown = host
        .run(Cmd::new(TC).args(["-j", "qdisc", "show"]))
        .await
        .filter(Output::success)
        .and_then(|o| model::qdiscs(&o.stdout_text()));
    // without the list, filters of the last run's would be left behind while
    // the queues they redirect to go
    let Some(qdiscs) = shown else {
        let error = format!("{TC}: couldn't list the queues, so nothing was changed");
        log(host, &error).await;
        let plan = model::plan(&settings, &lan, &BTreeSet::new());
        return Outcome::untouched(plan, vec![error]);
    };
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
        // taking limits away can't leave anything the last state hasn't got
        if let Err(e) = write_state(host, &s.during)
            && !plan.setup.is_empty()
        {
            let error = format!("couldn't write {STATE}: {e}, so nothing was changed");
            log(host, &error).await;
            return Outcome {
                plan,
                steps,
                errors: vec![error],
            };
        }
        for (prog, lines) in [(IP, &s.links), (TC, &s.tc)] {
            if let Some(e) = batch(host, prog, lines).await {
                errors.push(format!("{prog}: {}", short(&e)));
            }
        }
        // a filter left on a port may still redirect to an old ifb, and with
        // that gone the kernel drops what it redirects
        if errors.is_empty()
            && let Some(e) = batch(host, IP, &s.unlinks).await
        {
            errors.push(format!("{IP}: {}", short(&e)));
        }
        let mut after = s.after.clone();
        if !errors.is_empty() {
            // some of the old may be there still: the next run takes it off
            after = State {
                summary: after.summary,
                ..s.during.clone()
            };
        }
        // not written: the state from before the batches has the next run do
        // it all again
        drop(write_state(host, &after));
        if after.summary != was.summary {
            log(host, &after.summary).await;
        }
        for e in &errors {
            log(host, e).await;
        }
    }
    Outcome {
        plan,
        steps,
        errors,
    }
}

fn write_state<R>(host: &Host<R>, s: &State) -> io::Result<()> {
    host.root.write_json(STATE, &s.to_json(), 0o644)
}

/// [`run`] under [`LOCK`], so runs from a burst of hotplug events take
/// turns.
pub async fn locked_run<R: Runner>(host: &Host<R>, clear: bool, dry: bool) -> Outcome {
    host.root.mkdir_all("/var/run/milkflint");
    let lock = if dry {
        None
    } else {
        FileLock::acquire(&host.root.path(LOCK)).ok()
    };
    let out = run(host, clear, dry).await;
    drop(lock);
    out
}
