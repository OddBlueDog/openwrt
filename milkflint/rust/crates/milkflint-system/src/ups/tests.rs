//! The monitor against a fixture tree: a UPS as sysfs shows it, whose
//! answers are files, and the programs a power cut runs.

use std::io;
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use std::time::Duration;

use milkflint_sys::hidraw::{Kind, Reports};
use milkflint_sys::{FakeClock, FakeRunner, Root};
use milkflint_ubus::testing::FakeUbusd;
use serde_json::{Value, json};

use super::service::{Env, Monitor, present};
use super::wire::{Link, Power, Raw, Source};
use super::*;
use crate::storage::service::HOLD;

const HID: &str = "/sys/class/hidraw/hidraw0";

/// A UPS in the shape APC's Back-UPS has: report 12 the battery (percent,
/// then seconds left), 22 its flags, 49 the mains' voltage, 80 its load.
const BACK_UPS: &[u8] = &[
    0x05, 0x84, 0x09, 0x04, 0xa1, 0x01, // UPS
    0x09, 0x24, 0xa1, 0x00, // Power Summary
    0x05, 0x85, 0x15, 0x00, 0x26, 0xff, 0x00, 0x85, 0x0c, //
    0x75, 0x08, 0x95, 0x01, 0x09, 0x66, 0xb1, 0x02, // Remaining Capacity
    0x75, 0x10, 0x09, 0x68, 0xb1, 0x02, // Run Time To Empty
    0x85, 0x16, 0x25, 0x01, 0x75, 0x01, 0x95, 0x09, // the flags, sent too
    0x09, 0x44, 0x09, 0x45, 0x09, 0xd0, 0x09, 0xd1, 0x09, 0x42, 0x09, 0x43, 0x09, 0x4b, 0x09, 0x46,
    0x09, 0x47, 0x81, 0x02, 0x95, 0x17, 0x81, 0x03, //
    0xc0, 0x05, 0x84, 0x09, 0x1a, 0xa1, 0x00, // Input
    0x85, 0x31, 0x75, 0x10, 0x95, 0x01, 0x55, 0x07, 0x67, 0x21, 0xd1, 0xf0, 0x00, //
    0x09, 0x30, 0xb1, 0x02, 0xc0, // Voltage
    0x85, 0x50, 0x75, 0x08, 0x55, 0x00, 0x65, 0x00, 0x09, 0x35, 0xb1, 0x02, // Percent Load
    0xc0,
];

/// Charging, AC present, battery present, fully charged.
const MAINS: [u8; 2] = [0b1000_1101, 0];
/// Discharging, battery present.
const BATTERY: [u8; 2] = [0b0000_1010, 0];

/// Answers from `/dev/<node>.d/<kind>-<report>`; what's in `sent` there
/// comes by itself, once.
#[derive(Debug)]
struct FilePort(PathBuf);

impl FilePort {
    fn open(root: &Root, node: &str) -> io::Result<Self> {
        let dir = root.path(format!("/dev/{node}.d"));
        std::fs::metadata(&dir).map(|_| Self(dir))
    }
}

impl Reports for FilePort {
    fn ask(&mut self, kind: Kind, id: u8, len: usize) -> io::Result<Vec<u8>> {
        let mut report = vec![id];
        report.extend(std::fs::read(self.0.join(format!("{kind:?}-{id}")))?);
        report.truncate(len + 1);
        Ok(report)
    }

    async fn sent(&mut self) -> io::Result<Vec<u8>> {
        let path = self.0.join("sent");
        loop {
            if let Ok(report) = std::fs::read(&path) {
                std::fs::remove_file(&path)?;
                return Ok(report);
            }
            if !self.0.exists() {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
}

struct Router {
    _dir: tempfile::TempDir,
    root: Root,
    clock: FakeClock,
    runner: FakeRunner,
    daemons: [Daemon; 2],
}

impl Router {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let router = Self {
            root: Root::at(dir.path()),
            _dir: dir,
            clock: FakeClock::new(1_700_000_000),
            runner: FakeRunner::new(),
            daemons: Daemon::on_router(),
        };
        for program in ["/etc/init.d/milkflint-storage", "/usr/sbin/nlbw"] {
            router.write(program, b"");
            std::fs::set_permissions(
                router.root.path(program),
                std::fs::Permissions::from_mode(0o755),
            )
            .unwrap();
        }
        router
    }

    fn write(&self, path: &str, bytes: &[u8]) {
        let p = self.root.path(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, bytes).unwrap();
    }

    fn plug_in(&self) {
        self.write(&format!("{HID}/device/report_descriptor"), BACK_UPS);
        self.write(
            &format!("{HID}/device/uevent"),
            b"HID_ID=0003:0000051D:00000002\nHID_NAME=APC Back-UPS ES 700G\nHID_UNIQ=5B0\n",
        );
        self.says(100, 1800, MAINS);
        self.write("/dev/hidraw0.d/Feature-49", &230u16.to_le_bytes());
        self.write("/dev/hidraw0.d/Feature-80", &[12]);
    }

    fn unplug(&self) {
        std::fs::remove_dir_all(self.root.path(HID)).unwrap();
        std::fs::remove_dir_all(self.root.path("/dev/hidraw0.d")).unwrap();
    }

    fn goes_silent(&self) {
        let dir = self.root.path("/dev/hidraw0.d");
        std::fs::remove_dir_all(&dir).unwrap();
        std::fs::create_dir(&dir).unwrap();
    }

    fn says(&self, charge: u8, runtime: u16, flags: [u8; 2]) {
        let [low, high] = runtime.to_le_bytes();
        self.write("/dev/hidraw0.d/Feature-12", &[charge, low, high]);
        self.write("/dev/hidraw0.d/Input-22", &flags);
    }

    fn monitor(&self) -> Monitor<FakeRunner, FilePort> {
        Monitor::new(Env {
            host: Host::new(self.root.clone(), self.runner.clone(), self.clock.clone()),
            open: FilePort::open,
            daemons: self.daemons,
        })
    }

    /// Runs the monitor while `story` changes the UPS and the clock.
    async fn run(&self, story: impl AsyncFnOnce(&Arc<Mutex<Shown>>)) {
        let monitor = self.monitor();
        let shared = monitor.shared();
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let running = tokio::spawn(monitor.run(async {
            drop(stopped.await);
        }));
        settle().await;
        story(&shared).await;
        drop(stop);
        running.await.unwrap();
    }

    /// `seconds` go by, on the clock and for what waits.
    async fn wait(&self, seconds: u64) {
        for _ in 0..seconds {
            self.clock.advance(Duration::from_secs(1));
            tokio::time::sleep(Duration::from_secs(1)).await;
            settle().await;
        }
    }

    /// The UPS sends its flags, as one does when they change.
    async fn sends(&self, flags: [u8; 2]) {
        self.write("/dev/hidraw0.d/Input-22", &flags);
        self.only_sends(flags).await;
    }

    /// The same from one that doesn't answer when it's asked for them.
    async fn only_sends(&self, flags: [u8; 2]) {
        self.write("/dev/hidraw0.d/sent", &[22, flags[0], flags[1]]);
        tokio::time::sleep(Duration::from_millis(200)).await;
        settle().await;
    }

    /// What was run so far, without the log lines.
    fn ran(&self) -> Vec<String> {
        self.runner
            .seen()
            .iter()
            .map(milkflint_sys::Cmd::display)
            .filter(|c| !c.contains("logger"))
            .collect()
    }
}

/// Lets the monitor get through its look, threads and all.
async fn settle() {
    for _ in 0..20 {
        tokio::task::yield_now().await;
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn now(shared: &Arc<Mutex<Shown>>) -> Status {
    shared.lock().unwrap().status.clone()
}

const NOTHING: [&str; 0] = [];
const FLUSH: [&str; 2] = ["/usr/sbin/nlbw -c commit", "/bin/sync"];
const UNMOUNT: &str = "/etc/init.d/milkflint-storage shutdown";
const MOUNT: &str = "/etc/init.d/milkflint-storage start";

#[tokio::test(start_paused = true)]
async fn on_the_mains() {
    let r = Router::new();
    assert!(!present(&r.root), "no UPS: no monitor");
    r.plug_in();
    assert!(present(&r.root));
    r.run(async |shared| {
        let s = now(shared);
        assert_eq!((s.link, s.power), (Link::Connected, Power::Mains));
        assert_eq!(
            (s.name.as_str(), s.serial.as_str()),
            ("APC Back-UPS ES 700G", "5B0")
        );
        assert_eq!(
            (s.charge, s.runtime, s.load),
            (Some(100), Some(1800), Some(12))
        );
        assert_eq!((s.input_volts, s.battery_volts), (Some(230.0), None));
        assert_eq!(s.charging, Some(true));
        let raw = shared.lock().unwrap().readings.readings.clone();
        assert!(raw.contains(&Raw {
            usage: "84.4 84.1a 84.30".into(),
            report: 0x31,
            value: 230,
        }));
        r.wait(60).await;
        assert_eq!(now(shared).since, 60);
    })
    .await;
    assert_eq!(r.ran(), NOTHING);
}

#[tokio::test(start_paused = true)]
async fn a_power_cut_until_the_battery_is_low_and_back() {
    let r = Router::new();
    r.plug_in();
    r.run(async |shared| {
        r.says(95, 1700, BATTERY);
        r.sends(BATTERY).await;
        assert_eq!(now(shared).power, Power::Battery, "shown at once");
        assert_eq!(r.ran(), NOTHING, "done only once it lasts");
        r.wait(6).await;
        assert_eq!(r.ran(), FLUSH);

        r.says(14, 200, BATTERY);
        r.wait(8).await;
        let s = now(shared);
        assert_eq!((s.power, s.drives_unmounted), (Power::Low, true));
        assert_eq!(r.ran()[2..], [UNMOUNT]);
        r.wait(30).await;
        assert_eq!(r.ran().len(), 3, "once");

        r.says(20, 300, MAINS);
        r.sends(MAINS).await;
        assert_eq!(now(shared).power, Power::Mains);
        assert!(now(shared).drives_unmounted, "until the mains stay");
        r.wait(14).await;
        assert_eq!(r.ran()[3..], [MOUNT]);
        assert!(!now(shared).drives_unmounted);
        assert!(!r.root.exists(HOLD));
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn what_the_settings_turn_off() {
    let r = Router::new();
    r.plug_in();
    r.write(
        "/etc/config/milkflint",
        b"config ups 'ups'\n\toption unmount '0'\n\toption flush '0'\n",
    );
    r.says(5, 60, BATTERY);
    r.run(async |shared| {
        r.wait(20).await;
        assert_eq!(now(shared).power, Power::Low, "still said");
        assert_eq!(r.ran(), NOTHING);
        assert!(!r.root.exists(HOLD));
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn settings_that_cant_be_read_are_as_they_were() {
    let r = Router::new();
    r.plug_in();
    let off = "config ups 'ups'\n\toption unmount '0'\n\toption flush '0'\n";
    r.write("/etc/config/milkflint", off.as_bytes());
    r.run(async |shared| {
        r.wait(11).await;
        // a quote left open while editing it by hand
        let broken = format!("{off}config 'open\n");
        r.write("/etc/config/milkflint", broken.as_bytes());
        r.says(5, 60, BATTERY);
        r.sends(BATTERY).await;
        r.wait(20).await;
        assert_eq!(now(shared).power, Power::Low, "still said");
        assert_eq!(r.ran(), NOTHING);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn unplugged_and_back() {
    let r = Router::new();
    r.plug_in();
    r.run(async |shared| {
        r.unplug();
        r.wait(11).await;
        let s = now(shared);
        assert_eq!((s.link, s.charge), (Link::Lost, None));
        assert_eq!(s.name, "APC Back-UPS ES 700G", "which one is missing");
        r.plug_in();
        r.wait(11).await;
        assert_eq!(now(shared).link, Link::Connected);
    })
    .await;
    assert_eq!(r.ran(), NOTHING);
}

/// It's still on the port, but gives nothing when asked: its firmware hangs.
#[tokio::test(start_paused = true)]
async fn a_ups_that_stops_answering_is_lost_until_it_does() {
    let r = Router::new();
    r.plug_in();
    r.run(async |shared| {
        r.goes_silent();
        r.wait(9).await;
        assert_eq!(now(shared).link, Link::Connected, "one look says little");
        r.wait(12).await;
        let s = now(shared);
        assert_eq!((s.link, s.charge, s.input_volts), (Link::Lost, None, None));
        assert_eq!(s.name, "APC Back-UPS ES 700G", "which one it is");
        assert_eq!(shared.lock().unwrap().readings.readings, []);
        // what it sends by itself is a sign of life
        r.only_sends(BATTERY).await;
        let alive = now(shared);
        assert_eq!((alive.link, alive.power), (Link::Connected, Power::Battery));
        r.only_sends(MAINS).await;
        r.wait(20).await;
        assert_eq!(now(shared).link, Link::Lost);
        r.plug_in();
        r.wait(11).await;
        let back = now(shared);
        assert_eq!((back.link, back.charge), (Link::Connected, Some(100)));
    })
    .await;
    assert_eq!(r.ran(), NOTHING);
}

/// It sends its flags when they change, and answers no question.
#[tokio::test(start_paused = true)]
async fn a_ups_that_only_sends_is_there_while_it_does() {
    let r = Router::new();
    r.plug_in();
    r.goes_silent();
    r.run(async |shared| {
        r.wait(11).await;
        assert_eq!(now(shared).link, Link::Lost, "nothing so far");
        assert_eq!(now(shared).name, "APC Back-UPS ES 700G", "which one it is");
        r.only_sends(MAINS).await;
        r.wait(60).await;
        let mains = now(shared);
        assert_eq!((mains.link, mains.charging), (Link::Connected, Some(true)));
        r.only_sends(BATTERY).await;
        r.wait(30).await;
        assert_eq!(now(shared).link, Link::Connected);
        assert_eq!(r.ran(), FLUSH);
        r.wait(40).await;
        let gone = now(shared);
        assert_eq!((gone.link, gone.charging), (Link::Lost, None));
        assert_eq!(gone.power, Power::Battery, "nothing says that it isn't");
    })
    .await;
}

/// All it can be asked for is what it also sends: its flags.
#[tokio::test(start_paused = true)]
async fn a_ups_whose_readings_are_all_sent_is_lost_too() {
    let r = Router::new();
    r.plug_in();
    let table = [&BACK_UPS[..14], &BACK_UPS[33..66], &[0xc0]].concat();
    r.write(&format!("{HID}/device/report_descriptor"), &table);
    r.run(async |shared| {
        r.wait(41).await;
        assert_eq!(now(shared).link, Link::Connected, "it answers");
        r.goes_silent();
        r.wait(21).await;
        assert_eq!(now(shared).link, Link::Lost);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_silent_ups_doesnt_say_the_mains_are_back_for_good() {
    let r = Router::new();
    r.plug_in();
    r.says(5, 60, BATTERY);
    r.run(async |shared| {
        r.wait(10).await;
        r.says(5, 60, MAINS);
        r.sends(MAINS).await;
        r.goes_silent();
        r.wait(60).await;
        assert!(now(shared).drives_unmounted, "they often go again");
        r.plug_in();
        r.wait(4).await;
        assert!(!now(shared).drives_unmounted);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_battery_that_was_low_when_the_ups_fell_silent() {
    let r = Router::new();
    r.plug_in();
    r.says(5, 60, BATTERY);
    r.run(async |shared| {
        r.goes_silent();
        r.wait(30).await;
        let s = now(shared);
        assert_eq!((s.link, s.power), (Link::Lost, Power::Low));
        assert!(s.drives_unmounted, "nothing says that it isn't");
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_ups_lost_on_battery_doesnt_end_the_power_cut() {
    let r = Router::new();
    r.plug_in();
    r.says(5, 60, BATTERY);
    r.run(async |shared| {
        r.wait(10).await;
        assert!(now(shared).drives_unmounted);
        r.unplug();
        r.wait(60).await;
        let s = now(shared);
        assert_eq!((s.link, s.power), (Link::Lost, Power::Low));
        assert!(s.drives_unmounted, "nobody knows if the mains are back");
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn turning_unmounting_off_gives_the_drives_back() {
    let r = Router::new();
    r.plug_in();
    r.says(5, 60, BATTERY);
    r.run(async |shared| {
        r.wait(10).await;
        r.unplug();
        r.write(
            "/etc/config/milkflint",
            b"config ups 'ups'\n\toption unmount '0'\n",
        );
        r.wait(60).await;
        assert!(!now(shared).drives_unmounted);
    })
    .await;
    assert_eq!(r.ran(), [FLUSH[0], FLUSH[1], UNMOUNT, MOUNT]);
}

#[tokio::test(start_paused = true)]
async fn a_ups_that_doesnt_say_how_the_mains_are_doesnt_end_the_power_cut() {
    let r = Router::new();
    r.plug_in();
    r.write(HOLD, b"");
    let flags = r.root.path("/dev/hidraw0.d/Input-22");
    std::fs::remove_file(&flags).unwrap();
    r.run(async |shared| {
        r.wait(60).await;
        assert!(now(shared).drives_unmounted);
        // until it says so by itself
        r.sends(MAINS).await;
        r.wait(20).await;
        assert!(!now(shared).drives_unmounted);
    })
    .await;
    assert_eq!(r.ran(), [MOUNT]);
}

#[tokio::test(start_paused = true)]
async fn a_monitor_started_again_mounts_the_drives() {
    let r = Router::new();
    r.plug_in();
    r.write(HOLD, b"");
    r.run(async |_| r.wait(21).await).await;
    assert_eq!(r.ran(), [MOUNT]);
}

#[tokio::test(start_paused = true)]
async fn a_router_without_drives_or_traffic_counts() {
    let r = Router::new();
    r.plug_in();
    for program in ["/etc/init.d/milkflint-storage", "/usr/sbin/nlbw"] {
        std::fs::remove_file(r.root.path(program)).unwrap();
    }
    r.says(5, 60, BATTERY);
    r.run(async |_| r.wait(20).await).await;
    assert_eq!(r.ran(), ["/bin/sync"]);
}

#[tokio::test(start_paused = true)]
async fn a_ups_with_a_protocol_of_its_own() {
    let r = Router::new();
    r.write(&format!("{HID}/device/report_descriptor"), &[]);
    r.write(
        &format!("{HID}/device/uevent"),
        b"HID_ID=0003:00000665:00005161\nHID_NAME=INNO TECH USB to Serial\n",
    );
    assert!(present(&r.root), "it's there to say so");
    r.run(async |shared| assert_eq!(now(shared).link, Link::Unsupported))
        .await;
}

#[tokio::test(start_paused = true)]
async fn another_ups_that_says_nothing_ends_the_first_ones_power_cut() {
    let r = Router::new();
    r.plug_in();
    r.says(80, 1200, BATTERY);
    r.run(async |shared| {
        r.unplug();
        r.wait(11).await;
        assert_eq!(
            (now(shared).link, now(shared).power),
            (Link::Lost, Power::Battery)
        );
        r.plug_in();
        r.write(&format!("{HID}/device/report_descriptor"), &[]);
        r.write(
            &format!("{HID}/device/uevent"),
            b"HID_ID=0003:00000665:00005161\nHID_NAME=INNO TECH USB to Serial\n",
        );
        r.wait(11).await;
        assert_eq!(
            (now(shared).link, now(shared).power),
            (Link::Unsupported, Power::Mains)
        );
    })
    .await;
}

/// What's shown on a router with NUT, whose UPS has this status.
async fn through_nut(mut r: Router, status: &str) -> Status {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = listener.local_addr().unwrap();
    let answers = [
        "BEGIN LIST UPS\nUPS ups \"\"\nEND LIST UPS\n".to_owned(),
        format!(
            "BEGIN LIST VAR ups\nVAR ups ups.model \"PowerMust\"\nVAR ups battery.charge \"77\"\n\
             VAR ups ups.status \"{status}\"\nEND LIST VAR ups\n"
        ),
    ];
    drop(tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        for answer in answers {
            let mut question = [0; 64];
            let _: usize = stream.read(&mut question).await.unwrap();
            stream.write_all(answer.as_bytes()).await.unwrap();
        }
    }));
    r.daemons = [Daemon::apcupsd(at), Daemon::nut(at)];
    r.write("/etc/init.d/nut-server", b"");
    assert!(present(&r.root));
    let monitor = r.monitor();
    let shared = monitor.shared();
    let stop = tokio::time::sleep(Duration::from_millis(300));
    monitor.run(stop).await;
    now(&shared)
}

#[tokio::test]
async fn one_that_nut_has() {
    let s = through_nut(Router::new(), "OL").await;
    assert_eq!((s.source, s.link), (Source::Nut, Link::Connected));
    assert_eq!((s.name.as_str(), s.charge), ("PowerMust", Some(77)));
    // NUT is there, its UPS isn't
    let off = through_nut(Router::new(), "OFF").await;
    assert_eq!((off.source, off.link), (Source::Nut, Link::Lost));
    assert_eq!((off.name.as_str(), off.charge), ("PowerMust", None));
    // one on the port that never said anything tells less than NUT does
    let r = Router::new();
    r.plug_in();
    r.goes_silent();
    let instead = through_nut(r, "OL").await;
    assert_eq!((instead.source, instead.charge), (Source::Nut, Some(77)));
}

#[tokio::test(start_paused = true)]
async fn drives_that_cant_be_held_unmounted_stay_mounted() {
    let r = Router::new();
    r.plug_in();
    // a file where the folder of the note goes
    r.write("/var/run/milkflint", b"");
    r.says(5, 60, BATTERY);
    r.run(async |shared| {
        r.wait(20).await;
        assert!(!now(shared).drives_unmounted);
    })
    .await;
    assert_eq!(r.ran(), FLUSH);
    let seen = r.runner.seen();
    let said: Vec<String> = seen.iter().map(milkflint_sys::Cmd::display).collect();
    assert!(
        said.iter().any(|c| c.contains("can't keep the drives")),
        "{said:?}"
    );
}

#[tokio::test(start_paused = true)]
async fn a_program_that_fails_keeps_nothing_else_from_being_done() {
    let mut r = Router::new();
    r.runner = FakeRunner::new()
        .answer(FLUSH[0], milkflint_sys::Output::failed(1, "no database\n"))
        .answer(UNMOUNT, milkflint_sys::Output::failed(1, "busy\n"));
    r.plug_in();
    r.says(5, 60, BATTERY);
    r.run(async |_| r.wait(20).await).await;
    assert_eq!(r.ran(), [FLUSH[0], FLUSH[1], UNMOUNT]);
}

#[tokio::test(start_paused = true)]
async fn one_that_cant_be_opened_among_other_devices() {
    let r = Router::new();
    // a keyboard first; the UPS's node isn't there yet
    r.write(
        "/sys/class/hidraw/hidraw1/device/report_descriptor",
        &[0x05, 0x01, 0x09, 0x06, 0xa1, 0x01, 0xc0],
    );
    r.plug_in();
    std::fs::remove_dir_all(r.root.path("/dev/hidraw0.d")).unwrap();
    r.run(async |shared| {
        assert_eq!(now(shared).link, Link::Lost);
        r.plug_in();
        r.wait(11).await;
        assert_eq!(now(shared).link, Link::Connected);
    })
    .await;
}

/// Where the router's own files are: a tool that only looks, and in the
/// container the monitor itself, which finds no UPS there.
#[tokio::test]
async fn on_the_real_system() {
    assert_eq!(present_main(), u8::from(!present(&Root::system())));
    if crate::testing::may_touch_the_system() {
        run(async {}).await;
    }
    assert_eq!(objects().len(), 1);
}

#[tokio::test]
async fn over_ubus() {
    let ubusd = FakeUbusd::start().unwrap();
    let shared = Arc::new(Mutex::new(Shown {
        status: Status {
            link: Link::Connected,
            charge: Some(80),
            battery_volts: Some(27.3),
            ..Status::default()
        },
        readings: Readings {
            readings: vec![Raw {
                usage: "84.4 85.66".into(),
                report: 12,
                value: 80,
            }],
        },
    }));
    let server = Bus::start_at(ubusd.path(), objects_with(&shared));
    server.connected(Duration::from_secs(5)).await.unwrap();
    let client = Bus::start_at(ubusd.path(), Vec::new());
    let s: Value = client
        .call("milkflint.ups", "status", &json!({}))
        .await
        .unwrap();
    assert_eq!(s["source"], "usb");
    assert_eq!(s["link"], "connected");
    assert_eq!(s["power"], "mains");
    assert_eq!(s["charge"], 80);
    assert_eq!(s["battery_volts"], 27.3);
    assert_eq!(s["runtime"], Value::Null);
    let r: Value = client
        .call("milkflint.ups", "readings", &json!({}))
        .await
        .unwrap();
    assert_eq!(
        r,
        json!({ "readings": [{ "usage": "84.4 85.66", "report": 12, "value": 80 }] })
    );
}
