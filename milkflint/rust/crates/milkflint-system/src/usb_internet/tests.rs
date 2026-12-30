//! The feature against a fixture tree (what sysfs and UCI show) and a pretend
//! modem that answers as `uqmi` and `umbim` do, with a SIM that counts its
//! tries. The answers' shapes are those their sources write: uqmi 2025.07.30
//! (commands-dms.c, commands-uim.c, commands-nas.c) and umbim 2025.10.04
//! (cli.c), as OpenWrt 25.12 builds them.

use std::io;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use milkflint_core::SecretString;
use milkflint_sys::{Cmd, FakeRunner, Host, Lines, Output, RawLines, Root, Runner, SystemClock};
use milkflint_ubus::{Status, testing::Served};
use serde_json::json;

use super::guard::{Guard, PIN_FILE};
use super::model::{self, Generation, Hold, Reading, Saved, Sim, Step, Verdict};
use super::service::Service;
use super::usb::{self, Kind};
use super::wire::{self, Pin, SimState};
use super::{netifd, umbim, uqmi};
use crate::testing::{NoWrites, may_touch_the_system};

const DMS_LOCKED: &str = r#"{"pin1_status":"not_verified","pin1_verify_tries":3,"pin1_unblock_tries":10,"pin2_status":"not_verified","pin2_verify_tries":3,"pin2_unblock_tries":10}"#;
const UIM_READY: &str = r#"{"card_slot":1,"card_application_state":"ready","pin1_status":"disabled","pin1_verify_tries":3,"pin1_unlock_tries":10}"#;
const SERVING: &str = r#"{"registration":"registered","radio_interface":["lte"],"plmn_mcc":234,"plmn_mnc":30,"plmn_description":"EE","roaming":false}"#;
const SIGNAL_LTE: &str = r#"{"type":"lte","rssi":-61,"rsrq":-9,"rsrp":-92,"snr":12.4}"#;
const SIGNAL_ENDC: &str = r#"[{"type":"lte","rssi":-61,"rsrq":-9,"rsrp":-92,"snr":12.4},{"type":"5gnr","rsrp":-101,"snr":7.5}]"#;
const CA_INFO: &str = r#"{"primary":{"cell_id":211,"channel":1300,"band":3,"frequency":1800,"duplex":"FDD","bandwidth":20}}"#;
const REGISTRATION: &str = "  nwerror: 0000 - unknown\n  registerstate: 0003 - home\n  registermode: 0001 - automatic\n  availabledataclasses: 0020 - lte\n  currentcellularclass: 0001 - gsm\n  provider_id: 23415\n  provider_name: Vodafone\n  roamingtext: (null)\n";

#[derive(Debug)]
#[allow(clippy::struct_excessive_bools, reason = "a pretend router's switches")]
struct Sims {
    pin: &'static str,
    /// Tries left; the SIM is PUK-locked at 0.
    tries: u8,
    unlocked: bool,
    /// The modem answers, but doesn't take the PIN command (a timeout).
    deaf: bool,
    /// How many times it doesn't say how its SIM is, once it has the PIN.
    dazed: u8,
    /// How long it takes over each question.
    slow: Duration,
    up: bool,
    pending: bool,
    /// The protocol netifd is running the interface with.
    proto: &'static str,
    /// The next transaction of netifd's MBIM session.
    tid: &'static str,
    /// What it says of its signal.
    signal: &'static str,
    /// umbim's whole answers, in place of the SIM's.
    umbim: Option<(&'static str, &'static str)>,
    /// The storage is full from the moment the SIM has its PIN.
    fills: Option<Root>,
    full: Option<NoWrites>,
    /// Every command run, as `display` has it.
    seen: Vec<String>,
}

#[derive(Debug, Clone)]
struct Fake(Arc<Mutex<Sims>>);

impl Fake {
    fn new() -> Self {
        Self(Arc::new(Mutex::new(Sims {
            pin: "1234",
            tries: 3,
            unlocked: false,
            deaf: false,
            dazed: 0,
            slow: Duration::ZERO,
            up: false,
            pending: false,
            proto: "qmi",
            tid: "7",
            signal: SIGNAL_LTE,
            umbim: None,
            fills: None,
            full: None,
            seen: Vec::new(),
        })))
    }

    fn set(&self, change: impl FnOnce(&mut Sims)) {
        change(&mut self.0.lock().unwrap());
    }

    fn seen(&self) -> Vec<String> {
        self.0.lock().unwrap().seen.clone()
    }

    /// The PINs that reached the SIM.
    fn sends(&self) -> Vec<String> {
        self.seen()
            .iter()
            .filter(|c| c.contains("verify-pin1") || c.contains(" unlock "))
            .cloned()
            .collect()
    }

    /// Power gone and back: the SIM asks again, its tries as they were.
    fn replug(&self) {
        self.set(|s| {
            s.unlocked = false;
            s.up = false;
        });
    }

    fn verify(s: &mut Sims, given: &str) {
        s.full = s.fills.as_ref().map(|root| NoWrites::to(root, PIN_FILE));
        if s.deaf || s.tries == 0 {
            return;
        }
        if given == s.pin {
            s.unlocked = true;
            s.tries = 3;
        } else {
            s.tries -= 1;
        }
    }

    #[allow(clippy::significant_drop_tightening, reason = "one answer at a time")]
    fn answer(&self, line: &str) -> Output {
        let mut s = self.0.lock().unwrap();
        s.seen.push(line.to_owned());
        let last = line.rsplit(' ').next().unwrap_or_default().to_owned();
        if line.contains("verify-pin1") || line.contains(" unlock ") {
            Self::verify(&mut s, &last);
            return Output::ok("");
        }
        if let Some((pinstate, subscriber)) = s.umbim.filter(|_| line.starts_with("/sbin/umbim")) {
            return if line.ends_with("pinstate") {
                Output::failed(1, pinstate)
            } else {
                Output::ok(subscriber)
            };
        }
        if line.starts_with("/sbin/umbim") {
            let text = if line.ends_with("pinstate") {
                let state = if s.unlocked {
                    "Pin Unlocked\n".to_owned()
                } else if s.tries == 0 {
                    "required pin: 11 - puk1\nremaining attempts: 10\n".to_owned()
                } else {
                    format!("required pin: 2 - pin1\nremaining attempts: {}\n", s.tries)
                };
                return Output::failed(i32::from(!s.unlocked), state);
            } else if line.ends_with("registration") {
                REGISTRATION
            } else {
                "  readystate: 0001 - initialized\n"
            };
            return Output::ok(text);
        }
        if s.unlocked && s.dazed > 0 && line.contains("sim-state") {
            s.dazed -= 1;
        }
        let json = match last.as_str() {
            "--get-pin-status" if s.unlocked && s.dazed > 0 => String::new(),
            "--get-pin-status" => {
                let status = if s.unlocked {
                    "verified"
                } else if s.tries == 0 {
                    "blocked"
                } else {
                    "not_verified"
                };
                format!(
                    r#"{{"pin1_status":"{status}","pin1_verify_tries":{}}}"#,
                    s.tries
                )
            }
            "--get-serving-system" => SERVING.to_owned(),
            "--get-signal-info" => s.signal.to_owned(),
            "--get-lte-cphy-ca-info" => CA_INFO.to_owned(),
            "status" => format!(
                r#"{{"up":{},"pending":{},"proto":"{}"}}"#,
                s.up, s.pending, s.proto
            ),
            _ if line.ends_with("network.wan_usb.tid") => s.tid.to_owned(),
            _ => String::new(),
        };
        Output::ok(json)
    }
}

impl Runner for Fake {
    async fn run(&self, cmd: Cmd) -> io::Result<Output> {
        let line = cmd.display();
        if line.starts_with("/sbin/u") {
            let slow = self.0.lock().unwrap().slow;
            tokio::time::sleep(slow).await;
        }
        Ok(self.answer(&line))
    }

    fn lines(&self, _: Cmd) -> io::Result<Lines> {
        Err(io::ErrorKind::Unsupported.into())
    }

    fn raw_lines(&self, _: Cmd) -> io::Result<RawLines> {
        Err(io::ErrorKind::Unsupported.into())
    }

    fn start(&self, _: Cmd) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

struct Router {
    dir: tempfile::TempDir,
    fake: Fake,
}

impl Router {
    fn new(driver: &str, interface: &str) -> Self {
        let router = Self {
            dir: tempfile::tempdir().unwrap(),
            fake: Fake::new(),
        };
        router.write("/etc/config/network", interface);
        router.write("/var/lock/.keep", "");
        router.modem(driver);
        router
    }

    fn qmi() -> Self {
        Self::new(
            "qmi_wwan",
            "config interface 'wan'\n\toption proto 'qmi'\n\toption device '/dev/cdc-wdm0'\n",
        )
    }

    fn mbim() -> Self {
        let router = Self::new(
            "cdc_mbim",
            "config interface 'wan_usb'\n\toption proto 'mbim'\n\toption device '/dev/cdc-wdm0'\n",
        );
        router.fake.set(|s| s.proto = "mbim");
        router
    }

    fn root(&self) -> Root {
        Root::at(self.dir.path())
    }

    fn write(&self, path: &str, text: &str) {
        let path = self.root().path(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    /// A device of a class (`/sys/class/net/usb0`) as sysfs has it: a link
    /// to a folder under `on`, which `driver` took and which its `device`
    /// is a link back to.
    fn class_device(&self, class: &str, on: &str, driver: &str) {
        let link = |to: String, at: String| {
            let at = self.root().path(at);
            drop(std::fs::remove_file(&at));
            std::fs::create_dir_all(at.parent().unwrap()).unwrap();
            symlink(to, at).unwrap();
        };
        let node = class.strip_prefix("/sys/class/").unwrap();
        self.write(&format!("/sys/{on}/{node}/uevent"), "");
        let (up, name) = ("../".repeat(on.split('/').count()), on.rsplit('/').next());
        link(
            format!("../../../{}", name.unwrap()),
            format!("/sys/{on}/{node}/device"),
        );
        link(
            format!("{up}bus/usb/drivers/{driver}"),
            format!("/sys/{on}/driver"),
        );
        link(format!("../../{on}/{node}"), class.to_owned());
    }

    /// One on the USB port: `on` is an interface of the USB device, whose
    /// name for itself is a folder further up.
    fn device(&self, class: &str, driver: &str, product: &str) {
        // a modem and a phone at once: on a hub
        let port = if class.contains("/usbmisc/") {
            "1-1.1"
        } else {
            "1-1.2"
        };
        let usb = format!("devices/platform/soc/11200000.usb/usb1/1-1/{port}");
        self.write(&format!("/sys/{usb}/product"), product);
        self.class_device(class, &format!("{usb}/{port}:1.0"), driver);
    }

    fn modem(&self, driver: &str) {
        self.device("/sys/class/usbmisc/cdc-wdm0", driver, "RM520N-GL\n");
    }

    fn host<R: Runner>(&self, programs: R) -> Host<R> {
        Host::new(self.root(), programs, SystemClock)
    }

    fn service(&self) -> Arc<Service<Fake>> {
        Arc::new(Service(self.host(self.fake.clone())))
    }

    fn saved(&self) -> Option<Saved> {
        Guard::new(self.root()).saved()
    }

    async fn enter(&self, pin: &str) -> wire::Modem {
        let pin = SecretString::new(pin.into());
        let status = self.service().connect(Some(pin), false).await;
        status.unwrap().modem.unwrap()
    }

    /// A plug event, or a boot: a new process each time.
    async fn attach(&self) {
        self.service().attach().await.unwrap();
    }

    async fn modem_status(&self) -> wire::Modem {
        self.service().status().await.modem.unwrap()
    }
}

#[tokio::test]
async fn a_wrong_pin_is_sent_once_for_good() {
    let r = Router::qmi();
    let m = r.enter("9999").await;
    assert_eq!(
        (m.sim, m.pin, m.tries),
        (SimState::Pin, Pin::Refused, Some(2))
    );
    assert_eq!(r.fake.sends().len(), 1);
    // netifd's retries end in nothing of ours; replugs and restarts do
    for _ in 0..5 {
        r.fake.replug();
        r.attach().await;
    }
    // typed again, it's still the one that was refused
    let _: wire::Modem = r.enter("9999").await;
    let _: wire::Status = r.service().connect(None, true).await.unwrap();
    assert_eq!(r.fake.sends().len(), 1);
    assert_eq!(r.saved().unwrap().verdict, Verdict::Refused);
    // a new one is tried
    let m = r.enter("1234").await;
    assert_eq!((m.sim, m.pin), (SimState::Ready, Pin::Saved));
    assert_eq!(r.fake.sends().len(), 2);
}

#[tokio::test]
async fn an_accepted_pin_is_sent_again_after_a_restart_until_the_sim_refuses_it() {
    let r = Router::qmi();
    let _: wire::Modem = r.enter("1234").await;
    assert_eq!(r.saved().unwrap().verdict, Verdict::Accepted);
    r.fake.replug();
    r.attach().await;
    assert_eq!(r.fake.sends().len(), 2);
    assert_eq!(r.modem_status().await.sim, SimState::Ready);
    // another SIM, or its PIN changed on a phone
    r.fake.set(|s| s.pin = "4321");
    r.fake.replug();
    r.attach().await;
    r.fake.replug();
    r.attach().await;
    assert_eq!(r.fake.sends().len(), 3);
    assert_eq!(r.saved().unwrap().verdict, Verdict::Refused);
}

#[tokio::test]
async fn the_last_try_waits_for_the_users_word_each_time() {
    let r = Router::qmi();
    r.fake.set(|s| s.tries = 1);
    let m = r.enter("9999").await;
    assert_eq!((m.pin, m.tries), (Pin::LastTry, Some(1)));
    r.attach().await;
    assert!(r.fake.sends().is_empty());
    let _: wire::Status = r.service().connect(None, true).await.unwrap();
    assert_eq!(r.fake.sends().len(), 1);
    // spent: PUK, and nothing more goes however it's asked
    let m = r.modem_status().await;
    assert_eq!((m.sim, m.pin), (SimState::Puk, Pin::Refused));
    let _: wire::Modem = r.enter("1234").await;
    let _: wire::Status = r.service().connect(None, true).await.unwrap();
    assert_eq!(r.fake.sends().len(), 1);
}

#[tokio::test]
async fn a_send_without_an_answer_is_not_repeated_by_itself() {
    let r = Router::qmi();
    r.fake.set(|s| s.deaf = true);
    let m = r.enter("1234").await;
    assert_eq!(m.pin, Pin::Refused);
    assert_eq!(r.saved().unwrap().verdict, Verdict::Sent);
    r.fake.set(|s| s.deaf = false);
    r.attach().await;
    assert_eq!(r.fake.sends().len(), 1);
    // the SIM counted nothing, so the user may give the same one again
    assert_eq!(r.enter("1234").await.sim, SimState::Ready);
}

#[tokio::test(start_paused = true)]
async fn a_modem_busy_after_taking_the_pin_is_asked_again() {
    let r = Router::qmi();
    r.fake.set(|s| s.dazed = 3);
    let m = r.enter("1234").await;
    assert_eq!((m.sim, m.pin), (SimState::Ready, Pin::Saved));
    // busy for longer than anyone waits: known once it's ready
    r.fake.replug();
    r.fake.set(|s| s.dazed = 60);
    r.attach().await;
    assert_eq!(r.saved().unwrap().verdict, Verdict::Sent);
    r.fake.set(|s| s.dazed = 0);
    assert_eq!(r.modem_status().await.pin, Pin::Saved);
    assert_eq!(r.saved().unwrap().verdict, Verdict::Accepted);
}

#[tokio::test(start_paused = true)]
async fn an_interface_taken_down_comes_up_however_slow_the_modem_or_short_the_wait() {
    let r = Router::mbim();
    r.fake.set(|s| s.slow = Duration::from_secs(8));
    let raised = |r: &Router| r.fake.seen().iter().any(|c| c.ends_with("wan_usb up"));
    let connect = r.service().connect(None, false);
    let given_up = tokio::time::timeout(Duration::from_secs(1), connect).await;
    assert!(given_up.is_err());
    assert!(!raised(&r), "{:?}", r.fake.seen());
    tokio::time::sleep(Duration::from_secs(90)).await;
    assert!(raised(&r), "{:?}", r.fake.seen());
}

#[tokio::test]
async fn a_power_cut_in_the_middle_of_a_send_counts_as_one() {
    let r = Router::qmi();
    // what's on the flash at that moment
    r.write(PIN_FILE, "sent\n1234\n");
    r.attach().await;
    assert!(r.fake.sends().is_empty());
}

#[tokio::test]
async fn nothing_goes_unless_the_note_of_it_can_be_written() {
    let r = Router::qmi();
    r.write(PIN_FILE, "untried\n1234\n");
    let full = NoWrites::to(&r.root(), PIN_FILE);
    r.attach().await;
    assert!(r.fake.sends().is_empty());
    drop(full);
    r.attach().await;
    assert_eq!(r.fake.sends().len(), 1, "it was only the note");
}

#[tokio::test]
async fn a_damaged_file_sends_nothing() {
    for text in [
        "",
        "1234\n",
        "accepted\n12ab\n",
        "accepted\n1234\nmore\n",
        "?\n1234\n",
    ] {
        let r = Router::qmi();
        r.write(PIN_FILE, text);
        r.attach().await;
        assert!(r.fake.sends().is_empty(), "{text:?}");
    }
}

#[tokio::test]
async fn two_at_once_send_it_once() {
    let r = Router::qmi();
    r.write(PIN_FILE, "untried\n9999\n");
    let (a, b) = (r.service(), r.service());
    let (a, b) = tokio::join!(a.attach(), b.attach());
    a.unwrap();
    b.unwrap();
    assert_eq!(r.fake.sends().len(), 1);
}

#[tokio::test]
async fn the_pin_is_kept_private() {
    let r = Router::qmi();
    let _: wire::Modem = r.enter("1234").await;
    let mode = std::fs::metadata(r.root().path(PIN_FILE))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
    let status = serde_json::to_string(&r.service().status().await).unwrap();
    assert!(!status.contains("1234"), "{status}");
    assert!(!format!("{:?}", r.saved()).contains("1234"));
}

#[tokio::test]
async fn a_pin_that_isnt_one_is_refused_before_anything() {
    let r = Router::qmi();
    for bad in ["", "123", "123456789", "12a4", "-1234", "12 34"] {
        let got = r
            .service()
            .connect(Some(SecretString::new(bad.into())), false)
            .await;
        assert_eq!(
            got.unwrap_err().kind(),
            io::ErrorKind::InvalidInput,
            "{bad:?}"
        );
    }
    assert!(r.saved().is_none());
    assert!(r.fake.seen().is_empty());
}

#[tokio::test]
async fn netifd_is_left_alone_where_the_pin_is_its_own_or_nothing_uses_the_modem() {
    let own = "config interface 'wan'\n\toption proto 'qmi'\n\toption pincode '1111'\n";
    let other = "config interface 'wan'\n\toption proto 'dhcp'\n";
    let disabled = "config interface 'wan'\n\toption proto 'qmi'\n\toption disabled '1'\n";
    for interface in [own, other, disabled] {
        let r = Router::new("qmi_wwan", interface);
        r.write(PIN_FILE, "untried\n1234\n");
        r.attach().await;
        assert!(r.fake.sends().is_empty(), "{interface}");
        assert!(
            !r.fake.seen().iter().any(|c| c.ends_with(" down")),
            "{interface}"
        );
    }
    let r = Router::new("qmi_wwan", own);
    assert_eq!(r.modem_status().await.pin, Pin::Luci);
}

#[tokio::test]
async fn a_connection_thats_up_isnt_touched() {
    let r = Router::qmi();
    r.write(PIN_FILE, "untried\n1234\n");
    r.fake.set(|s| s.up = true);
    r.attach().await;
    assert!(r.fake.sends().is_empty());
    assert!(!r.fake.seen().iter().any(|c| c.ends_with(" down")));
}

#[tokio::test]
async fn attach_stops_netifd_unlocks_and_starts_it() {
    let r = Router::qmi();
    r.write(PIN_FILE, "untried\n1234\n");
    r.attach().await;
    let seen = r.fake.seen();
    let at = |part: &str| seen.iter().position(|c| c.contains(part)).unwrap();
    assert!(at("network.interface.wan down") < at("--verify-pin1 1234"));
    assert!(at("--verify-pin1") < at("\"action\":5"));
    assert!(at("\"action\":5") < at("network.interface.wan up"));
}

#[tokio::test]
async fn a_modem_with_only_uim_is_unlocked_through_it() {
    // DMS answers with an error; UIM says what it wants
    #[derive(Debug, Clone)]
    struct Uim(Fake);
    impl Runner for Uim {
        async fn run(&self, cmd: Cmd) -> io::Result<Output> {
            let line = cmd.display();
            if line.ends_with("--get-pin-status") {
                return Ok(Output::ok("\"Not supported\"\n"));
            }
            if line.ends_with("--uim-get-sim-state") {
                let out = self
                    .0
                    .answer(&line.replace("--uim-get-sim-state", "--get-pin-status"));
                return Ok(out);
            }
            self.0.run(cmd).await
        }
        fn lines(&self, cmd: Cmd) -> io::Result<Lines> {
            self.0.lines(cmd)
        }
        fn raw_lines(&self, cmd: Cmd) -> io::Result<RawLines> {
            self.0.raw_lines(cmd)
        }
        fn start(&self, cmd: Cmd) -> io::Result<()> {
            self.0.start(cmd)
        }
    }
    let r = Router::qmi();
    let service = Arc::new(Service(r.host(Uim(r.fake.clone()))));
    let _: wire::Status = service
        .connect(Some(SecretString::new("9999".into())), false)
        .await
        .unwrap();
    assert_eq!(r.fake.sends().len(), 1);
    assert!(r.fake.sends()[0].ends_with("--uim-verify-pin1 9999"));
}

/// The state file is in RAM and read by every poll: one line, not one a poll.
#[tokio::test]
async fn the_mbim_transaction_takes_the_place_of_the_last_one() {
    let runner = FakeRunner::new();
    netifd::set_mbim_transaction(&runner, "wan_usb", 9).await;
    assert_eq!(
        runner.seen(),
        [Cmd::new("/sbin/uci")
            .args(["-P", "/var/state", "batch"])
            .stdin("revert network.wan_usb.tid\nset network.wan_usb.tid=9\n")]
    );
}

#[tokio::test]
async fn mbim_is_never_closed_and_keeps_netifds_session() {
    let r = Router::mbim();
    let _: wire::Modem = r.enter("9999").await;
    r.attach().await;
    assert_eq!(r.fake.sends().len(), 1);
    assert!(r.fake.sends()[0].contains("/sbin/umbim -n -d /dev/cdc-wdm0 unlock 9999"));
    let _: wire::Modem = r.enter("1234").await;
    // connected: each question goes into the open session, on its own number
    r.fake.set(|s| {
        s.up = true;
        s.seen.clear();
    });
    let m = r.modem_status().await;
    assert_eq!(
        (m.sim, m.carrier.as_deref(), m.network.as_deref()),
        (SimState::Ready, Some("Vodafone"), Some("4G"))
    );
    let umbim: Vec<String> = r
        .fake
        .seen()
        .into_iter()
        .filter(|c| c.starts_with("/sbin/umbim"))
        .collect();
    assert_eq!(
        umbim,
        [
            "/sbin/umbim -n -t 7 -d /dev/cdc-wdm0 pinstate",
            "/sbin/umbim -n -t 8 -d /dev/cdc-wdm0 registration"
        ]
    );
    let saves = |r: &Router| {
        r.fake
            .seen()
            .iter()
            .filter(|c| *c == "/sbin/uci -P /var/state batch")
            .count()
    };
    assert_eq!(saves(&r), 1, "{:?}", r.fake.seen());
    // while netifd is connecting, it isn't asked at all
    r.fake.set(|s| {
        s.up = false;
        s.pending = true;
        s.seen.clear();
    });
    assert!(r.modem_status().await.busy);
    assert!(!r.fake.seen().iter().any(|c| c.starts_with("/sbin/umbim")));
}

#[tokio::test]
async fn an_mbim_session_that_just_began_is_numbered_from_one() {
    let r = Router::mbim();
    r.fake.set(|s| {
        s.unlocked = true;
        s.up = true;
        s.tid = "0";
    });
    assert_eq!(r.modem_status().await.sim, SimState::Ready);
    let seen = r.fake.seen();
    assert!(
        seen.iter().any(|c| c.contains("umbim -n -t 1 ")),
        "{seen:?}"
    );
    // a session whose number isn't known is left alone
    r.fake.set(|s| {
        s.tid = "";
        s.seen.clear();
    });
    assert!(r.modem_status().await.busy);
    assert!(!r.fake.seen().iter().any(|c| c.contains("umbim")));
}

#[tokio::test(start_paused = true)]
async fn a_modem_without_a_sim_and_one_that_cant_say() {
    let r = Router::new("cdc_mbim", "");
    r.fake
        .set(|s| s.umbim = Some(("", "  readystate: 0002 - sim-not-inserted\n")));
    let m = r.modem_status().await;
    assert_eq!((m.sim, m.pin), (SimState::Missing, Pin::Unset));
    r.fake.set(|s| s.umbim = Some(("", "")));
    let m = r.modem_status().await;
    assert_eq!((m.sim, m.busy), (SimState::Unknown, false));
    // no interface uses it: nothing to look its session up for
    let umbim = "/sbin/umbim -n -d /dev/cdc-wdm0 ";
    assert!(r.fake.seen().iter().all(|c| c.starts_with(umbim)));
}

#[tokio::test]
async fn each_generation_by_its_name() {
    let r = Router::qmi();
    r.fake.set(|s| s.unlocked = true);
    for (signal, name) in [
        (r#"{"type":"gsm","rssi":-80}"#, Some("2G")),
        (r#"{"type":"wcdma","rssi":-80}"#, Some("3G")),
        (SIGNAL_LTE, Some("4G")),
        (SIGNAL_ENDC, Some("5G")),
        (r#"{"type":"6g"}"#, None),
        ("\"Unknown error\"", None),
    ] {
        r.fake.set(|s| s.signal = signal);
        assert_eq!(r.modem_status().await.network.as_deref(), name, "{signal}");
    }
}

#[tokio::test]
async fn a_lock_that_cant_be_taken_leaves_the_sim_alone() {
    let r = Router::qmi();
    r.write(PIN_FILE, "untried\n1234\n");
    std::fs::remove_dir_all(r.root().path("/var/lock")).unwrap();
    r.write("/var/lock", "");
    assert!(r.service().attach().await.is_err());
    assert!(r.service().connect(None, true).await.is_err());
    // nor is the modem asked how it is: it may be taking its PIN
    let m = r.modem_status().await;
    assert_eq!(
        (m.busy, m.sim, m.pin),
        (true, SimState::Unknown, Pin::Saved)
    );
    let seen = r.fake.seen();
    assert!(seen.iter().all(|c| !c.contains("/sbin/uqmi")), "{seen:?}");
}

#[tokio::test]
async fn the_interface_that_names_the_modem_is_the_one_started() {
    let interface = |name: &str, device: &str, extra: &str| {
        format!(
            "config interface '{name}'\n\toption proto 'qmi'\n\toption device '{device}'\n{extra}"
        )
    };
    let old = |extra| interface("old", "/dev/cdc-wdm1", extra);
    let here = |name, extra| interface(name, "/dev/cdc-wdm0", extra);
    let mark = "\toption mf_usb '1'\n";
    for (network, expected) in [
        (old("") + &here("wan", ""), "wan"),
        (here("luci", "") + &here("wan", mark), "wan"),
        // the only one there is still serves, as after a replug
        (old(""), "old"),
    ] {
        let r = Router::new("qmi_wwan", &network);
        r.attach().await;
        let up = format!("network.interface.{expected} up");
        let seen = r.fake.seen();
        assert!(seen.iter().any(|c| c.ends_with(&up)), "{seen:?}");
        let others = seen.iter().filter(|c| c.ends_with(" up")).count();
        assert_eq!(others, 1, "{seen:?}");
    }
}

#[tokio::test]
async fn a_pin_that_cant_be_kept_isnt_sent() {
    let r = Router::qmi();
    r.write("/etc/milkflint", "a file where the folder goes");
    let pin = SecretString::new("1234".into());
    assert!(r.service().connect(Some(pin), true).await.is_err());
    assert!(r.fake.sends().is_empty());
}

#[tokio::test]
async fn a_verdict_that_cant_be_written_never_sends_the_pin_again() {
    let r = Router::qmi();
    r.write(PIN_FILE, "untried\n9999\n");
    r.fake.set(|s| s.fills = Some(r.root()));
    r.attach().await;
    assert_eq!(r.fake.sends().len(), 1);
    assert_eq!(r.saved().unwrap().verdict, Verdict::Sent, "refused, unsaid");
    r.fake.replug();
    r.attach().await;
    assert_eq!(r.fake.sends().len(), 1);
}

#[tokio::test]
async fn a_pin_the_sim_took_counts_as_saved_though_that_cant_be_written() {
    let r = Router::qmi();
    r.write(PIN_FILE, "sent\n1234\n");
    r.fake.set(|s| s.unlocked = true);
    let full = NoWrites::to(&r.root(), PIN_FILE);
    assert_eq!(r.modem_status().await.pin, Pin::Saved);
    assert_eq!(r.saved().unwrap().verdict, Verdict::Sent);
    drop(full);
    assert_eq!(r.modem_status().await.pin, Pin::Saved);
    assert_eq!(r.saved().unwrap().verdict, Verdict::Accepted);
}

#[tokio::test]
async fn what_netifd_doesnt_answer() {
    let r = Router::qmi();
    let interface = &netifd::interfaces(&r.root())[0];
    let nobody = FakeRunner::new();
    assert_eq!(
        netifd::state(&nobody, interface).await,
        netifd::State::default()
    );
    r.write("/etc/config/network", "config interface 'wan\n");
    assert_eq!(netifd::interfaces(&r.root()), []);
}

#[tokio::test]
async fn an_interface_that_cant_be_changed_isnt_reloaded() {
    let network = "config interface 'wan_usb'\n\toption proto 'dhcp'\n\toption device 'usb0'\n\toption mf_usb '1'\n";
    let r = Router::new("cdc_wdm", network);
    r.device("/sys/class/net/eth2", "ipheth", "iPhone\n");
    let found = usb::find(&r.root()).unwrap();
    let nobody = FakeRunner::new();
    netifd::follow(&r.host(nobody.clone()), &found).await;
    let ran: Vec<String> = nobody.seen().iter().map(Cmd::display).collect();
    assert_eq!(ran, ["/sbin/uci batch", "/sbin/uci revert network"]);
}

/// The page's calls, and the hotplug script's.
#[tokio::test]
async fn over_ubus() {
    let r = Router::qmi();
    let served = Served::new(super::objects_with(r.host(r.fake.clone())))
        .await
        .unwrap();
    let status = served.call("milkflint.usbinternet", "status", json!({}));
    let status = status.await.unwrap();
    assert_eq!(
        (&status["kind"], &status["modem"]["sim"]),
        (&json!("qmi"), &json!("pin"))
    );
    let connect = |args| served.call("milkflint.usbinternet", "connect", args);
    let connected = connect(json!({ "pin": "1234" })).await.unwrap();
    assert_eq!(connected["modem"]["sim"], "ready");
    assert_eq!(
        connect(json!({ "pin": "12" })).await,
        Err(Status::InvalidArgument)
    );
    std::fs::remove_dir_all(r.root().path("/var/lock")).unwrap();
    r.write("/var/lock", "");
    assert_eq!(connect(json!({})).await, Err(Status::UnknownError));
    assert_eq!(super::objects().len(), 1);
}

#[test]
fn the_hotplug_scripts_command() {
    for wrong in [&[][..], &["detach"], &["attach", "now"]] {
        let args: Vec<std::ffi::OsString> = wrong.iter().map(Into::into).collect();
        let mut err = Vec::new();
        assert_eq!(super::main(&args, &mut err), 2);
        assert_eq!(err, b"usage: usb-internet attach\n");
    }
    if may_touch_the_system() {
        // nothing is plugged in there
        std::fs::create_dir_all("/var/lock").unwrap();
        assert_eq!(super::main(&["attach".into()], &mut Vec::new()), 0);
    }
}

#[tokio::test]
async fn status_reads_a_qmi_modem() {
    let r = Router::qmi();
    r.fake.set(|s| s.unlocked = true);
    r.write("/sys/bus/usb/devices/1-1/bDeviceClass", "00\n");
    r.write("/sys/bus/usb/devices/usb1/bDeviceClass", "09\n");
    r.write("/sys/bus/usb/devices/1-1:1.0/bDeviceClass", "00\n");
    let status = r.service().status().await;
    assert_eq!(status.kind, wire::Kind::Qmi);
    assert_eq!(
        (status.name.as_str(), status.device.as_str(), status.shared),
        ("RM520N-GL", "/dev/cdc-wdm0", false)
    );
    let m = status.modem.unwrap();
    assert_eq!(m.carrier.as_deref(), Some("EE"));
    assert_eq!(
        (m.network.as_deref(), m.band, m.roaming),
        (Some("4G"), Some(3), Some(false))
    );
    assert_eq!((m.rsrp, m.rsrq, m.sinr), (Some(-92), Some(-9), Some(12.4)));
}

#[test]
fn the_port_is_shared_through_a_hub() {
    let r = Router::qmi();
    r.write("/sys/bus/usb/devices/1-1/bDeviceClass", "09\n");
    r.write("/sys/bus/usb/devices/1-1.1/bDeviceClass", "00\n");
    assert!(!usb::shared(&r.root()));
    r.write("/sys/bus/usb/devices/1-1.2/bDeviceClass", "00\n");
    assert!(usb::shared(&r.root()));
}

#[test]
fn phones_are_known_by_their_drivers_and_a_modem_comes_first() {
    let r = Router::new("cdc_wdm", "");
    assert_eq!(usb::find(&r.root()), None);
    let ethernet = "devices/platform/soc/15100000.ethernet";
    r.class_device("/sys/class/net/eth0", ethernet, "mtk_soc_eth");
    for (driver, kind) in [
        ("rndis_host", Kind::Phone),
        ("cdc_ncm", Kind::Phone),
        ("cdc_ether", Kind::Phone),
        ("ipheth", Kind::Iphone),
    ] {
        r.device("/sys/class/net/usb0", driver, "Pixel 8\n");
        let found = usb::find(&r.root()).unwrap();
        assert_eq!(
            (found.kind, found.device.as_str(), found.name.as_str()),
            (kind, "usb0", "Pixel 8")
        );
    }
    r.modem("cdc_mbim");
    assert_eq!(usb::find(&r.root()).unwrap().kind, Kind::Mbim);
}

#[tokio::test]
async fn a_phone_has_no_modem_to_ask() {
    let r = Router::new("cdc_wdm", "");
    for (driver, kind) in [
        ("rndis_host", wire::Kind::Phone),
        ("ipheth", wire::Kind::Iphone),
    ] {
        r.device("/sys/class/net/usb0", driver, "Pixel 8\n");
        let status = r.service().status().await;
        assert_eq!((status.kind, status.modem), (kind, None));
        // a save's connect leaves it to netifd
        let after = r.service().connect(None, false).await.unwrap();
        assert_eq!(after.kind, kind);
    }
    assert!(r.fake.seen().is_empty());
}

#[tokio::test]
async fn nothing_on_the_port() {
    let r = Router::new("cdc_wdm", "");
    assert_eq!(r.service().status().await, wire::Status::default());
    r.attach().await;
    assert!(r.fake.seen().is_empty());
}

#[tokio::test]
async fn a_phone_leaves_wired_and_disabled_interfaces_alone() {
    let network = "config interface 'wan'\n\toption proto 'dhcp'\n\toption device 'eth1'\n\toption mf_usb '0'\n\
                   config interface 'old'\n\toption proto 'dhcp'\n\toption device 'usb0'\n\toption mf_usb '1'\n\toption disabled '1'\n";
    let r = Router::new("cdc_wdm", network);
    r.device("/sys/class/net/eth2", "ipheth", "iPhone\n");
    r.attach().await;
    assert!(r.fake.seen().is_empty(), "{:?}", r.fake.seen());
}

#[tokio::test]
async fn a_phone_under_another_name_is_followed() {
    let network = "config interface 'wan_usb'\n\toption proto 'dhcp'\n\toption device 'usb0'\n\toption mf_usb '1'\n\
                   config interface 'guest'\n\toption proto 'dhcp'\n\toption device 'usb9'\n";
    let r = Router::new("cdc_wdm", network);
    r.device("/sys/class/net/eth2", "ipheth", "iPhone\n");
    r.attach().await;
    let seen = r.fake.seen();
    assert!(seen.iter().any(|c| c.contains("/sbin/uci")), "{seen:?}");
    assert!(
        seen.iter().any(|c| c.ends_with("call network reload")),
        "{seen:?}"
    );
    // the same device: nothing is written
    r.write("/etc/config/network", &network.replace("usb0", "eth2"));
    r.fake.set(|s| s.seen.clear());
    r.attach().await;
    assert!(r.fake.seen().is_empty());
}

#[test]
fn when_the_pin_goes() {
    let pin = |tries| Sim::Pin { tries };
    for sim in [
        Sim::Ready,
        Sim::Puk,
        Sim::Missing,
        Sim::Unknown,
        pin(Some(0)),
    ] {
        for verdict in [None, Some(Verdict::Untried), Some(Verdict::Accepted)] {
            assert_eq!(model::decide(sim, verdict, true), Step::Nothing, "{sim:?}");
        }
    }
    assert_eq!(
        model::decide(pin(Some(3)), None, true),
        Step::Hold(Hold::NoPin)
    );
    for verdict in [Verdict::Sent, Verdict::Refused] {
        for tries in [None, Some(1), Some(3)] {
            assert_eq!(
                model::decide(pin(tries), Some(verdict), true),
                Step::Hold(Hold::Refused)
            );
        }
    }
    for verdict in [Verdict::Untried, Verdict::Accepted] {
        for tries in [Some(2), Some(3)] {
            assert_eq!(model::decide(pin(tries), Some(verdict), false), Step::Send);
        }
        for tries in [None, Some(1)] {
            assert_eq!(
                model::decide(pin(tries), Some(verdict), false),
                Step::Hold(Hold::LastTry)
            );
            assert_eq!(model::decide(pin(tries), Some(verdict), true), Step::Send);
        }
    }
}

#[test]
fn what_the_sims_answer_means() {
    let pin = |tries| Sim::Pin { tries: Some(tries) };
    assert_eq!(model::verdict(pin(3), Sim::Ready), Verdict::Accepted);
    assert_eq!(model::verdict(pin(3), pin(2)), Verdict::Refused);
    assert_eq!(model::verdict(pin(1), Sim::Puk), Verdict::Refused);
    assert_eq!(model::verdict(pin(3), pin(3)), Verdict::Sent);
    assert_eq!(model::verdict(pin(3), Sim::Unknown), Verdict::Sent);
}

#[test]
fn uqmi_pin_states() {
    assert_eq!(uqmi::dms_sim(DMS_LOCKED), Some(Sim::Pin { tries: Some(3) }));
    assert_eq!(
        uqmi::dms_sim(r#"{"pin1_status":"disabled"}"#),
        Some(Sim::Ready)
    );
    assert_eq!(
        uqmi::dms_sim(r#"{"pin1_status":"blocked","pin1_verify_tries":0}"#),
        Some(Sim::Puk)
    );
    assert_eq!(
        uqmi::dms_sim(r#"{"pin1_status":"not_initialized"}"#),
        Some(Sim::Unknown)
    );
    for none in [
        "",
        "\"Not supported\"",
        "\"Invalid QMI command\"",
        "{}",
        "[1]",
        "{",
    ] {
        assert_eq!(uqmi::dms_sim(none), None, "{none:?}");
    }
    assert_eq!(uqmi::uim_sim(UIM_READY), Some(Sim::Ready));
    assert_eq!(uqmi::uim_sim("{}"), Some(Sim::Missing));
    assert_eq!(
        uqmi::uim_sim(
            r#"{"card_application_state":"pin-required","pin1_status":"not_verified","pin1_verify_tries":2}"#
        ),
        Some(Sim::Pin { tries: Some(2) })
    );
    assert_eq!(
        uqmi::uim_sim(r#"{"card_application_state":"puk-required"}"#),
        Some(Sim::Puk)
    );
    assert_eq!(
        uqmi::uim_sim(r#"{"card_application_state":"detected","pin1_status":"not_initialized"}"#),
        Some(Sim::Unknown)
    );
    assert_eq!(uqmi::uim_sim("\"UIM uninitialized\""), None);
}

#[test]
fn uqmi_readings() {
    let mut r = Reading::default();
    uqmi::signal(SIGNAL_ENDC, &mut r);
    // 5G's numbers, with 4G's where 5G says nothing
    assert_eq!(
        (r.generation, r.rsrp, r.rsrq, r.sinr),
        (Some(Generation::G5), Some(-101), Some(-9), Some(7.5))
    );
    uqmi::signal(r#"{"type":"wcdma","rssi":-70,"ecio":6}"#, &mut r);
    assert_eq!(
        (r.generation, r.rsrp, r.sinr),
        (Some(Generation::G3), None, None)
    );
    let mut r = Reading::default();
    uqmi::serving(
        r#"{"registration":"searching","plmn_description":"EE"}"#,
        &mut r,
    );
    assert_eq!(r, Reading::default());
    uqmi::serving(
        r#"{"registration":"registered","plmn_description":"  ","roaming":true}"#,
        &mut r,
    );
    assert_eq!((r.carrier, r.roaming), (None, Some(true)));
    assert_eq!(uqmi::band(CA_INFO), Some(3));
    assert_eq!(uqmi::band(r#"{"primary":{"channel":99999}}"#), None);
}

#[test]
fn umbim_answers() {
    assert_eq!(umbim::sim("Pin Unlocked\n"), Sim::Ready);
    assert_eq!(
        umbim::sim("required pin: 2 - pin1\nremaining attempts: 2\n"),
        Sim::Pin { tries: Some(2) }
    );
    // a modem that doesn't count says all ones
    assert_eq!(
        umbim::sim("required pin: 2 - pin1\nremaining attempts: -1\n"),
        Sim::Pin { tries: None }
    );
    assert_eq!(
        umbim::sim("required pin: 11 - puk1\nremaining attempts: 10\n"),
        Sim::Puk
    );
    for other in [
        "",
        "required pin: 6 - network-pin\nremaining attempts: 3\n",
        "message not long enough\n",
    ] {
        assert_eq!(umbim::sim(other), Sim::Unknown, "{other:?}");
    }
    assert!(umbim::sim_missing(
        "  readystate: 0002 - sim-not-inserted\n"
    ));
    assert!(!umbim::sim_missing("  readystate: 0001 - initialized\n"));
    let mut r = Reading::default();
    umbim::registration(REGISTRATION, &mut r);
    assert_eq!(
        (r.carrier.as_deref(), r.generation, r.roaming),
        (Some("Vodafone"), Some(Generation::G4), Some(false))
    );
    let mut r = Reading::default();
    umbim::registration(
        "  registerstate: 0004 - roaming\n  availabledataclasses: 00a0 - (null)\n  provider_name: (null)\n",
        &mut r,
    );
    assert_eq!(
        (r.carrier, r.generation, r.roaming),
        (None, Some(Generation::G5), Some(true))
    );
    let mut r = Reading::default();
    umbim::registration(
        "  registerstate: 0002 - searching\n  provider_name: X\n",
        &mut r,
    );
    assert_eq!(r, Reading::default());
}

#[tokio::test]
async fn a_qmi_modem_is_told_about_roaming_only_for_the_pages_own_interface() {
    let told = |r: &Router| -> Vec<String> {
        r.fake
            .seen()
            .into_iter()
            .filter(|c| c.contains("--set-network-roaming"))
            .collect()
    };
    let interface = |extra: &str| {
        format!(
            "config interface 'wan'\n\toption proto 'qmi'\n\toption device '/dev/cdc-wdm0'\n{extra}"
        )
    };
    for (extra, expected) in [
        ("\toption mf_usb '1'\n", " off"),
        ("\toption mf_usb '1'\n\toption allow_roaming '1'\n", " any"),
        (
            "\toption mf_usb 'yes'\n\toption allow_roaming 'on'\n",
            " any",
        ),
    ] {
        let r = Router::new("qmi_wwan", &interface(extra));
        // connected already: the preference still reaches the modem
        r.fake.set(|s| s.up = true);
        r.attach().await;
        assert!(told(&r)[0].ends_with(expected), "{:?}", told(&r));
    }
    for extra in ["", "\toption mf_usb '0'\n"] {
        let r = Router::new("qmi_wwan", &interface(extra));
        r.attach().await;
        assert!(told(&r).is_empty(), "{extra}");
    }
}

#[tokio::test]
async fn the_ports_old_connection_still_up_after_a_save_isnt_the_modems() {
    let r = Router::qmi();
    r.fake.set(|s| {
        s.up = true;
        s.proto = "dhcp";
    });
    let _: wire::Status = r
        .service()
        .connect(Some(SecretString::new("1234".into())), false)
        .await
        .unwrap();
    assert_eq!(r.fake.sends().len(), 1);
}
