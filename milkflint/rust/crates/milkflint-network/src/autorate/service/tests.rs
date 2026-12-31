//! The engine against a pretend router: sqm's config and the devices as
//! files, and qdiscs that keep what they're set to.

use std::collections::BTreeMap;
use std::io;
use std::sync::Arc;
use std::time::Duration;

use milkflint_sys::netlink::cake::{Cake, Kind};
use milkflint_sys::{Clock, Root, SystemClock};
use milkflint_ubus::testing::Logged;

use super::*;
use crate::autorate::icmp::packet;

#[derive(Default)]
struct Qdiscs {
    cakes: Vec<Cake>,
    /// Every change asked for: the device's index and kbit/s.
    set: Vec<(u32, u64)>,
    /// netlink answers nothing.
    silent: bool,
    /// Every change is refused; how many there were.
    refuses: bool,
    refused: u32,
}

impl Shaper for Qdiscs {
    fn cakes(&mut self) -> io::Result<Vec<Cake>> {
        if self.silent {
            return Err(io::ErrorKind::TimedOut.into());
        }
        Ok(self.cakes.clone())
    }

    fn set_rate(&mut self, cake: &Cake, rate: u64) -> io::Result<()> {
        if self.refuses {
            self.refused += 1;
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let found = self
            .cakes
            .iter_mut()
            .find(|c| c.ifindex == cake.ifindex && c.handle == cake.handle)
            .ok_or(io::ErrorKind::NotFound)?;
        found.rate = rate;
        self.set.push((cake.ifindex, rate / 125));
        Ok(())
    }
}

const SQM: &str = "
config queue 'line'
	option interface 'pppoe-wan'
	option enabled '1'
	option download '80000'
	option upload '20000'
	option autorate '1'
	option autorate_download_min '20000'
	option autorate_download_max '200000'
	option autorate_upload_min '5000'
	option autorate_upload_max '40000'
	list autorate_reflector '10.0.0.1'
	list autorate_reflector '10.0.0.2'
";

const WAN: u32 = 7;
const IFB: u32 = 8;

fn cake(ifindex: u32, handle: u32, kbit: u64) -> Cake {
    Cake {
        ifindex,
        handle,
        kind: Kind::Cake,
        rate: kbit * 125,
        autorate: false,
        size_table: false,
    }
}

struct Router {
    dir: tempfile::TempDir,
    engine: Engine<Qdiscs>,
    ms: u64,
    rx: u64,
    /// Probes sent so far.
    sent: usize,
}

impl Router {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let mut r = Self {
            engine: Engine::new(Root::at(dir.path()), Qdiscs::default()),
            dir,
            ms: 0,
            rx: 0,
            sent: 0,
        };
        r.sqm(SQM);
        r.device("pppoe-wan", WAN);
        r.device("ifb4pppoe-wan", IFB);
        r.engine.shaper.cakes = vec![cake(WAN, 1, 20_000), cake(IFB, 2, 80_000)];
        r.refresh();
        r
    }

    fn write(&self, path: &str, text: &str) {
        let path = self.dir.path().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn sqm(&self, text: &str) {
        self.write("etc/config/sqm", text);
    }

    fn device(&self, name: &str, index: u32) {
        self.write(&format!("sys/class/net/{name}/ifindex"), &index.to_string());
    }

    fn now(&self) -> Now {
        Now {
            mono: Duration::from_millis(self.ms),
            day_ms: u32::try_from(self.ms).unwrap(),
        }
    }

    fn refresh(&mut self) {
        let now = self.now();
        self.engine.refresh(now);
    }

    /// Time passes with `kbit` coming down, each probe answered after `rtt`.
    fn run(&mut self, seconds: u64, kbit: u64, rtt: u64) {
        let mut coming: Vec<(u64, Vec<u8>)> = Vec::new();
        for _ in 0..seconds * 10 {
            self.ms += 100;
            self.rx += kbit * 100 / 8;
            self.write(
                "sys/class/net/pppoe-wan/statistics/rx_bytes",
                &self.rx.to_string(),
            );
            self.write("sys/class/net/pppoe-wan/statistics/tx_bytes", "0");
            let now = self.now();
            for (_, reply) in coming.iter().filter(|(due, _)| *due <= self.ms) {
                self.engine.received("pppoe-wan", reply, now);
            }
            coming.retain(|(due, _)| *due > self.ms);
            for p in self.engine.step(now) {
                assert_eq!((p.device.as_str(), p.ifindex), ("pppoe-wan", WAN));
                self.sent += 1;
                // answered as an echo where it was one, else not at all
                if p.packet[0] == 8 {
                    let id = u16::from_be_bytes([p.packet[4], p.packet[5]]);
                    let seq = u16::from_be_bytes([p.packet[6], p.packet[7]]);
                    coming.push((self.ms + rtt, packet(p.to, 0, id, seq, &[])));
                }
            }
        }
    }

    fn line(&self) -> wire::Line {
        self.engine.status(self.now().mono).lines.remove(0)
    }

    fn rates(&self) -> BTreeMap<u32, u64> {
        self.engine
            .shaper
            .cakes
            .iter()
            .map(|c| (c.ifindex, c.rate / 125))
            .collect()
    }
}

fn rates(up: u64, down: u64) -> BTreeMap<u32, u64> {
    BTreeMap::from([(WAN, up), (IFB, down)])
}

#[test]
fn follows_a_line_and_puts_it_back() {
    let mut r = Router::new();
    assert_eq!(r.line().state, State::NoReply);
    r.run(10, 78_000, 20);
    assert!(r.sent > 90);
    let line = r.line();
    assert_eq!((line.state, line.delay_ms), (State::Measuring, Some(0)));
    let down = line.download.unwrap();
    assert!(down.shaped > 90_000, "{down:?}");
    assert_eq!(
        (down.min, down.typical, down.max),
        (20_000, 80_000, 200_000)
    );
    assert_eq!(r.rates()[&IFB], u64::from(down.shaped));
    assert_eq!(r.rates()[&WAN], 20_000);
    // the delay grows: down it comes
    r.run(3, 60_000, 200);
    assert!(r.rates()[&IFB] < 60_000, "{:?}", r.rates());
    r.engine.restore();
    assert_eq!(r.rates(), rates(20_000, 80_000));
}

#[test]
fn an_idle_line_is_not_probed() {
    let mut r = Router::new();
    r.run(31, 0, 20);
    assert_eq!(r.line().state, State::Idle);
    assert!(!r.engine.awake());
    let asked = r.sent;
    r.run(10, 0, 20);
    assert_eq!(r.sent, asked);
    r.run(5, 50_000, 20);
    assert!(r.sent > asked);
    assert!(r.engine.awake());
}

#[test]
fn losing_one_counter_read_does_not_count_the_devices_whole_lifetime() {
    let mut r = Router::new();
    r.rx = 1_000_000_000;
    r.run(32, 0, 20);
    assert_eq!(r.line().state, State::Idle);
    std::fs::remove_file(
        r.dir
            .path()
            .join("sys/class/net/pppoe-wan/statistics/rx_bytes"),
    )
    .unwrap();
    r.ms += 2000;
    assert_eq!(r.engine.step(r.now()), []);
    r.ms += 2000;
    r.run(1, 0, 20);
    assert_eq!(r.line().state, State::Idle);
}

#[test]
fn a_save_takes_effect_and_the_new_typical_speed_is_what_it_goes_back_to() {
    let mut r = Router::new();
    r.run(10, 78_000, 20);
    // sqm restarts the queue at the new speed: new handles
    r.sqm(&SQM.replace("download '80000'", "download '60000'"));
    r.engine.shaper.cakes = vec![cake(WAN, 3, 20_000), cake(IFB, 4, 60_000)];
    r.refresh();
    assert_eq!(r.line().download.unwrap().shaped, 60_000);
    r.run(10, 58_000, 20);
    assert!(r.rates()[&IFB] > 60_000);
    r.engine.restore();
    assert_eq!(r.rates(), rates(20_000, 60_000));
}

#[test]
fn turned_off_the_queue_is_left_at_its_fixed_speed() {
    let mut r = Router::new();
    r.run(10, 78_000, 20);
    r.sqm(&SQM.replace("option autorate '1'", "option autorate '0'"));
    r.refresh();
    assert_eq!(r.engine.status(Duration::ZERO).lines, []);
    assert_eq!(r.rates(), rates(20_000, 80_000));
}

#[test]
fn one_direction_can_go_back_to_fixed_while_the_other_keeps_varying() {
    let mut r = Router::new();
    r.run(10, 78_000, 20);
    assert!(r.rates()[&IFB] > 80_000);
    r.sqm(
        &SQM.replace("option autorate_download_min '20000'", "")
            .replace("download '80000'", "download '75000'"),
    );
    r.engine.shaper.set.clear();
    r.refresh();
    assert_eq!(r.engine.shaper.set, [(IFB, 75_000)]);
    assert_eq!(r.line().download, None);
    assert!(r.line().upload.is_some());
    r.run(2, 0, 20);
    assert_eq!(r.rates(), rates(20_000, 75_000));
}

#[test]
fn a_queue_sqm_made_anew_underneath_is_taken_up_again() {
    let mut r = Router::new();
    r.run(10, 78_000, 20);
    r.engine.shaper.cakes = vec![cake(WAN, 5, 20_000), cake(IFB, 6, 80_000)];
    // the change for the old one is refused, and it looks again
    r.run(2, 195_000, 20);
    assert!(r.engine.stale());
    r.refresh();
    assert!(!r.engine.stale());
    assert_eq!(r.line().download.unwrap().shaped, 80_000);
    r.run(10, 78_000, 20);
    assert!(r.rates()[&IFB] > 90_000);
}

#[test]
fn a_speed_that_is_refused_is_tried_again_at_each_look() {
    let mut r = Router::new();
    r.engine.shaper.refuses = true;
    r.run(1, 195_000, 20);
    assert!(r.engine.stale(), "it looks again at once");
    let mut stale = 0;
    for _ in 0..10 {
        r.refresh();
        r.run(2, 195_000, 20);
        stale += u32::from(r.engine.stale());
    }
    // both ways, about every two seconds
    let tried = r.engine.shaper.refused;
    assert!((8..=24).contains(&tried), "{tried}");
    assert_eq!(stale, 0, "and is said once");
    r.engine.shaper.refuses = false;
    r.run(10, 195_000, 20);
    assert_eq!(r.rates()[&IFB], 200_000);
}

#[test]
fn a_speed_set_by_something_else_is_set_again() {
    let mut r = Router::new();
    r.run(60, 195_000, 20);
    assert_eq!(r.rates()[&IFB], 200_000);
    r.engine.shaper.cakes[1].rate = 80_000 * 125;
    r.refresh();
    r.run(1, 195_000, 20);
    assert_eq!(r.rates()[&IFB], 200_000);
}

#[test]
fn a_device_that_goes_away_comes_back() {
    let mut r = Router::new();
    r.run(5, 78_000, 20);
    std::fs::remove_dir_all(r.dir.path().join("sys/class/net")).unwrap();
    r.engine.shaper.cakes.clear();
    r.refresh();
    assert_eq!(r.line().state, State::Waiting);
    assert_eq!(r.line().download, None);
    assert!(!r.engine.awake());
    let asked = r.sent;
    r.run(2, 0, 20);
    assert_eq!(r.sent, asked);
    r.device("pppoe-wan", 17);
    r.device("ifb4pppoe-wan", 18);
    r.engine.shaper.cakes = vec![cake(17, 9, 20_000), cake(18, 10, 80_000)];
    r.refresh();
    assert_eq!(r.engine.devices().collect::<Vec<_>>(), [("pppoe-wan", 17)]);
    assert_eq!(r.line().download.unwrap().shaped, 80_000);
}

#[test]
fn a_replacement_with_the_same_handle_starts_at_its_own_speed() {
    for replace_ifb in [true, false] {
        let mut r = Router::new();
        r.run(10, 78_000, 20);
        assert!(r.line().download.unwrap().shaped > 90_000);
        // Handles are local to a device. A new ifb, or a change of kind on
        // this one, is a different queue even with the same handle.
        let mut new = cake(IFB, 2, 80_000);
        if replace_ifb {
            r.device("ifb4pppoe-wan", 18);
            new.ifindex = 18;
        } else {
            new.kind = Kind::CakeMq;
        }
        r.engine.shaper.cakes[1] = new;
        r.refresh();
        let _ = r.engine.step(r.now());
        assert_eq!(r.line().download.unwrap().shaped, 80_000);
        assert_eq!(r.line().state, State::NoReply);
    }
}

#[test]
fn a_queue_a_change_would_harm_is_not_touched() {
    for spoil in [
        |c: &mut Cake| c.size_table = true,
        |c: &mut Cake| c.autorate = true,
        |c: &mut Cake| c.rate = 0,
    ] {
        let mut r = Router::new();
        r.engine.shaper.cakes.iter_mut().for_each(spoil);
        r.refresh();
        assert_eq!(r.line().state, State::Unsupported);
        r.run(5, 78_000, 20);
        assert_eq!(r.sent, 0);
        r.engine.restore();
        assert_eq!(r.engine.shaper.set, []);
    }
}

#[test]
fn restore_never_changes_a_replacement_or_a_queue_that_has_become_unsafe() {
    for change in [
        |c: &mut Cake| c.handle += 1,
        |c: &mut Cake| c.size_table = true,
        |c: &mut Cake| c.autorate = true,
        |c: &mut Cake| c.rate = 0,
        |c: &mut Cake| c.kind = Kind::CakeMq,
    ] {
        let mut r = Router::new();
        r.run(10, 78_000, 20);
        r.engine.shaper.cakes.iter_mut().for_each(change);
        r.engine.shaper.set.clear();
        r.engine.restore();
        assert_eq!(r.engine.shaper.set, []);
    }
}

#[test]
fn a_queue_that_turns_up_harmful_is_said_to_be() {
    let mut r = Router::new();
    // sqm restarting: no queue for a moment, then one a change would harm
    let mut cakes = std::mem::take(&mut r.engine.shaper.cakes);
    r.refresh();
    assert_eq!(r.line().state, State::Waiting);
    for c in &mut cakes {
        c.size_table = true;
    }
    r.engine.shaper.cakes = cakes;
    r.refresh();
    assert_eq!(r.line().state, State::Unsupported);
}

#[test]
fn unreadable_settings_change_nothing() {
    let mut r = Router::new();
    let logged = Logged::by(env!("CARGO_CRATE_NAME"));
    for _ in 0..2 {
        r.sqm("config queue 'x\n");
        r.refresh();
        r.refresh();
        assert_eq!(r.engine.status(Duration::ZERO).lines.len(), 1);
        // once, and again only when they could be read since
        let lines = logged.lines();
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].starts_with("sqm's settings: "), "{lines:?}");
        r.sqm(SQM);
        r.refresh();
        assert_eq!(logged.lines(), [""; 0]);
    }
}

#[test]
fn unreadable_connections_send_the_probes_no_other_way() {
    let session = "config interface 'wan'\n\toption proto 'pppoe'\n\toption device 'eth1'\n";
    let devices = [("eth1", 10), ("ifb4eth1", 11), ("pppoe-wan", 13)];
    let mut r = on_the_port(session, &devices);
    r.write("etc/config/network", &format!("{session}config 'half\n"));
    r.refresh();
    assert_eq!(r.engine.devices().collect::<Vec<_>>(), [("pppoe-wan", 13)]);
}

/// The queue on the port `eth1`, with these interfaces and devices.
fn on_the_port(network: &str, devices: &[(&str, u32)]) -> Router {
    let mut r = Router::new();
    r.sqm(&SQM.replace("pppoe-wan", "eth1"));
    r.write("etc/config/network", network);
    for (name, index) in devices {
        r.device(name, *index);
    }
    r.engine.shaper.cakes = vec![cake(10, 1, 20_000), cake(11, 2, 80_000)];
    r.refresh();
    r
}

#[test]
fn queues_on_a_port_and_its_session_hear_only_their_own_replies() {
    let mut r = Router::new();
    r.write(
        "etc/config/network",
        "config interface wan\noption proto pppoe\noption device eth1\n",
    );
    r.device("eth1", 10);
    r.engine.shaper.cakes.push(cake(10, 1, 20_000));
    let port = SQM.replace("'line'", "'port'").replace("pppoe-wan", "eth1");
    r.sqm(&format!("{SQM}{port}"));
    r.refresh();
    // The socket is shared. Answer the second queue's requests alone.
    for _ in 0..2 {
        r.ms += 100;
        let now = r.now();
        let probes = r.engine.step(now);
        assert_eq!(probes.len(), 2);
        assert!(probes.iter().all(|p| p.device == "pppoe-wan"));
        let p = &probes[1];
        let id = u16::from_be_bytes([p.packet[4], p.packet[5]]);
        let seq = u16::from_be_bytes([p.packet[6], p.packet[7]]);
        let reply = packet(p.to, 14, id, seq, &[now.day_ms; 3]);
        r.engine.received(&p.device, &reply, now);
    }
    let lines = r.engine.status(r.now().mono).lines;
    assert_eq!(lines[0].state, State::NoReply);
    assert_eq!(lines[1].state, State::Measuring);
}

#[test]
fn a_queue_on_the_port_probes_through_the_connection_over_it() {
    let port = [("eth1", 10), ("ifb4eth1", 11)];
    let tagged = "config interface 'wan'\n\toption proto 'dhcp'\n\toption device 'eth1.35'\n";
    let session = "config interface 'wan'\n\toption proto 'pppoe'\n\toption device 'eth1.35'\n";
    let modem = "config interface 'modem'\n\toption proto 'static'\n\toption device 'eth1'\n";
    let own = "config interface 'wan'\n\toption proto 'dhcp'\n\toption device 'eth1'\n";
    let named = session.replace("'pppoe'\n", "'pppoe'\n\toption pppname 'dsl'\n");
    let off = format!("{tagged}\toption disabled '1'\n");
    let vlan = ("eth1.35", 12);
    for (network, more, want) in [
        (own, vec![vlan], ("eth1", 10)),
        (tagged, vec![vlan], vlan),
        (session, vec![vlan, ("pppoe-wan", 13)], ("pppoe-wan", 13)),
        (named.as_str(), vec![vlan, ("dsl", 14)], ("dsl", 14)),
        // the modem's page beside the session isn't the way out
        (
            &format!("{modem}{session}"),
            vec![vlan, ("pppoe-wan", 13)],
            ("pppoe-wan", 13),
        ),
        // its device isn't there yet, or it's off, or there's none
        (tagged, vec![], ("eth1", 10)),
        (off.as_str(), vec![vlan], ("eth1", 10)),
        ("", vec![vlan], ("eth1", 10)),
    ] {
        let r = on_the_port(network, &[port.as_slice(), &more].concat());
        assert_eq!(r.engine.devices().collect::<Vec<_>>(), [want], "{network}");
        assert_eq!(r.line().device, "eth1");
    }
    // the probe leaves by the VLAN
    let mut r = on_the_port(tagged, &[port.as_slice(), &[vlan]].concat());
    let probes = r.engine.step(r.now());
    assert_eq!(
        probes
            .iter()
            .map(|p| (p.device.as_str(), p.ifindex))
            .collect::<Vec<_>>(),
        [vlan]
    );
    // the connection made again on a new device: probes follow it
    r.device("eth1.35", 22);
    r.refresh();
    assert_eq!(r.engine.devices().collect::<Vec<_>>(), [("eth1.35", 22)]);
}

/// A queue of the loopback device's.
fn on_loopback() -> Router {
    let mut r = Router::new();
    r.sqm(
        &SQM.replace("pppoe-wan", "lo")
            .replace("10.0.0.", "127.0.0."),
    );
    r.device("lo", 1);
    r.device("ifb4lo", IFB);
    r.engine.shaper.cakes = vec![cake(1, 1, 20_000), cake(IFB, 2, 80_000)];
    r
}

/// Its daemon on that queue, until `seen` in its status.
async fn daemon(
    open: impl Fn(&str) -> io::Result<std::net::UdpSocket>,
    seen: State,
) -> (tempfile::TempDir, wire::Line) {
    let r = on_loopback();
    let shared = std::sync::Mutex::default();
    let line = || {
        milkflint_core::lock::<Status>(&shared)
            .lines
            .first()
            .cloned()
    };
    let stop = async {
        while line().is_none_or(|l| l.state != seen) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    let vary = crate::autorate::vary(r.engine, &clock, &shared, open, stop);
    tokio::time::timeout(Duration::from_secs(20), vary)
        .await
        .unwrap();
    (r.dir, line().unwrap())
}

#[tokio::test]
async fn a_socket_refused_at_every_look_is_logged_once() {
    let logged = Logged::by(env!("CARGO_CRATE_NAME"));
    let asked = std::cell::Cell::new(0);
    let no = |_: &str| {
        asked.set(asked.get() + 1);
        Err(io::ErrorKind::Unsupported.into())
    };
    let looks = async {
        while asked.get() < 2 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    let r = on_loopback();
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    let shared = std::sync::Mutex::default();
    let vary = crate::autorate::vary(r.engine, &clock, &shared, no, looks);
    tokio::time::timeout(Duration::from_secs(20), vary)
        .await
        .unwrap();
    let lines = logged.lines();
    let refused = |l: &&String| l.starts_with("lo: no socket to probe with: ");
    assert_eq!(lines.iter().filter(refused).count(), 1, "{lines:?}");
}

/// tokio's time, paused: as a clock.
#[derive(Debug)]
struct Paused(tokio::time::Instant);

impl Clock for Paused {
    fn unix_micros(&self) -> u64 {
        u64::try_from(self.0.elapsed().as_micros()).unwrap()
    }

    fn monotonic(&self) -> Duration {
        self.0.elapsed()
    }
}

/// A device's error is forgotten with the device: one made anew under its
/// name says its own, and those that come and go don't add up.
#[tokio::test(start_paused = true)]
async fn a_refused_socket_is_news_again_on_a_new_device() {
    let logged = Logged::by(env!("CARGO_CRATE_NAME"));
    let mut r = on_loopback();
    r.engine.shaper.cakes.push(cake(21, 1, 20_000));
    let (dir, engine) = (r.dir, r.engine);
    let write = |path: &str, text: &str| std::fs::write(dir.path().join(path), text).unwrap();
    let sqm = std::fs::read_to_string(dir.path().join("etc/config/sqm")).unwrap();
    let off = sqm.replace("option enabled '1'", "option enabled '0'");
    let steps = async {
        for (index, queue, lines, what) in [
            ("1", &sqm, 1, "refused"),
            ("1", &sqm, 0, "still refused"),
            ("1", &off, 0, "not tried"),
            ("1", &sqm, 1, "back"),
            ("21", &sqm, 1, "made anew between two looks"),
            ("21", &sqm, 0, "still refused"),
            ("1", &sqm, 1, "a number it had before"),
        ] {
            write("sys/class/net/lo/ifindex", index);
            write("etc/config/sqm", queue);
            tokio::time::sleep(5 * REFRESH).await;
            let mut said = logged.lines();
            said.retain(|l| l.starts_with("lo: no socket to probe with: "));
            assert_eq!(said.len(), lines, "{what}");
        }
    };
    let clock: Arc<dyn Clock> = Arc::new(Paused(tokio::time::Instant::now()));
    let no = |_: &str| Err(io::ErrorKind::Unsupported.into());
    crate::autorate::vary(engine, &clock, &std::sync::Mutex::default(), no, steps).await;
}

#[tokio::test]
async fn the_daemon_without_a_socket_holds_the_typical_speeds() {
    let asked = std::cell::RefCell::new(Vec::new());
    let no = |device: &str| {
        asked.borrow_mut().push(device.to_owned());
        Err(io::ErrorKind::Unsupported.into())
    };
    let (_dir, line) = daemon(no, State::NoReply).await;
    assert_eq!(line.download.unwrap().shaped, 80_000);
    assert_eq!(line.upload.unwrap().shaped, 20_000);
    // refused once: not asked again at each probe
    assert_eq!(asked.into_inner(), ["lo"]);
}

/// A socket whose device takes nothing any more: a connection nobody reads
/// from, sent all it can hold. (The Mac refuses each probe instead.)
#[tokio::test]
async fn a_line_that_takes_no_probe_doesnt_hold_up_the_daemon() {
    use std::io::Write as _;
    let unread = std::cell::RefCell::new(Vec::new());
    let full = |_: &str| {
        let far = std::net::TcpListener::bind("127.0.0.1:0")?;
        let mut near = std::net::TcpStream::connect(far.local_addr()?)?;
        near.set_nonblocking(true)?;
        while near.write(&[0; 16384]).is_ok() {}
        unread.borrow_mut().push(far);
        Ok(std::os::fd::OwnedFd::from(near).into())
    };
    let (_dir, line) = daemon(full, State::NoReply).await;
    assert_eq!(line.upload.unwrap().shaped, 20_000);
    assert_eq!(unread.into_inner().len(), 1);
}

/// The kernel answers what's sent to the loopback device: the socket, the
/// probes and their replies as on a line.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn the_daemon_measures_a_real_device() {
    // needs CAP_NET_RAW, which a plain user hasn't
    if milkflint_sys::icmp::open("lo").is_err() {
        return;
    }
    let (_dir, line) = daemon(milkflint_sys::icmp::open, State::Measuring).await;
    assert_eq!(line.device, "lo");
    assert!(line.delay_ms.is_some_and(|ms| ms < 100), "{line:?}");
}

#[tokio::test(start_paused = true)]
async fn a_socket_goes_on_after_an_error_and_ends_with_its_daemon() {
    let bind = |at: std::net::SocketAddr| std::net::UdpSocket::bind(at).unwrap();
    let far = bind(([127, 0, 0, 1], 0).into());
    let near = bind(([127, 0, 0, 1], 0).into());
    let (here, there) = (near.local_addr().unwrap(), far.local_addr().unwrap());
    near.connect(there).unwrap();
    near.set_nonblocking(true).unwrap();
    let (into, mut packets) = tokio::sync::mpsc::channel(4);
    let clock = Arc::new(SystemClock);
    let mut socket = crate::autorate::Socket::new(near, "wan", 1, clock, into).unwrap();
    // nobody there: the kernel gives the reader an error for it
    drop(far);
    assert!(socket.raw.send(b"probe").await.is_ok());
    let back = bind(there);
    assert!(back.send_to(b"answer", here).is_ok());
    let packet = packets.recv().await.unwrap();
    assert_eq!(
        (packet.device.as_str(), packet.bytes.as_slice()),
        ("wan", b"answer".as_slice())
    );
    drop(packets);
    assert!(back.send_to(b"late", here).is_ok());
    assert!((&mut socket.reader).await.is_ok(), "it ended by itself");
}

#[test]
fn a_router_without_varying_queues_has_nothing_to_run() {
    // nor has this machine, which has none of the router's settings
    assert_eq!(crate::autorate::wanted_main(), 1);
    let dir = tempfile::tempdir().unwrap();
    let root = Root::at(dir.path());
    assert_eq!(crate::autorate::wanted(&root), 1);
    let fixed = SQM.replace("option autorate '1'", "option autorate '0'");
    for (sqm, code) in [(SQM, 0), (&fixed, 1)] {
        crate::tests::write(&root, "/etc/config/sqm", sqm);
        assert_eq!(crate::autorate::wanted(&root), code, "{sqm}");
    }
}

#[test]
fn qdiscs_that_cannot_be_read_are_left_alone() {
    let mut r = Router::new();
    r.run(10, 78_000, 20);
    let varied = r.rates();
    assert_ne!(varied, rates(20_000, 80_000));
    r.engine.shaper.silent = true;
    let logged = Logged::by(env!("CARGO_CRATE_NAME"));
    r.refresh();
    r.refresh();
    assert_eq!(r.line().state, State::Measuring, "as it was");
    let lines = logged.lines();
    assert_eq!(lines.len(), 1, "once, not at each look: {lines:?}");
    assert!(lines[0].starts_with("the qdiscs: "), "{lines:?}");
    // nor put back, when they may be others by now
    r.engine.restore();
    assert_eq!(r.rates(), varied);
    // and without its settings there's no speed to put back
    r.engine.shaper.silent = false;
    r.sqm("config queue 'x\n");
    r.engine.restore();
    assert_eq!(r.rates(), varied);
}

#[test]
fn a_queue_made_anew_as_it_is_put_back_is_left_to_sqm() {
    struct Refuses(Qdiscs);
    impl Shaper for Refuses {
        fn cakes(&mut self) -> io::Result<Vec<Cake>> {
            self.0.cakes()
        }

        fn set_rate(&mut self, cake: &Cake, rate: u64) -> io::Result<()> {
            self.0.set.push((cake.ifindex, rate / 125));
            Err(io::ErrorKind::NotFound.into())
        }
    }
    let r = Router::new();
    let mut engine = Engine::new(Root::at(r.dir.path()), Refuses(r.engine.shaper));
    let now = Now {
        mono: Duration::ZERO,
        day_ms: 0,
    };
    engine.refresh(now);
    engine.restore();
    assert_eq!(engine.shaper.0.set, [(IFB, 80_000), (WAN, 20_000)]);
}

#[test]
fn a_device_has_one_queue_and_only_its_own_replies() {
    let mut r = Router::new();
    let second = SQM.replace("'line'", "'again'").replace("80000", "70000");
    r.sqm(&format!("{SQM}{second}"));
    r.refresh();
    let line = r.engine.status(Duration::ZERO).lines;
    assert_eq!(line.len(), 1);
    assert_eq!(line[0].download.as_ref().unwrap().typical, 80_000);
    // a socket that's on its way out
    let now = r.now();
    r.engine.received("eth9", &[], now);
    assert_eq!(r.line().state, State::NoReply);
}

#[test]
fn the_kernels_own_qdiscs() {
    let found = Netlink.cakes();
    assert_eq!(found.is_ok(), cfg!(target_os = "linux"));
    // there's no such device
    assert!(Netlink.set_rate(&cake(u32::MAX, 1, 100), 100).is_err());
}

#[tokio::test]
async fn the_daemon_with_no_queue_to_vary_stops_when_told() {
    let ended = crate::autorate::run(std::future::ready(()));
    tokio::time::timeout(Duration::from_secs(10), ended)
        .await
        .unwrap();
}

#[tokio::test]
async fn the_page_gets_what_the_daemon_saw_last() {
    let shared = Arc::new(std::sync::Mutex::new(
        Router::new().engine.status(Duration::ZERO),
    ));
    let objects = crate::autorate::objects_with(&shared);
    let served = milkflint_ubus::testing::Served::new(objects).await.unwrap();
    let reply = served
        .call("milkflint.autorate", "status", serde_json::json!({}))
        .await
        .unwrap();
    assert_eq!(reply["lines"][0]["device"], "pppoe-wan");
}
