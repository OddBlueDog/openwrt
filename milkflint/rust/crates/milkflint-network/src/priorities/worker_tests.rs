//! The worker on a router in a folder: `nft` keeps the tables it's given, and
//! anything it's asked can fail. Time is tokio's, paused.

use std::cell::RefCell;
use std::io;
use std::sync::{Arc, Mutex};

use milkflint_core::lock;
use milkflint_sys::nft::FakeNft;
use milkflint_sys::{FakeClock, Root};
use serde_json::json;

use super::*;
use crate::tests::{Answers, write};

/// The kernel's tables, and what else the router's programs say.
#[derive(Debug, Default)]
struct World {
    /// The classifier's table, as it was installed.
    inet: Option<String>,
    /// What puts downloads' marks back.
    netdev: Option<String>,
    no_egress: bool,
    /// The flow table doesn't count.
    uncounted: bool,
    /// Commands that fail, by the start of their line (`batch` for a table's
    /// text on stdin, which can be told by a part of it).
    fails: Vec<(&'static str, &'static str)>,
    dump: Value,
    addresses: Value,
    /// The bytes each of a class's devices sent, by its set.
    watched: Vec<(&'static str, u64)>,
    /// Every table text given, in order.
    batches: Vec<String>,
    /// Every command, the ones that fail too.
    asked: Vec<String>,
}

impl World {
    fn answer(&mut self, cmd: &Cmd) -> Option<Output> {
        let (line, input) = (cmd.display(), cmd.stdin_text());
        let world = self;
        world.asked.push(line.clone());
        let is = |start: &str, part: &str| line.starts_with(start) && input.contains(part);
        if world.fails.iter().any(|(start, part)| is(start, part)) {
            return Some(Output::failed(1, "Error: no\n"));
        }
        let table = |text: Option<&String>| {
            text.map_or_else(
                || Output::failed(1, "No such file\n"),
                |t| Output::ok(t.as_str()),
            )
        };
        Some(match line.as_str() {
            "/bin/ubus call network.interface dump" => Output::ok(world.dump.to_string()),
            "/sbin/ip -j addr show" => Output::ok(world.addresses.to_string()),
            "/usr/sbin/nft -c -f -" if world.no_egress => Output::failed(1, ""),
            "/usr/sbin/nft -c -f -" => Output::ok(""),
            "/usr/sbin/nft -f -" => {
                world.batches.push(input.clone());
                if input == nft::CLEAR {
                    (world.inet, world.netdev) = (None, None);
                } else if input.contains("table inet mf_priorities {") {
                    (world.inet, world.netdev) = (Some(input), None);
                } else if world.no_egress {
                    return Some(Output::failed(1, "Error: Could not process rule\n"));
                } else {
                    world.netdev = Some(input);
                }
                Output::ok("")
            }
            "/usr/sbin/nft -t list table inet mf_priorities" => table(world.inet.as_ref()),
            "/usr/sbin/nft -t list table netdev mf_priorities" => table(world.netdev.as_ref()),
            FLOWTABLE if world.uncounted => Output::ok("flowtable ft {\n}"),
            FLOWTABLE => Output::ok("flowtable ft {\n\tcounter\n}"),
            _ if line.contains("list set inet mf_priorities") => {
                let name = line.rsplit(' ').next()?;
                let mut set = format!("set {name} {{ type ether_addr\n");
                for (_, bytes) in world.watched.iter().filter(|(n, _)| *n == name) {
                    write!(
                        set,
                        "elements = {{ 02:00:00:00:00:50 expires 55s counter packets 9 bytes {bytes} }}"
                    )
                    .ok()?;
                }
                Output::ok(format!("{set}}}"))
            }
            _ => return None,
        })
    }
}

const FLOWTABLE: &str = "/usr/sbin/nft list flowtable inet fw4 ft";

thread_local! {
    /// The system log: every line this test's worker wrote to it.
    static LOG: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    /// Those that aren't errors.
    static NOTES: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

/// The errors logged since the last look.
fn logged() -> Vec<String> {
    LOG.take()
}

/// How often it was logged since the last look that the rules are back.
fn recovered() -> usize {
    let notes = NOTES.take();
    let back = |n: &&String| n.starts_with("priorities recovered: previous_generation=");
    assert_eq!(notes.iter().filter(back).count(), notes.len(), "{notes:?}");
    notes.len()
}

struct Router {
    _dir: tempfile::TempDir,
    env: Env<Answers>,
    kernel: FakeNft,
    world: Arc<Mutex<World>>,
}

const ON: &str = "config priorities 'priorities'\n\toption enabled '1'\n\toption line_down '20000'\n\
                  \toption p2p 'background'\n\toption downloads 'background'\n\
                  \toption watch_priority '1'\n";
const FIREWALL: &str = "config defaults\n\toption input 'REJECT'\n\
                        config zone\n\toption name 'lan'\n\tlist network 'lan'\n\
                        config zone\n\toption name 'wan'\n\toption masq '1'\n\tlist network 'wan'\n";

impl Router {
    fn new(milkflint: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        write(&root, "/etc/config/milkflint", milkflint);
        write(&root, "/etc/config/firewall", FIREWALL);
        write(&root, "/etc/config/network", "");
        write(&root, "/proc/sys/net/netfilter/nf_conntrack_acct", "1\n");
        write(&root, "/proc/net/nf_conntrack", "");
        let world = Arc::new(Mutex::new(World {
            dump: json!({ "interface": [
                { "interface": "lan", "up": true, "proto": "static", "l3_device": "br-lan" },
                { "interface": "wan", "up": true, "proto": "dhcp", "l3_device": "eth1",
                  "route": [ { "mask": 0 } ] },
            ] }),
            addresses: json!([
                { "ifname": "br-lan", "addr_info": [ { "local": "192.168.1.1", "prefixlen": 24 } ] },
                { "ifname": "eth1", "addr_info": [ { "local": "100.64.1.2", "prefixlen": 24 } ] },
            ]),
            ..World::default()
        }));
        let asked = Arc::clone(&world);
        let programs = Answers::new(move |cmd| lock(&asked).answer(cmd));
        let kernel = FakeNft::new();
        drop((logged(), recovered()));
        Self {
            _dir: dir,
            env: Env {
                host: Host::new(root, programs, FakeClock::new(1_796_067_142)),
                nft: Box::new(kernel.clone()),
                log: |line| LOG.with_borrow_mut(|log| log.push(line.to_owned())),
                note: |line| NOTES.with_borrow_mut(|notes| notes.push(line.to_owned())),
                failing: Mutex::default(),
            },
            kernel,
            world,
        }
    }

    fn world(&self) -> std::sync::MutexGuard<'_, World> {
        lock(&self.world)
    }

    /// How many commands so far start like this.
    fn asked(&self, start: &str) -> usize {
        let world = self.world();
        world.asked.iter().filter(|c| c.starts_with(start)).count()
    }

    /// The same router, its programs answered by `answer`.
    fn with(
        &self,
        answer: impl Fn(&Cmd) -> Option<Output> + Send + Sync + 'static,
    ) -> Env<Answers> {
        let host = &self.env.host;
        Env {
            host: Host {
                root: host.root.clone(),
                runner: Arc::new(Answers::new(answer)),
                clock: Arc::clone(&host.clock),
            },
            nft: Box::new(self.kernel.clone()),
            log: self.env.log,
            note: self.env.note,
            failing: Mutex::default(),
        }
    }

    fn status(&self) -> Value {
        self.env.host.root.read_json(STATUS).unwrap_or_default()
    }

    /// Waits until the status says so.
    async fn until(&self, key: &str, value: &str) {
        for _ in 0..40 {
            if self.status()[key] == value {
                return;
            }
            after(1).await;
        }
        panic!("never {key} {value}: {}", self.status());
    }

    /// The worker, for `seconds`, while `during` changes the router.
    async fn works(&self, seconds: u64, during: impl Future<Output = ()>) {
        let worker = async {
            tokio::join!(work(&self.env), during).0.unwrap();
        };
        let ended = tokio::time::timeout(Duration::from_secs(seconds), worker).await;
        assert!(ended.is_err(), "it never ends by itself");
    }

    /// The conntrack table with a download that had these bytes so far.
    fn downloaded(&self, up: u64, down: u64) {
        write(
            &self.env.host.root,
            "/proc/net/nf_conntrack",
            format!(
                "ipv4     2 tcp      6 431990 ESTABLISHED src=192.168.1.50 dst=198.51.100.7 \
                 sport=59652 dport=443 packets=2034 bytes={up} src=198.51.100.7 dst=100.64.1.2 \
                 sport=443 dport=59652 packets=3075 bytes={down} [ASSURED] mark=0 zone=0 use=2\n"
            ),
        );
    }
}

async fn after(seconds: u64) {
    tokio::time::sleep(Duration::from_secs(seconds)).await;
}

#[tokio::test(start_paused = true)]
async fn the_rules_go_in_and_come_back_when_something_takes_them() {
    let r = Router::new(ON);
    r.works(80, async {
        after(1).await;
        let st = r.status();
        assert_eq!(st["classifier_state"], "active", "{st}");
        assert_eq!(
            (&st["queue"], &st["restored"]),
            (&json!("off"), &json!("router"))
        );
        assert_eq!(st["line_kbit"], 20_000);
        let first = st["generation"].clone();
        assert!(r.world().inet.is_some() && r.world().netdev.is_some());

        // `fw4 flush`: seen within ten seconds, and back 15 after that
        (r.world().inet, r.world().netdev) = (None, None);
        after(12).await;
        let st = r.status();
        assert_eq!(st["classifier_state"], "uncertain");
        assert_eq!(
            st["message"],
            "The priority rules were removed. Putting them back."
        );
        after(15).await;
        assert_eq!(r.status()["classifier_state"], "active");
        assert!(r.world().inet.is_some() && r.world().netdev.is_some());
        let again = r.status()["generation"].clone();
        assert_eq!(
            (&again, first.is_string()),
            (&first, true),
            "the clock is still"
        );

        // a network set up again takes its hook with it, the table stays
        let without = |t: Option<String>| t.map(|t| t.replace("type filter hook", "# gone"));
        let netdev = without(r.world().netdev.take());
        r.world().netdev = netdev;
        after(12).await;
        assert_eq!(
            r.status()["message"],
            "A network's priority rules went with its device. Putting them back."
        );
        after(15).await;
        assert!(
            r.world()
                .netdev
                .as_ref()
                .unwrap()
                .contains("type filter hook")
        );
        assert_eq!(r.status()["classifier_state"], "active");
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_large_download_is_held_at_background_until_it_ends() {
    // swarms aren't looked for
    let r = Router::new(&ON.replace("p2p 'background'", "p2p 'off'"));
    r.works(60, async {
        // between the worker's looks
        after(1).await;
        // 32 MiB in two of them: large
        for t in 0..6_u64 {
            r.downloaded(1000 + t * 20_000, 1000 + t * 20_000_000);
            after(2).await;
        }
        let st = r.status();
        assert_eq!(
            (&st["detector_state"], &st["message"]),
            (&json!("active"), &Value::Null)
        );
        assert_eq!(st["devices"][0]["device"], "192.168.1.50");
        assert_eq!(st["devices"][0]["background"], 1);
        assert_eq!(st["total"], 1);
        let held = r.kernel.seen();
        let key = nft::flow_key_v4(
            "192.168.1.50".parse().unwrap(),
            "198.51.100.7".parse().unwrap(),
            false,
            59652,
            443,
        );
        let has = |bytes: &[u8]| bytes.windows(key.len()).any(|w| w == key);
        assert!(has(&held.last().unwrap().bytes));

        // over: missing from two looks, the kernel is told of none, once
        write(&r.env.host.root, "/proc/net/nf_conntrack", "");
        after(4).await;
        let told = r.kernel.seen();
        assert!(!has(&told.last().unwrap().bytes));
        assert_eq!(r.status()["total"], 0);
        after(4).await;
        assert_eq!(r.kernel.seen().len(), told.len());
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn counters_that_cannot_be_read_mark_nothing() {
    let r = Router::new(ON);
    r.works(60, async {
        r.downloaded(1000, 1000);
        after(1).await;
        assert_eq!(r.status()["detector_state"], "active");
        // the same bytes for ten seconds
        after(12).await;
        let st = r.status();
        assert_eq!(st["detector_state"], "waiting");
        assert_eq!(
            st["message"],
            "No fresh connection counters. Waiting for traffic."
        );
        // half a line of the table
        write(&r.env.host.root, "/proc/net/nf_conntrack", "ipv4 2 tcp 6 9");
        after(2).await;
        let st = r.status();
        assert_eq!(st["detector_state"], "unavailable");
        assert_eq!(
            st["message"],
            "Connection counters are unavailable or incomplete."
        );
        assert_eq!(st["classifier_state"], "active", "the rules stay");
        // accounting switched off
        r.downloaded(1000, 1000);
        write(
            &r.env.host.root,
            "/proc/sys/net/netfilter/nf_conntrack_acct",
            "0\n",
        );
        after(12).await;
        assert_eq!(
            r.status()["message"],
            "Connection or software offload accounting unavailable."
        );
        write(
            &r.env.host.root,
            "/proc/sys/net/netfilter/nf_conntrack_acct",
            "1\n",
        );
        after(2).await;
        assert_eq!(r.status()["detector_state"], "waiting", "read again");
    })
    .await;
    assert_eq!(r.kernel.seen().len(), 0);
}

#[tokio::test(start_paused = true)]
async fn software_offloading_counts_only_with_its_counter() {
    let r = Router::new(ON);
    let offload = FIREWALL.replace("'REJECT'\n", "'REJECT'\n\toption flow_offloading '1'\n");
    write(&r.env.host.root, "/etc/config/firewall", offload);
    r.works(90, async {
        after(1).await;
        assert_eq!(r.status()["detector_state"], "active");
        // nothing changes for a while: the rules and the counter are looked
        // at every ten seconds, not at every sample
        after(40).await;
        assert_eq!(r.asked("/usr/sbin/nft -t list table inet"), 4);
        assert_eq!(r.asked(FLOWTABLE), 5);
        // and what each device sent as games or calls, every four
        let watched = "/usr/sbin/nft -n list set inet mf_priorities watch_game";
        assert_eq!(r.asked(watched), 11);
        r.world().uncounted = true;
        after(12).await;
        assert_eq!(r.status()["detector_state"], "unavailable");
        r.world().uncounted = false;
        after(2).await;
        assert_ne!(r.status()["detector_state"], "unavailable");
        r.world().fails.push((FLOWTABLE, ""));
        after(12).await;
        assert_eq!(r.status()["detector_state"], "unavailable");
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_connection_the_kernel_cannot_take_starts_over() {
    let kernel = FakeNft::new().answer(Err(io::Error::from_raw_os_error(2)));
    let mut r = Router::new(ON);
    r.env.nft = Box::new(kernel.clone());
    r.works(60, async {
        after(1).await;
        for t in 0..4_u64 {
            r.downloaded(1000 + t * 20_000, 1000 + t * 20_000_000);
            after(2).await;
        }
        let st = r.status();
        assert_eq!(st["classifier_state"], "uncertain");
        assert_eq!(
            st["message"],
            "Could not apply traffic priorities. Check the system log."
        );
        after(20).await;
        assert_eq!(r.status()["classifier_state"], "active");
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_device_that_uses_a_priority_for_bulk_is_reported() {
    // no transfers looked for: only what each device sends as games or calls
    let quiet = ON.replace("'background'", "'off'");
    let r = Router::new(&quiet);
    r.works(60, async {
        after(1).await;
        for t in 0..5_u64 {
            r.world().watched = vec![("watch_game", t * 2_000_000)];
            after(4).await;
        }
        let st = r.status();
        assert_eq!(st["detector_state"], "off");
        assert_eq!(st["watch"]["alerts"][0]["device"], "02:00:00:00:00:50");
        assert_eq!(st["watch"]["alerts"][0]["priority"], "gaming");
        // a reading missed starts the count again
        r.world().fails.push(("/usr/sbin/nft -n list set", ""));
        after(4).await;
        assert_eq!(r.status()["watch"]["unavailable"], true);
        assert_eq!(r.status()["watch"]["alerts"], json!([]));
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn an_nft_without_counters_in_sets_still_gets_the_rules() {
    let r = Router::new(ON);
    r.world().fails.push(("/usr/sbin/nft -f", "set watch_game"));
    r.works(10, async {
        after(1).await;
        let st = r.status();
        assert_eq!(st["classifier_state"], "active");
        assert_eq!(st["watch"]["unavailable"], true);
        assert!(!r.world().inet.as_ref().unwrap().contains("watch_game"));
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_kernel_that_cannot_put_marks_back_still_gets_the_rules() {
    // no egress hook in it, and there never will be
    let r = Router::new(ON);
    r.world().no_egress = true;
    r.works(10, async {
        after(1).await;
        assert_eq!(r.status()["classifier_state"], "active");
        assert_eq!(r.status()["restored"], "nowhere");
    })
    .await;
    // refused for another reason: tried again, with nothing else to write
    let quiet = ON.replace("'background'", "'off'") + "\toption watch_priority '0'\n";
    let r = Router::new(&quiet);
    r.world()
        .fails
        .push(("/usr/sbin/nft -f", "table netdev mf_priorities {"));
    r.works(40, async {
        after(1).await;
        let st = r.status();
        assert_eq!(
            (&st["restored"], &st["watch"]),
            (&json!("retrying"), &Value::Null)
        );
        after(15).await;
        assert_eq!(r.status()["restored"], "retrying");
        let lines = logged();
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].starts_with("op=install_restore "), "{lines:?}");
        r.world().fails.clear();
        after(15).await;
        assert_eq!(r.status()["restored"], "router");
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn what_rules_the_priorities_out_takes_them_away() {
    for (milkflint, firewall, why) in [
        ("", FIREWALL.to_owned(), "Off"),
        (
            "config mode 'mode'\n\toption mode 'ap'\n",
            FIREWALL.to_owned(),
            "Unavailable in access point mode.",
        ),
        (
            "",
            FIREWALL.replace(
                "'REJECT'\n",
                "'REJECT'\n\toption flow_offloading '1'\n\toption flow_offloading_hw '1'\n",
            ),
            "Hardware offloading sends connections past the priority rules.",
        ),
    ] {
        let on = if why == "Off" { "" } else { ON };
        let r = Router::new(&format!("{on}{milkflint}"));
        write(&r.env.host.root, "/etc/config/firewall", firewall);
        r.world().inet = Some("an earlier worker's".to_owned());
        r.works(60, async {}).await;
        assert_eq!(r.world().batches, [nft::CLEAR], "{why}: once");
        assert!(r.world().inet.is_none());
        let st = r.status();
        assert_eq!(
            (&st["classifier_state"], &st["message"]),
            (&json!("off"), &json!(why))
        );
        assert_eq!(plan(&r.env).await, Ok(String::new()));
    }
}

#[tokio::test(start_paused = true)]
async fn networks_that_cannot_be_told_apart_get_no_rules() {
    let r = Router::new(ON);
    let network = "config rule\n\toption tos '16'\n\toption lookup '100'\n";
    write(&r.env.host.root, "/etc/config/network", network);
    r.world().inet = Some("an earlier worker's".to_owned());
    let why = "A route is chosen by DSCP, which the priorities would change";
    assert_eq!(plan(&r.env).await, Err(why));
    assert!(r.world().inet.is_some(), "a preview changes nothing");
    r.works(40, async {
        after(1).await;
        assert!(r.world().inet.is_none());
        assert_eq!(r.status()["message"], why);
        // and in place once it's gone
        write(&r.env.host.root, "/etc/config/network", "");
        after(16).await;
        assert_eq!(r.status()["classifier_state"], "active");
    })
    .await;
    // nor when they can't be taken out
    write(&r.env.host.root, "/etc/config/network", network);
    r.world().fails.push(("/usr/sbin/nft -f", "destroy table"));
    let failed = "Could not apply traffic priorities. Check the system log.";
    assert_eq!(start(&r.env, &mut None).await, Err(failed));
    assert_eq!(r.status()["classifier_state"], "uncertain");
}

#[tokio::test(start_paused = true)]
async fn what_cannot_be_read_leaves_the_rules_as_they_are() {
    type Change = fn(&Router);
    let cases: [(&str, Change); 9] = [
        ("Router settings unavailable", |r| {
            write(&r.env.host.root, "/etc/config/firewall", "config zone 'x\n");
        }),
        ("Router settings unavailable", |r| {
            write(&r.env.host.root, "/etc/config/sqm", "config queue 'x\n");
        }),
        ("Router settings unavailable", |r| {
            r.env.host.root.remove("/etc/config/network");
        }),
        ("Missing network status", |r| r.world().dump = json!({})),
        ("Missing interface addresses", |r| {
            r.world().addresses = json!({});
        }),
        ("Invalid priority rules", |r| {
            let bad = format!("{ON}\toption rules '[1]'\n");
            write(&r.env.host.root, "/etc/config/milkflint", bad);
        }),
        ("Check the line speed for large downloads.", |r| {
            let bad = ON.replace("20000", "fast");
            write(&r.env.host.root, "/etc/config/milkflint", bad);
        }),
        (
            "Could not apply traffic priorities. Check the system log.",
            |r| r.world().fails.push(("/bin/ubus", "")),
        ),
        (
            "Could not apply traffic priorities. Check the system log.",
            |r| {
                r.world()
                    .fails
                    .push(("/usr/sbin/nft -f", "table inet mf_priorities {"));
            },
        ),
    ];
    for (why, change) in cases {
        let r = Router::new(&ON.replace("watch_priority '1'", "watch_priority '0'"));
        let earlier = Some("an earlier worker's".to_owned());
        r.world().inet.clone_from(&earlier);
        change(&r);
        assert_eq!(start(&r.env, &mut None).await, Err(why));
        if why != "Missing network status" && why != "Missing interface addresses" {
            assert_eq!(r.world().inet, earlier, "{why}");
        }
        // there's no second try without alerts when there are none
        assert!(r.asked("/usr/sbin/nft -f") <= 1, "{why}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_queue_that_sorts_puts_the_marks_back_by_itself() {
    let r = Router::new(&format!(
        "{ON}config cake 'cake'\n\toption dscp_restore '1'\n"
    ));
    let sqm = tests::SQM.replace("pppoe-wan", "eth1");
    write(&r.env.host.root, "/etc/config/sqm", &sqm);
    r.works(10, async {
        after(1).await;
        let st = r.status();
        assert_eq!(
            (&st["queue"], &st["restored"]),
            (&json!("sorted"), &json!("queue"))
        );
        assert!(r.world().netdev.is_none());
    })
    .await;
    // one with settings of its own doesn't
    write(
        &r.env.host.root,
        "/etc/config/sqm",
        sqm.replace("diffserv4", "besteffort"),
    );
    r.works(10, async {
        after(1).await;
        let st = r.status();
        assert_eq!(
            (&st["queue"], &st["restored"]),
            (&json!("unsorted"), &json!("router"))
        );
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn with_several_connections_only_the_one_in_use_has_a_queue() {
    let r = Router::new(&format!(
        "{ON}\toption queue 'eth1'\nconfig cake 'cake'\n\toption dscp_restore '1'\n"
    ));
    // the queue is pppoe-wan's, and the only way out now is eth1
    write(&r.env.host.root, "/etc/config/sqm", tests::SQM);
    let wan = "config interface 'wan'\n\toption enabled '1'\n";
    for (mwan3, queue) in [
        (String::new(), "sorted"),
        (wan.to_owned(), "off"),
        (
            format!("config globals 'globals'\n\toption enabled '0'\n{wan}"),
            "sorted",
        ),
        ("config globals 'globals'\n".to_owned(), "sorted"),
    ] {
        write(&r.env.host.root, "/etc/config/mwan3", &mwan3);
        let text = plan(&r.env).await.unwrap();
        assert!(
            text.starts_with(&format!("# queue {queue} rate 20000 ")),
            "{mwan3}{text}"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn a_vpns_tunnels_are_not_other_connections() {
    let r = Router::new(&format!(
        "{ON}config cake 'cake'\n\toption dscp_restore '1'\n"
    ));
    let (firewall, network, dump) = tests::tvs_on_two_tunnels();
    write(&r.env.host.root, "/etc/config/firewall", firewall);
    write(&r.env.host.root, "/etc/config/network", network);
    write(
        &r.env.host.root,
        "/etc/config/sqm",
        tests::SQM.replace("pppoe-wan", "eth1.31"),
    );
    r.world().dump = dump;
    r.works(60, async {
        for _ in 0..5 {
            after(10).await;
            let st = r.status();
            assert_eq!(st["classifier_state"], "active", "{st}");
            assert_eq!(st["queue"], "sorted");
            assert!(st["generation"].is_string());
        }
    })
    .await;
    // One moved to the main table is.
    let wg_out = r.world().dump["interface"][2].take();
    let mut in_main = wg_out.clone();
    in_main["ip4table"] = json!(254);
    r.world().dump["interface"][2] = in_main;
    r.works(40, async {
        after(1).await;
        let st = r.status();
        assert_eq!(st["classifier_state"], "uncertain");
        assert_eq!(st["message"], "Multiple internet connections are active");
        assert!(r.world().inet.is_none());
        r.world().dump["interface"][2] = wg_out;
        after(16).await;
        assert_eq!(r.status()["classifier_state"], "active");
    })
    .await;
}

/// Why there are no rules with Smart Queue and two connections: it sorts the
/// downloads of one.
const MANY_WANS: &str = "Multiple internet connections are active";

fn second_wan(r: &Router, on: bool) {
    let mut dump = r.world().dump.clone();
    let interfaces = dump["interface"].as_array_mut().unwrap();
    interfaces.truncate(2);
    if on {
        let mut other = interfaces[1].clone();
        (other["interface"], other["l3_device"]) = (json!("wanb"), json!("eth2"));
        interfaces.push(other);
    }
    r.world().dump = dump;
}

#[tokio::test(start_paused = true)]
async fn an_error_that_lasts_is_logged_once() {
    let r = Router::new(&format!(
        "{ON}config cake 'cake'\n\toption dscp_restore '1'\n"
    ));
    let sqm = tests::SQM.replace("pppoe-wan", "eth1");
    write(&r.env.host.root, "/etc/config/sqm", sqm);
    second_wan(&r, true);
    r.works(400, async {
        after(1).await;
        for tries in 1..=8 {
            assert_eq!(r.asked("/bin/ubus"), tries);
            // each one is in the status, whatever was there
            let st = r.status();
            assert_eq!(st["classifier_state"], "uncertain");
            assert_eq!(st["message"], MANY_WANS);
            write(&r.env.host.root, STATUS, "{}");
            after(15).await;
        }
        assert_eq!(logged(), [MANY_WANS]);

        // another error is logged, and then the first again
        r.world().addresses = json!({});
        second_wan(&r, false);
        after(45).await;
        assert_eq!(logged(), ["Missing interface addresses"]);
        r.world().addresses = json!([
            { "ifname": "br-lan", "addr_info": [ { "local": "192.168.1.1", "prefixlen": 24 } ] },
        ]);
        second_wan(&r, true);
        after(45).await;
        assert_eq!(logged(), [MANY_WANS]);

        // the rules go in, and are lost the same way over and over: said
        // once, until they were found in place
        second_wan(&r, false);
        after(30).await;
        assert_eq!(logged(), [""; 0]);
        for _ in 0..2 {
            for lines in [&["op=check_table", REMOVED][..], &[], &[]] {
                r.world().inet = None;
                // in the status each time
                r.until("message", REMOVED).await;
                assert_eq!(ops(&logged()), lines);
                r.until("classifier_state", "active").await;
            }
            assert_eq!(recovered(), 1);
            after(12).await;
        }
    })
    .await;
}

const REMOVED: &str = "The priority rules were removed. Putting them back.";
const NOT_APPLIED: &str = "Could not apply traffic priorities. Check the system log.";

/// The start of each line: a command's name, or the whole message.
fn ops(lines: &[String]) -> Vec<&str> {
    let op = |l: &'_ String| l.find(" prog=").or_else(|| l.find(" elapsed_ms="));
    lines
        .iter()
        .map(|l| op(l).and_then(|at| l.get(..at)).unwrap_or(l))
        .collect()
}

#[tokio::test(start_paused = true)]
async fn connections_the_kernel_never_takes_are_logged_once() {
    let refused = |errno| Err(io::Error::from_raw_os_error(errno));
    let kernel = FakeNft::new()
        .answer(refused(2))
        .answer(refused(2))
        .answer(refused(2))
        .answer(refused(1))
        .answer(Ok(()))
        .answer(refused(2));
    let mut r = Router::new(ON);
    r.env.nft = Box::new(kernel.clone());
    let both = ["op=refresh", NOT_APPLIED];
    // after so many tries: what was logged, whether the rules were said to be
    // back, and how often they have gone in
    let tries = [
        (1, &both[..], 0, 1),
        (3, &[], 1, 3),
        // for another reason: only the line with the reason differs
        (4, &both[..1], 0, 4),
        (5, &[], 0, 5),
        // it had worked
        (6, &both[..], 0, 5),
        (8, &[], 1, 6),
    ];
    r.works(400, async {
        // never at the same moment as one of the worker's looks
        tokio::time::sleep(Duration::from_millis(500)).await;
        let mut at = 0_u64;
        for (tries, lines, back, installed) in tries {
            while kernel.seen().len() < tries {
                at += 1;
                assert!(at < 150, "{tries} tries: {}", r.status());
                r.downloaded(1000 + at * 20_000, 1000 + at * 20_000_000);
                after(2).await;
            }
            assert_eq!(ops(&logged()), lines, "after {tries}");
            assert_eq!(recovered(), back, "after {tries}");
            let table = "table inet mf_priorities {";
            let batches = r.world().batches.clone();
            let installs = batches.iter().filter(|b| b.contains(table)).count();
            assert_eq!(installs, installed, "after {tries}");
        }
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn one_table_that_cannot_be_read_is_logged_once() {
    let r = Router::new(ON);
    let netdev = ("/usr/sbin/nft -t list table netdev", "");
    r.works(400, async {
        after(12).await;
        for _ in 0..2 {
            // the other one is read each time, just before
            r.world().fails.push(netdev);
            let before = r.asked("/usr/sbin/nft -t list table inet");
            after(110).await;
            assert!(r.asked("/usr/sbin/nft -t list table inet") > before + 3);
            assert_eq!(ops(&logged()), ["op=check_restore", REMOVED]);
            assert_eq!(recovered(), 1);
            r.world().fails.clear();
            after(40).await;
            assert_eq!(r.status()["classifier_state"], "active");
            assert_eq!(logged(), [""; 0]);
        }
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_command_that_keeps_failing_is_logged_once() {
    let r = Router::new(ON);
    // whatever nft is given: with the counters in sets, then without
    r.world().fails.push(("/usr/sbin/nft -f", ""));
    r.works(200, async {
        after(50).await;
        assert_eq!(r.asked("/usr/sbin/nft -f"), 8);
        let lines = logged();
        assert_eq!(
            ops(&lines),
            ["op=install", "op=install_no_watch", NOT_APPLIED]
        );
        assert!(lines[0].contains(" batch_bytes="), "{}", lines[0]);
        r.world().fails.clear();
        after(15).await;
        assert_eq!(r.status()["classifier_state"], "active");

        // what only a watch in progress asks for: every four seconds, and
        // logged again once it had worked
        let sets = ("/usr/sbin/nft -n list set", "");
        for _ in 0..2 {
            r.world().fails.push(sets);
            after(20).await;
            assert_eq!(ops(&logged()), ["op=watch_game"]);
            r.world().fails.clear();
            after(8).await;
        }
        assert_eq!(r.status()["classifier_state"], "active");
        assert_eq!(logged(), [""; 0]);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn the_preview_changes_with_what_the_worker_reads_once() {
    let r = Router::new(ON);
    let first = plan(&r.env).await.unwrap();
    assert!(
        first.starts_with(
            "# queue off rate 20000 p2p Background from 10 peers at 2000 kbit/s \
         downloads Background offload false\n"
        ),
        "{first}"
    );
    assert!(first.contains("table inet mf_priorities {"));
    assert!(first.contains("table netdev mf_priorities {"));
    assert_eq!(plan(&r.env).await.unwrap(), first);
    let milk = ON.replace("20000", "30000");
    write(&r.env.host.root, "/etc/config/milkflint", milk);
    assert_ne!(plan(&r.env).await.unwrap(), first);
    assert_eq!(r.world().batches.len(), 0, "nothing installed");
}

#[tokio::test(start_paused = true)]
async fn a_providers_text_that_is_not_utf8_stops_nothing() {
    let r = Router::new(ON);
    let mut dump = r.world().dump.clone();
    dump["interface"][1]["data"] = json!({ "domain": "caf#" });
    // as the provider's DHCP server sent it, in Latin-1
    let mut stdout = dump.to_string().into_bytes();
    for byte in stdout.iter_mut().filter(|b| **b == b'#') {
        *byte = 0xe9;
    }
    let world = Arc::clone(&r.world);
    let env = r.with(move |cmd| {
        if cmd.display().starts_with("/bin/ubus") {
            let stdout = stdout.clone();
            return Some(Output {
                stdout,
                ..Output::ok("")
            });
        }
        lock(&world).answer(cmd)
    });
    assert_eq!(plan(&env).await, plan(&r.env).await);
    assert!(plan(&env).await.is_ok());
}

#[tokio::test(start_paused = true)]
async fn a_program_that_is_missing_or_says_too_much() {
    let r = Router::new(ON);
    let none = run(&r.env, "op", "/bin/none", &[], Some("x")).await;
    assert_eq!(none, Err("Could not read router state"));
    let cut = r.with(|_| {
        Some(Output {
            truncated: true,
            ..Output::ok("{")
        })
    });
    assert_eq!(plan(&cut).await, Err("Incomplete router state"));
}

#[test]
fn the_tool_by_its_arguments() {
    assert_eq!(main(&[]), 2);
    assert_eq!(main(&["preview".into()]), 2);
    assert_eq!(exit_code(Some(Ok(()))), 0);
    assert_eq!((exit_code(Some(Err("why"))), exit_code(None)), (1, 1));
    if std::env::var_os("MILKFLINT_LINUX").is_none() {
        return;
    }
    // the container has no settings to go by
    assert_eq!(main(&["plan".into()]), 1);
    let _worker = std::thread::spawn(|| main(&["run".into()]));
    let said = || {
        Root::system()
            .read(STATUS)
            .ok()
            .flatten()
            .unwrap_or_default()
    };
    for _ in 0..200 {
        if said().contains("Router settings unavailable") {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(said().contains("Router settings unavailable"), "{}", said());
    // nor nft to take rules out with
    assert_eq!(main(&["clear".into()]), 1);
}
