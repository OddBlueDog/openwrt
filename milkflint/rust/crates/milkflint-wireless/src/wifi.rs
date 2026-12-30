//! Feature "wifi": `milkflint.wifi`, what the Radios & SSIDs and Wi-Fi
//! driver pages read.
//!
//! Which of a radio's channels need radar detection (iwinfo's list doesn't
//! say, `iw phy` does), the radar log ([`radar_log`] keeps it) and those
//! channels' state now, the country rules, and what its access points run
//! with (beamforming, spatial reuse, multi-user, Target Wake Time). The
//! driver-flag scripts (`wifi-muru`, `wifi-spr`, `wifi-twt`) are shell.

pub mod model;
pub mod radar_log;

use std::io::Write as _;
use std::sync::Arc;

use milkflint_core::{names, uc};
use milkflint_sys::{Host, Root, Runner, kept};
use milkflint_ubus::{ArgType, HandlerError, NO_ARGS, Object, Policy};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{phy, reply, set};

/// The kernel's regulatory database (wireless-regdb).
pub const REGDB: &str = "/lib/firmware/regulatory.db";
/// The page shows this many of the radar log's last events.
const EVENTS: usize = 200;

/// `{ device: 'device' }`.
pub const DEVICE: &Policy = &[("device", ArgType::String)];
/// `{ country: 'country' }`.
pub const COUNTRY: &Policy = &[("country", ArgType::String)];
/// `{ device: 'device', mac: 'mac', flow: 'flow' }`.
pub const TWT_END: &Policy = &[
    ("device", ArgType::String),
    ("mac", ArgType::String),
    ("flow", ArgType::String),
];

/// `regulatory`'s arguments.
#[derive(Debug, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CountryArgs {
    /// A country code.
    pub country: Option<String>,
}

/// `dfs`, `radar`, `beamforming`, `spatial_reuse`, `muru`, `twt` arguments.
#[derive(Debug, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct DeviceArgs {
    /// A phy or a Wi-Fi interface.
    pub device: Option<String>,
}

/// `twt_end`'s arguments.
#[derive(Debug, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct TwtEndArgs {
    /// A phy or a Wi-Fi interface.
    pub device: Option<String>,
    /// A device's address.
    pub mac: Option<String>,
    /// A TWT flow: 0-7 or `all`.
    pub flow: Option<String>,
}

/// The radio a page asks about: a phy, or the one behind a Wi-Fi
/// interface. Empty for a device without one, which has none of the files
/// read here.
fn radio(root: &Root, device: Option<&str>) -> Result<String, &'static str> {
    let device = device
        .filter(|d| names::is_device_name(d))
        .ok_or("invalid device")?;
    if root.exists(format!("/sys/class/ieee80211/{device}/name")) {
        return Ok(device.to_owned());
    }
    let phy = root.read_line(format!("/sys/class/net/{device}/phy80211/name"));
    Ok(phy.filter(|p| names::is_device_name(p)).unwrap_or_default())
}

/// The driver's (or mac80211's) debugfs file for `phy`.
fn debugfs(root: &Root, phy: &str, file: &str) -> Option<String> {
    root.read_lossy(format!("/sys/kernel/debug/ieee80211/{phy}/{file}"))
}

/// hostapd's config for `phy` while an access point of it is up (its
/// control socket is there). A network's name may be any bytes.
fn hostapd_conf(root: &Root, phy: &str) -> Option<String> {
    let prefix = format!("{phy}-");
    root.list("/var/run/hostapd")
        .iter()
        .any(|s| s.starts_with(&prefix))
        .then(|| {
            root.read_lossy(format!("/var/run/hostapd-{phy}.conf"))
                .unwrap_or_default()
        })
}

fn regdb(root: &Root) -> Vec<u8> {
    root.read_bytes(REGDB).ok().flatten().unwrap_or_default()
}

fn regulatory(root: &Root, a: &CountryArgs) -> Result<Value, &'static str> {
    let c = a
        .country
        .as_deref()
        .filter(|c| c.len() == 2 && c.bytes().all(|b| b.is_ascii_alphanumeric()))
        .ok_or("invalid country")?
        .to_ascii_uppercase();
    model::regdb_rules(&regdb(root), &c).ok_or("no rules for this country")
}

async fn iw(host: &Host<impl Runner>, phy: &str, what: &str) -> String {
    if phy.is_empty() {
        return String::new();
    }
    phy::iw(host, &["phy", phy, what]).await
}

async fn dfs(host: &Host<impl Runner>, a: &DeviceArgs) -> Result<Value, &'static str> {
    let phy = radio(&host.root, a.device.as_deref())?;
    Ok(json!({ "mhz": phy::radar_mhz(&iw(host, &phy, "info").await) }))
}

async fn radar(host: &Host<impl Runner>, a: &DeviceArgs) -> Result<Value, &'static str> {
    let phy = radio(&host.root, a.device.as_deref())?;
    let log = radar_log::read(&host.root, kept::radar_log(&host.root));
    let mut events: Vec<Value> = log.lines().filter_map(model::radar_event).collect();
    drop(events.drain(..events.len().saturating_sub(EVENTS)));
    let milkflint = host.uci("milkflint");
    let logging = milkflint.as_ref().and_then(|p| p.get_str("logs", "radar")) != Some("0");
    let channels = phy::radar_channels(&iw(host, &phy, "channels").await);
    Ok(json!({ "events": events, "logging": logging, "channels": channels }))
}

fn beamforming(root: &Root, phy: &str) -> Value {
    // without its config nothing is known of what it runs with
    let Some(conf) = hostapd_conf(root, phy).filter(|c| !c.is_empty()) else {
        return json!({ "running": false, "vht": null, "he": null });
    };
    let opt = model::conf_options(&conf);
    let is = |k: &str| opt.get(k) == Some(&"1");
    let vhtcap = opt.get("vht_capab").copied().unwrap_or_default();
    let has = |t: &str| vhtcap.contains(t);
    json!({
        "running": true,
        "vht": is("ieee80211ac").then(|| json!({
            "su_beamformer": has("[SU-BEAMFORMER]"),
            "su_beamformee": has("[SU-BEAMFORMEE]"),
            "mu_beamformer": has("[MU-BEAMFORMER]"),
            "mu_beamformee": has("[MU-BEAMFORMEE]"),
            // how many antennas it sounds the channel with, and steers with when receiving
            "sounding_dimensions": model::vht_dim(vhtcap, "SOUNDING-DIMENSION"),
            "beamformee_antennas": model::vht_dim(vhtcap, "BF-ANTENNA"),
        })),
        "he": is("ieee80211ax").then(|| json!({
            "su_beamformer": is("he_su_beamformer"),
            "su_beamformee": is("he_su_beamformee"),
            "mu_beamformer": is("he_mu_beamformer"),
        })),
    })
}

fn spatial_reuse(root: &Root, phy: &str) -> Value {
    let conf = hostapd_conf(root, phy);
    let opt = model::conf_options(conf.as_deref().unwrap_or_default());
    let number = |k: &str| opt.get(k).and_then(|v| v.parse::<i64>().ok());
    let mode = debugfs(root, phy, "mt76/spatial_reuse").unwrap_or_default();
    let mode = uc::trim(&mode);
    json!({
        "running": conf.is_some(),
        "mode": (!mode.is_empty()).then_some(mode),
        "control": number("he_spr_sr_control"),
        "offset": number("he_spr_non_srg_obss_pd_max_offset"),
    })
}

fn muru(root: &Root, phy: &str) -> Value {
    let text = debugfs(root, phy, "mt76/muru");
    let mut out = model::muru_flags(text.as_deref().unwrap_or_default());
    set(&mut out, "running", hostapd_conf(root, phy).is_some());
    set(&mut out, "supported", text.is_some());
    Value::Object(out)
}

fn twt(root: &Root, phy: &str) -> Value {
    let conf = hostapd_conf(root, phy);
    let opt = model::conf_options(conf.as_deref().unwrap_or_default());
    let offered = opt.get("ieee80211ax") == Some(&"1") && opt.get("he_twt_responder") != Some(&"0");
    let base = format!("/sys/kernel/debug/ieee80211/{phy}");
    let netdevs = root.list(&base);
    let stations: Vec<(String, String)> = netdevs
        .iter()
        .filter(|d| d.starts_with("netdev:"))
        .map(|d| format!("{base}/{d}/stations"))
        .flat_map(|dir| {
            root.list(&dir)
                .into_iter()
                .map(move |mac| (dir.clone(), mac))
        })
        .collect();
    let capable: Vec<&String> = stations
        .iter()
        .filter(|(dir, mac)| {
            root.read_or_empty(format!("{dir}/{mac}/he_capa"))
                .contains("TWT-REQ")
        })
        .map(|(_, mac)| mac)
        .collect();
    let policy = debugfs(root, phy, "mt76/twt_policy");
    // without a policy the driver has no TWT, whatever else it says
    let status = policy
        .as_ref()
        .and_then(|_| debugfs(root, phy, "mt76/twt_status"));
    let (counters, agreements) = model::twt_status(&status.unwrap_or_default());
    json!({
        "running": conf.is_some(), "offered": offered, "supported": policy.is_some(),
        "policy": policy.map(|p| model::twt_policy(&p)), "counters": counters, "agreements": agreements,
        "capable": capable, "stations": stations.len(),
    })
}

/// Ends a device's TWT agreement. The driver's file is written unbuffered:
/// a teardown it refuses says so.
fn twt_end(root: &Root, a: &TwtEndArgs) -> Result<Value, &'static str> {
    let phy = radio(root, a.device.as_deref())?;
    let mac = a.mac.as_deref().filter(|m| names::is_mac(m));
    let mac = mac.ok_or("invalid address")?.to_ascii_lowercase();
    let flow = a.flow.as_deref().unwrap_or_default();
    if !matches!(flow, "all" | "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7") {
        return Err("invalid flow");
    }
    if phy.is_empty() {
        return Err("no such radio");
    }
    let path = format!("/sys/kernel/debug/ieee80211/{phy}/mt76/twt_teardown");
    std::fs::OpenOptions::new()
        .write(true)
        .truncate(true)
        .open(root.path(path))
        .map_err(|_| "this driver has no such thing")?
        .write_all(format!("{mac} {flow}\n").as_bytes())
        .map_err(|_| "no such agreement")?;
    Ok(json!({ "ok": true }))
}

/// `milkflint.wifi`.
pub fn objects_with(host: Host<impl Runner + 'static>) -> Vec<Object> {
    /// What `read` says of the radio asked about.
    fn about<R>(
        read: fn(&Root, &str) -> Value,
    ) -> impl Fn(
        Arc<Host<R>>,
        milkflint_ubus::Call,
        DeviceArgs,
    ) -> std::future::Ready<Result<Value, HandlerError>> {
        move |h, _, a| {
            let phy = radio(&h.root, a.device.as_deref());
            std::future::ready(Ok(reply(phy.map(|p| read(&h.root, &p)))))
        }
    }
    let host = Arc::new(host);
    let ok = |v: Value| std::future::ready(Ok::<_, HandlerError>(v));
    vec![
        Object::new("milkflint.wifi")
            .method_on(&host, "countries", NO_ARGS, move |h, _, ()| {
                ok(json!({ "countries": model::regdb_countries(&regdb(&h.root)) }))
            })
            .method_on(&host, "regulatory", COUNTRY, move |h, _, a: CountryArgs| {
                ok(reply(regulatory(&h.root, &a)))
            })
            .method_on(&host, "dfs", DEVICE, |h, _, a: DeviceArgs| async move {
                Ok::<_, HandlerError>(reply(dfs(&h, &a).await))
            })
            .method_on(&host, "radar", DEVICE, |h, _, a: DeviceArgs| async move {
                Ok::<_, HandlerError>(reply(radar(&h, &a).await))
            })
            .method_on(&host, "beamforming", DEVICE, about(beamforming))
            .method_on(&host, "spatial_reuse", DEVICE, about(spatial_reuse))
            .method_on(&host, "muru", DEVICE, about(muru))
            .method_on(&host, "twt", DEVICE, about(twt))
            .method_on(&host, "twt_end", TWT_END, move |h, _, a: TwtEndArgs| {
                ok(reply(twt_end(&h.root, &a)))
            }),
    ]
}

/// The feature's objects, on the router.
pub fn objects() -> Vec<Object> {
    objects_with(Host::system())
}

#[cfg(test)]
mod tests {
    use milkflint_sys::{FakeClock, FakeRunner, Output};
    use milkflint_ubus::testing::Served;

    use super::*;

    const DEBUG: &str = "/sys/kernel/debug/ieee80211/phy1";
    const STATION: &str = "02:00:00:00:00:01";

    /// A router with a 5 GHz radio, `phy1`, its access point `phy1-ap0`
    /// (up), and `eth0`, which has no radio.
    struct Router {
        _dir: tempfile::TempDir,
        root: Root,
        runner: FakeRunner,
    }

    impl Router {
        fn new(runner: FakeRunner) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let root = Root::at(dir.path());
            let router = Self {
                _dir: dir,
                root,
                runner,
            };
            router.write("/sys/class/ieee80211/phy1/name", "phy1\n");
            router.write("/sys/class/net/phy1-ap0/phy80211/name", "phy1\n");
            router.write("/sys/class/net/eth0/address", "\n");
            router.write("/var/run/hostapd/phy1-ap0", "");
            router
        }

        fn write(&self, path: &str, bytes: impl AsRef<[u8]>) {
            let path = self.root.path(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        }

        async fn serve(&self) -> Served {
            let host = Host::new(self.root.clone(), self.runner.clone(), FakeClock::new(0));
            Served::new(objects_with(host)).await.unwrap()
        }
    }

    async fn ask(bus: &Served, method: &str, args: Value) -> Value {
        bus.call("milkflint.wifi", method, args).await.unwrap()
    }

    async fn about(bus: &Served, method: &str, device: &str) -> Value {
        ask(bus, method, json!({ "device": device })).await
    }

    #[tokio::test]
    async fn a_device_is_a_radio_or_has_one() {
        let router = Router::new(FakeRunner::new());
        let bus = router.serve().await;
        for method in [
            "dfs",
            "radar",
            "beamforming",
            "spatial_reuse",
            "muru",
            "twt",
        ] {
            for bad in ["../phy1", "-x", ""] {
                let error = json!({ "error": "invalid device" });
                assert_eq!(about(&bus, method, bad).await, error, "{method} {bad}");
            }
        }
        for (device, running) in [
            ("phy1", true),
            ("phy1-ap0", true),
            ("eth0", false),
            ("gone", false),
        ] {
            let reply = about(&bus, "muru", device).await;
            assert_eq!(reply["running"], running, "{device}");
        }
        // a device without a radio has none of it
        assert_eq!(about(&bus, "dfs", "eth0").await, json!({ "mhz": [] }));
        assert_eq!(
            about(&bus, "beamforming", "eth0").await,
            json!({ "running": false, "vht": null, "he": null })
        );
        assert_eq!(
            about(&bus, "spatial_reuse", "eth0").await,
            json!({ "running": false, "mode": null, "control": null, "offset": null })
        );
        assert_eq!(
            about(&bus, "twt", "eth0").await,
            json!({ "running": false, "offered": false, "supported": false, "policy": null, "counters": null,
                    "agreements": [], "capable": [], "stations": 0 })
        );
    }

    #[tokio::test]
    async fn country_rules() {
        let router = Router::new(FakeRunner::new());
        let bus = router.serve().await;
        let rules =
            async |country: &str| ask(&bus, "regulatory", json!({ "country": country })).await;
        assert_eq!(
            ask(&bus, "countries", json!({})).await,
            json!({ "countries": [] })
        );
        assert_eq!(
            rules("GB").await,
            json!({ "error": "no rules for this country" })
        );
        // GB's collection is at 16 (4 words in): no rules, ETSI's radar rules
        router.write(REGDB, b"RGDB\0\0\0\x14GB\0\x04\0\0\0\0\x04\0\x02\0");
        assert_eq!(
            ask(&bus, "countries", json!({})).await,
            json!({ "countries": ["GB"] })
        );
        assert_eq!(
            rules("gb").await,
            json!({ "country": "GB", "dfs_region": "ETSI", "rules": [] })
        );
        for bad in ["G", "GBR", "é", "G-"] {
            assert_eq!(
                rules(bad).await,
                json!({ "error": "invalid country" }),
                "{bad}"
            );
        }
    }

    #[tokio::test]
    async fn radar_channels_and_the_log() {
        let runner = FakeRunner::new()
            .answer(
                "/usr/sbin/iw phy phy1 info",
                Output::ok("* 5260.0 MHz [52] (20.0 dBm) (radar detection)\n"),
            )
            .answer(
                "/usr/sbin/iw phy phy1 channels",
                Output::ok("* 5260 MHz [52]\n DFS state: usable\n"),
            );
        let router = Router::new(runner);
        let bus = router.serve().await;
        assert_eq!(about(&bus, "dfs", "phy1").await, json!({ "mhz": [5260] }));

        let line = |s: u32| {
            format!("Sun Nov 29 20:00:00 2026 [{s}.005] phy1-ap0: DFS-NOP-FINISHED freq=5260\n")
        };
        let old: String = (0..150).map(line).collect();
        let new: String = (150..300).map(line).collect();
        router.write(&format!("{}.old", kept::RADAR_LOG_RAM), old);
        // one odd byte hides nothing
        router.write(kept::RADAR_LOG_RAM, [b"\xff\n", new.as_bytes()].concat());
        let radar = about(&bus, "radar", "phy1-ap0").await;
        let events = radar["events"].as_array().unwrap();
        assert_eq!(events.len(), EVENTS);
        assert_eq!(
            (&events[0]["ms"], &events[199]["ms"]),
            (&json!(100_005), &json!(299_005))
        );
        assert_eq!(radar["logging"], true);
        assert_eq!(
            radar["channels"],
            json!([{ "mhz": 5260, "channel": 52, "state": "usable", "for_s": null }])
        );
        router.write(
            "/etc/config/milkflint",
            "config logs 'logs'\n\toption radar '0'\n",
        );
        assert_eq!(about(&bus, "radar", "phy1").await["logging"], false);
    }

    #[tokio::test]
    async fn what_the_access_points_run_with() {
        let router = Router::new(FakeRunner::new());
        let bus = router.serve().await;
        // a network's name may be any bytes
        router.write(
            "/var/run/hostapd-phy1.conf",
            b"ieee80211ac=1\nieee80211ax=1\nssid2=\"Caf\xe9\"\nvht_capab=[SU-BEAMFORMER][SOUNDING-DIMENSION-4]\nhe_su_beamformer=1\nhe_spr_sr_control=3\nhe_spr_non_srg_obss_pd_max_offset=20\n",
        );
        assert_eq!(
            about(&bus, "beamforming", "phy1").await,
            json!({
                "running": true,
                "vht": { "su_beamformer": true, "su_beamformee": false, "mu_beamformer": false, "mu_beamformee": false,
                         "sounding_dimensions": 4, "beamformee_antennas": null },
                "he": { "su_beamformer": true, "su_beamformee": false, "mu_beamformer": false },
            })
        );
        router.write(&format!("{DEBUG}/mt76/spatial_reuse"), "auto\n");
        assert_eq!(
            about(&bus, "spatial_reuse", "phy1").await,
            json!({ "running": true, "mode": "auto", "control": 3, "offset": 20 })
        );
        let none = json!({ "running": true, "supported": false, "ofdma_dl": null, "ofdma_ul": null, "mimo_dl": null, "mimo_ul": null });
        assert_eq!(about(&bus, "muru", "phy1").await, none);
        router.write(&format!("{DEBUG}/mt76/muru"), "ofdma_dl 1\nofdma_ul 0\n");
        assert_eq!(
            about(&bus, "muru", "phy1").await,
            json!({ "running": true, "supported": true, "ofdma_dl": true, "ofdma_ul": false, "mimo_dl": null, "mimo_ul": null })
        );
        // up, but without the file that says what with
        router.root.remove("/var/run/hostapd-phy1.conf");
        assert_eq!(
            about(&bus, "beamforming", "phy1").await,
            json!({ "running": false, "vht": null, "he": null })
        );
        // its access points gone, there's nothing to read
        router.root.remove("/var/run/hostapd/phy1-ap0");
        assert_eq!(about(&bus, "beamforming", "phy1").await["running"], false);
    }

    #[tokio::test]
    async fn target_wake_time() {
        let router = Router::new(FakeRunner::new());
        let bus = router.serve().await;
        let conf = "/var/run/hostapd-phy1.conf";
        router.write(conf, "ieee80211ax=1\n");
        let stations = format!("{DEBUG}/netdev:phy1-ap0/stations");
        router.write(
            &format!("{stations}/{STATION}/he_capa"),
            "HE-MAC-CAPS:\n\tTWT-REQ\n",
        );
        router.write(&format!("{stations}/02:00:00:00:00:02/he_capa"), "");
        router.write(
            &format!("{DEBUG}/mt76/twt_status"),
            "counters setup=3\nflow sta=x id=1\n",
        );
        let mut want = json!({ "running": true, "offered": true, "supported": false, "policy": null, "counters": null,
                               "agreements": [], "capable": [STATION], "stations": 2 });
        assert_eq!(about(&bus, "twt", "phy1").await, want);
        router.write(
            &format!("{DEBUG}/mt76/twt_policy"),
            "trigger on\nmax_flows 8\n",
        );
        want["supported"] = json!(true);
        want["policy"] = json!({ "trigger": "on", "max_flows": 8 });
        want["counters"] = json!({ "setup": 3 });
        want["agreements"] = json!([{ "sta": "x", "id": 1 }]);
        assert_eq!(about(&bus, "twt", "phy1").await, want);
        router.write(conf, "ieee80211ax=1\nhe_twt_responder=0\n");
        assert_eq!(about(&bus, "twt", "phy1").await["offered"], false);
    }

    #[tokio::test]
    async fn ending_an_agreement() {
        let router = Router::new(FakeRunner::new());
        let bus = router.serve().await;
        let end = async |device: &str, mac: &str, flow: &str| {
            let args = json!({ "device": device, "mac": mac, "flow": flow });
            ask(&bus, "twt_end", args).await
        };
        let error = |e: &str| json!({ "error": e });
        assert_eq!(end("a/b", STATION, "0").await, error("invalid device"));
        assert_eq!(end("phy1", "02:00", "0").await, error("invalid address"));
        for flow in ["8", "", "01", "ALL"] {
            assert_eq!(end("phy1", STATION, flow).await, error("invalid flow"));
        }
        assert_eq!(end("eth0", STATION, "0").await, error("no such radio"));
        assert_eq!(
            end("phy1", STATION, "0").await,
            error("this driver has no such thing")
        );
        let teardown = format!("{DEBUG}/mt76/twt_teardown");
        router.write(&teardown, "");
        assert_eq!(
            end("phy1-ap0", "02:00:00:00:00:0A", "all").await,
            json!({ "ok": true })
        );
        assert_eq!(
            router.root.read_or_empty(&teardown),
            "02:00:00:00:00:0a all\n"
        );
        // a full disk stands in for a driver that refuses
        if std::path::Path::new("/dev/full").exists() {
            router.root.remove(&teardown);
            std::os::unix::fs::symlink("/dev/full", router.root.path(&teardown)).unwrap();
            assert_eq!(end("phy1", STATION, "7").await, error("no such agreement"));
        }
    }
}
