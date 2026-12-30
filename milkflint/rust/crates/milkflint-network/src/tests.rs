//! What the features' tests share: files on a fixture root, ubus with
//! others' objects on it, and what a scripted runner was asked.

use std::time::Duration;
use std::{fmt, io};

use milkflint_sys::{Cmd, FakeRunner, Lines, Output, RawLines, Root, Runner};
use milkflint_ubus::testing::FakeUbusd;
use milkflint_ubus::{Bus, Call, HandlerError, Object, Policy};
use serde_json::Value;

/// A file under `root`, its folders made.
pub(crate) fn write(root: &Root, path: &str, text: impl AsRef<[u8]>) {
    let p = root.path(path);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

/// The programs a runner was asked for, in order.
pub(crate) fn ran(runner: &FakeRunner) -> Vec<String> {
    runner.seen().iter().map(Cmd::display).collect()
}

/// Programs that a function stands in for: each command's answer, none for
/// one that isn't there.
pub(crate) struct Answers(Box<Answer>);
type Answer = dyn Fn(&Cmd) -> Option<Output> + Send + Sync;

impl Answers {
    pub(crate) fn new(f: impl Fn(&Cmd) -> Option<Output> + Send + Sync + 'static) -> Self {
        Self(Box::new(f))
    }
}

impl fmt::Debug for Answers {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Answers")
    }
}

impl Runner for Answers {
    fn run(&self, cmd: Cmd) -> impl Future<Output = io::Result<Output>> + Send {
        std::future::ready((self.0)(&cmd).ok_or_else(|| io::ErrorKind::NotFound.into()))
    }

    fn lines(&self, _: Cmd) -> io::Result<Lines> {
        Err(io::ErrorKind::Unsupported.into())
    }

    fn raw_lines(&self, _: Cmd) -> io::Result<RawLines> {
        Err(io::ErrorKind::Unsupported.into())
    }

    fn start(&self, cmd: Cmd) -> io::Result<()> {
        (self.0)(&cmd)
            .map(drop)
            .ok_or_else(|| io::ErrorKind::NotFound.into())
    }
}

/// A connection to ubus with the objects other services have on it, and
/// what to keep while it's used.
pub(crate) async fn ubus(objects: Vec<Object>) -> (Bus, impl Sized) {
    let fake = FakeUbusd::start().unwrap();
    let others = Bus::start_at(fake.path(), objects);
    others.connected(Duration::from_secs(5)).await.unwrap();
    let bus = Bus::start_at(fake.path(), Vec::new());
    bus.connected(Duration::from_secs(5)).await.unwrap();
    (bus, (fake, others))
}

/// `object` with a method that answers `reply`, whatever it's given.
pub(crate) fn says(object: Object, method: &str, policy: &'static Policy, reply: Value) -> Object {
    object.method(method, policy, move |_: Call, _: Value| {
        let reply = reply.clone();
        async move { Ok::<_, HandlerError>(reply) }
    })
}

#[test]
fn a_tool_without_ubus_still_does_its_work() {
    // no ubusd here: a call would fail, the work goes on
    let connected = crate::with_bus(async |bus| bus.connected(Duration::ZERO).await.is_ok());
    assert_eq!(connected, Some(false));
}

#[test]
fn each_features_objects_are_the_ones_the_pages_call() {
    let served = [
        crate::autorate::objects,
        crate::connections::objects,
        crate::core_stats::objects,
        crate::ddns::objects,
        crate::diagnostics::objects,
        crate::mode::objects,
        crate::openvpn::objects,
        crate::processes::objects,
        crate::tailscale::objects,
        crate::tuning::objects,
        crate::upnp::objects,
        crate::vpn::objects,
    ]
    .iter()
    .flat_map(|objects| objects())
    .map(|o| {
        let methods: Vec<&str> = o.method_names().collect();
        format!("{} {}", o.name(), methods.join(" "))
    })
    .collect::<Vec<_>>();
    assert_eq!(
        served,
        [
            "milkflint.autorate status",
            "milkflint.connections list",
            "milkflint neighbors stats sqm_status priorities cake_rtt pipeline processes",
            "milkflint.ddns status sync update log",
            "milkflint.diagnostics capabilities ping traceroute nslookup arp_scan neighbours",
            "milkflint.mode status switch",
            "milkflint.openvpn status server_setup device_new device_files client_import",
            "milkflint.processes signal",
            "milkflint.tailscale status exit_nodes link login logout ping check",
            "milkflint.tuning status",
            "milkflint.upnp mappings clear",
            "milkflint.vpn status keys pubkey udp_ports tcp_ports",
        ]
    );
}
