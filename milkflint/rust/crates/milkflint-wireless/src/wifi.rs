//! Feature "wifi": `milkflint.wifi`, what the Radios & SSIDs and Wi-Fi
//! driver pages read.
//!
//! Which of a radio's channels need radar detection (iwinfo's list doesn't
//! say, `iw phy` does), the radar log and those channels' state now, the
//! country rules, and what its access points run with (beamforming, spatial
//! reuse, multi-user, Target Wake Time). Replaces `features/wifi/rpcd.uc`
//! and `bin/radar-log` ([`radar_log`]); the driver-flag scripts (`wifi-muru`,
//! `wifi-spr`, `wifi-twt`) stay shell.
//!
//! One difference on purpose: `twt_end` writes the driver's file unbuffered,
//! so a teardown the driver refuses says so (the plugin's buffered write
//! said ok and lost the error at close).

pub mod model;

use std::io::Write as _;
use std::sync::Arc;
use std::time::Duration;

use milkflint_core::uc;
use milkflint_sys::kept::{self, RADAR_LOG, RADAR_LOG_RAM};
use milkflint_sys::uci::Uci;
use milkflint_sys::{Cmd, Root, Runner, SystemRunner};
use milkflint_ubus::{ArgType, Bus, HandlerError, NO_ARGS, Object, Policy};
use serde::Deserialize;
use serde_json::{Value, json};

/// The kernel's regulatory database (wireless-regdb).
pub const REGDB: &str = "/lib/firmware/regulatory.db";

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

#[derive(Debug)]
struct Wifi<R> {
    root: Root,
    runner: R,
}

impl<R: Runner> Wifi<R> {
    fn read(&self, path: impl AsRef<std::path::Path>) -> Option<String> {
        self.root.read(path).ok().flatten()
    }

    /// A radio (phy), or the radio behind a Wi-Fi interface.
    fn phy_of(&self, dev: &str) -> Option<String> {
        let phy = if self
            .root
            .read_bytes(format!("/sys/class/ieee80211/{dev}/name"))
            .ok()
            .flatten()
            .is_some()
        {
            dev.to_owned()
        } else {
            uc::trim(
                &self
                    .read(format!("/sys/class/net/{dev}/phy80211/name"))
                    .unwrap_or_default(),
            )
            .to_owned()
        };
        model::device_name(&phy).then_some(phy)
    }

    /// An access point of `phy` is up: its hostapd control socket.
    fn running(&self, phy: &str) -> bool {
        let prefix = format!("{phy}-");
        self.root
            .list("/var/run/hostapd")
            .iter()
            .any(|s| s.starts_with(&prefix))
    }

    fn conf(&self, phy: &str, running: bool) -> String {
        if running {
            self.read(format!("/var/run/hostapd-{phy}.conf"))
                .unwrap_or_default()
        } else {
            String::new()
        }
    }

    async fn iw(&self, phy: &str, what: &str) -> String {
        let cmd = Cmd::new("/usr/sbin/iw")
            .args(["phy", phy, what])
            .timeout(Duration::from_secs(10));
        self.runner
            .run(cmd)
            .await
            .map_or_else(|_| String::new(), |o| o.stdout_text())
    }

    fn regulatory(&self, a: &CountryArgs) -> Value {
        let c = a
            .country
            .as_deref()
            .unwrap_or_default()
            .to_ascii_uppercase();
        if c.len() != 2
            || !c
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
        {
            return json!({ "error": "invalid country" });
        }
        let db = self
            .root
            .read_bytes(REGDB)
            .ok()
            .flatten()
            .unwrap_or_default();
        model::regdb_rules(&db, &c)
            .unwrap_or_else(|| json!({ "error": "no rules for this country" }))
    }

    async fn dfs(&self, phy: Option<String>) -> Value {
        let Some(phy) = phy else {
            return json!({ "mhz": [] });
        };
        json!({ "mhz": model::radar_mhz(&self.iw(&phy, "info").await) })
    }

    async fn radar(&self, phy: Option<String>) -> Value {
        let log = kept::radar_log(&self.root);
        let mut events: Vec<Value> = [format!("{log}.old"), log.to_owned()]
            .iter()
            .flat_map(|p| {
                self.read(p)
                    .unwrap_or_default()
                    .split('\n')
                    .filter_map(model::radar_event)
                    .collect::<Vec<_>>()
            })
            .collect();
        let keep = events.len().saturating_sub(200);
        drop(events.drain(..keep));
        let milkflint = Uci::new(self.root.clone()).load("milkflint").ok().flatten();
        let logging = milkflint
            .as_ref()
            .and_then(|p| p.get("logs", "radar"))
            .and_then(|v| v.as_str())
            != Some("0");
        let channels = match phy {
            Some(p) => model::dfs_channels(&self.iw(&p, "channels").await),
            None => Vec::new(),
        };
        json!({ "events": events, "logging": logging, "channels": channels })
    }

    fn beamforming(&self, phy: Option<String>) -> Value {
        let conf = phy
            .filter(|p| self.running(p))
            .and_then(|p| self.read(format!("/var/run/hostapd-{p}.conf")));
        let Some(conf) = conf else {
            return json!({ "running": false, "vht": null, "he": null });
        };
        let opt = model::conf_options(&conf);
        let is = |k: &str| opt.get(k).and_then(Value::as_str) == Some("1");
        let vhtcap = opt
            .get("vht_capab")
            .and_then(Value::as_str)
            .unwrap_or_default();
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

    fn spatial_reuse(&self, phy: Option<String>) -> Value {
        let Some(phy) = phy else {
            return json!({ "running": false, "mode": null, "control": null, "offset": null });
        };
        let running = self.running(&phy);
        let conf = self.conf(&phy, running);
        let mode = self
            .read(format!(
                "/sys/kernel/debug/ieee80211/{phy}/mt76/spatial_reuse"
            ))
            .unwrap_or_default();
        let mode = uc::trim(&mode);
        json!({
            "running": running,
            "mode": (!mode.is_empty()).then_some(mode),
            "control": model::conf_number(&conf, "he_spr_sr_control"),
            "offset": model::conf_number(&conf, "he_spr_non_srg_obss_pd_max_offset"),
        })
    }

    fn muru(&self, phy: Option<String>) -> Value {
        let none = json!({ "running": false, "supported": false, "ofdma_dl": null, "ofdma_ul": null, "mimo_dl": null, "mimo_ul": null });
        let Some(phy) = phy else { return none };
        let running = self.running(&phy);
        let Some(text) = self.read(format!("/sys/kernel/debug/ieee80211/{phy}/mt76/muru")) else {
            return json!({ "running": running, "supported": false, "ofdma_dl": null, "ofdma_ul": null, "mimo_dl": null, "mimo_ul": null });
        };
        let mut out = serde_json::Map::new();
        let _: Option<Value> = out.insert("running".to_owned(), json!(running));
        let _: Option<Value> = out.insert("supported".to_owned(), json!(true));
        out.extend(model::muru_flags(&text));
        Value::Object(out)
    }

    fn twt(&self, phy: Option<String>) -> Value {
        let Some(phy) = phy else {
            return json!({ "running": false, "offered": false, "supported": false, "policy": null, "counters": null,
                           "agreements": [], "capable": [], "stations": 0 });
        };
        let running = self.running(&phy);
        let conf = self.conf(&phy, running);
        let base = format!("/sys/kernel/debug/ieee80211/{phy}");
        let offered = running
            && model::conf_line_starts(&conf, "ieee80211ax=1")
            && !model::conf_line_starts(&conf, "he_twt_responder=0");
        let mut capable = Vec::new();
        let mut stations = 0_u32;
        for dir in self
            .root
            .list(&base)
            .into_iter()
            .filter(|d| d.starts_with("netdev:"))
        {
            for mac in self.root.list(format!("{base}/{dir}/stations")) {
                stations = stations.saturating_add(1);
                if self
                    .read(format!("{base}/{dir}/stations/{mac}/he_capa"))
                    .is_some_and(|c| c.contains("TWT-REQ"))
                {
                    capable.push(mac);
                }
            }
        }
        let Some(policy) = self.read(format!("{base}/mt76/twt_policy")) else {
            return json!({ "running": running, "offered": offered, "supported": false, "policy": null, "counters": null,
                           "agreements": [], "capable": capable, "stations": stations });
        };
        let (counters, agreements) = model::twt_status(
            &self
                .read(format!("{base}/mt76/twt_status"))
                .unwrap_or_default(),
        );
        json!({
            "running": running, "offered": offered, "supported": true, "policy": model::twt_policy(&policy),
            "counters": counters, "agreements": agreements, "capable": capable, "stations": stations,
        })
    }

    fn twt_end(&self, a: &TwtEndArgs) -> Value {
        if !a.device.as_deref().is_some_and(model::device_name) {
            return json!({ "error": "invalid device" });
        }
        let mac_ok = a.mac.as_deref().is_some_and(|m| {
            m.len() == 17
                && m.bytes().enumerate().all(|(i, b)| {
                    if i % 3 == 2 {
                        b == b':'
                    } else {
                        b.is_ascii_digit() || (b'a'..=b'f').contains(&b)
                    }
                })
        });
        if !mac_ok {
            return json!({ "error": "invalid address" });
        }
        let flow = a.flow.as_deref().unwrap_or_default();
        if flow != "all" && !(flow.len() == 1 && flow.bytes().all(|b| (b'0'..=b'7').contains(&b))) {
            return json!({ "error": "invalid flow" });
        }
        let Some(phy) = self.phy_of(a.device.as_deref().unwrap_or_default()) else {
            return json!({ "error": "no such radio" });
        };
        let path = self.root.path(format!(
            "/sys/kernel/debug/ieee80211/{phy}/mt76/twt_teardown"
        ));
        let Ok(mut f) = std::fs::OpenOptions::new()
            .write(true)
            .truncate(true)
            .open(path)
        else {
            return json!({ "error": "this driver has no such thing" });
        };
        let line = format!("{} {flow}\n", a.mac.as_deref().unwrap_or_default());
        match f.write_all(line.as_bytes()) {
            Ok(()) => json!({ "ok": true }),
            Err(_) => json!({ "error": "no such agreement" }),
        }
    }

    /// The device argument checked, and its phy (`Err` answers the call).
    fn device(&self, a: &DeviceArgs) -> Result<Option<String>, Value> {
        let dev = a
            .device
            .as_deref()
            .filter(|d| model::device_name(d))
            .ok_or_else(|| json!({ "error": "invalid device" }))?;
        Ok(self.phy_of(dev))
    }
}

/// `milkflint.wifi`.
pub fn objects_with<R: Runner + 'static>(root: Root, runner: R) -> Vec<Object> {
    let wifi = Arc::new(Wifi { root, runner });
    let ok = |v: Value| Ok::<_, HandlerError>(v);
    vec![
        Object::new("milkflint.wifi")
            .method_on(&wifi, "countries", NO_ARGS, move |w, _, ()| async move {
                let db = w.root.read_bytes(REGDB).ok().flatten().unwrap_or_default();
                ok(json!({ "countries": model::regdb_countries(&db) }))
            })
            .method_on(
                &wifi,
                "regulatory",
                COUNTRY,
                move |w, _, a: CountryArgs| async move { ok(w.regulatory(&a)) },
            )
            .method_on(
                &wifi,
                "dfs",
                DEVICE,
                move |w, _, a: DeviceArgs| async move {
                    ok(match w.device(&a) {
                        Ok(phy) => w.dfs(phy).await,
                        Err(e) => e,
                    })
                },
            )
            .method_on(
                &wifi,
                "radar",
                DEVICE,
                move |w, _, a: DeviceArgs| async move {
                    ok(match w.device(&a) {
                        Ok(phy) => w.radar(phy).await,
                        Err(e) => e,
                    })
                },
            )
            .method_on(
                &wifi,
                "beamforming",
                DEVICE,
                move |w, _, a: DeviceArgs| async move {
                    ok(w.device(&a).map_or_else(|e| e, |p| w.beamforming(p)))
                },
            )
            .method_on(
                &wifi,
                "spatial_reuse",
                DEVICE,
                move |w, _, a: DeviceArgs| async move {
                    ok(w.device(&a).map_or_else(|e| e, |p| w.spatial_reuse(p)))
                },
            )
            .method_on(
                &wifi,
                "muru",
                DEVICE,
                move |w, _, a: DeviceArgs| async move {
                    ok(w.device(&a).map_or_else(|e| e, |p| w.muru(p)))
                },
            )
            .method_on(
                &wifi,
                "twt",
                DEVICE,
                move |w, _, a: DeviceArgs| async move {
                    ok(w.device(&a).map_or_else(|e| e, |p| w.twt(p)))
                },
            )
            .method_on(
                &wifi,
                "twt_end",
                TWT_END,
                move |w, _, a: TwtEndArgs| async move { ok(w.twt_end(&a)) },
            ),
    ]
}

/// The feature's objects, on the router.
pub fn objects() -> Vec<Object> {
    objects_with(Root::system(), SystemRunner)
}

/// The time of a radar log's last line, ms (0 for none), so a restart
/// doesn't write again the lines of this boot still in logread's buffer.
fn last_ms(text: &str) -> i64 {
    let last = uc::trim(text).rsplit('\n').next().unwrap_or_default();
    last_ms_scan(last)
}

/// The first `[digits.digits]` of a line (`/\[([0-9]+)\.([0-9]+)\]/`), ms.
fn last_ms_scan(line: &str) -> i64 {
    let int = |t: &str| uc::int_text(t).unwrap_or(0);
    for (at, _) in line.match_indices('[') {
        let rest = line.get(at.saturating_add(1)..).unwrap_or_default();
        let s = rest.bytes().take_while(u8::is_ascii_digit).count();
        let Some(frac) = rest.get(s..).and_then(|r| r.strip_prefix('.')) else {
            continue;
        };
        let ms = frac.bytes().take_while(u8::is_ascii_digit).count();
        if s > 0 && ms > 0 && frac.as_bytes().get(ms) == Some(&b']') {
            return int(rest.get(..s).unwrap_or_default())
                .saturating_mul(1000)
                .saturating_add(int(frac.get(..ms).unwrap_or_default()));
        }
    }
    0
}

/// A system log line radar-log keeps, as its line in the radar log.
///
/// `None` for any other (`/^(.{24}) \[([0-9]+)\.([0-9]+)\] [a-z]+\.[a-z]+
/// (hostapd|radar-scan): ([A-Za-z0-9_.-]+): (DFS-[A-Z-]+.*|interface state
/// DFS->.*)$/`), with its time (ms).
pub fn radar_line(line: &[u8]) -> Option<(i64, Vec<u8>)> {
    let ctime = line.get(..24)?;
    let rest = line.get(24..)?.strip_prefix(b" [")?;
    let s = rest.iter().take_while(|c| c.is_ascii_digit()).count();
    let rest2 = rest.get(s..)?.strip_prefix(b".")?;
    let ms = rest2.iter().take_while(|c| c.is_ascii_digit()).count();
    let mut tail = rest2.get(ms..)?.strip_prefix(b"] ")?;
    if s == 0 || ms == 0 {
        return None;
    }
    // facility.level
    let fac = tail.iter().take_while(|c| c.is_ascii_lowercase()).count();
    tail = tail.get(fac..)?.strip_prefix(b".")?;
    let lvl = tail.iter().take_while(|c| c.is_ascii_lowercase()).count();
    tail = tail.get(lvl..)?.strip_prefix(b" ")?;
    if fac == 0 || lvl == 0 {
        return None;
    }
    tail = tail
        .strip_prefix(b"hostapd: ")
        .or_else(|| tail.strip_prefix(b"radar-scan: "))?;
    let iface = tail
        .iter()
        .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.' | b'-'))
        .count();
    let event = tail.get(iface..)?.strip_prefix(b": ")?;
    let dfs = event.strip_prefix(b"DFS-").is_some_and(|e| {
        e.first()
            .is_some_and(|c| c.is_ascii_uppercase() || *c == b'-')
    });
    if iface == 0 || !(dfs || event.starts_with(b"interface state DFS->")) {
        return None;
    }
    let text = |x: &[u8]| String::from_utf8_lossy(x).into_owned();
    let secs = uc::int_text(&text(rest.get(..s)?)).unwrap_or(0);
    let millis = uc::int_text(&text(rest2.get(..ms)?)).unwrap_or(0);
    let mut out = Vec::with_capacity(line.len());
    out.extend_from_slice(ctime);
    out.extend_from_slice(b" [");
    out.extend_from_slice(rest.get(..s)?);
    out.push(b'.');
    out.extend_from_slice(rest2.get(..ms)?);
    out.extend_from_slice(b"] ");
    out.extend_from_slice(tail.get(..iface)?);
    out.extend_from_slice(b": ");
    out.extend_from_slice(event);
    out.push(b'\n');
    Some((secs.saturating_mul(1000).saturating_add(millis), out))
}

/// The radar log's folder, the other place's log moved into it first (the
/// Logs page's Keep after a restart changed: procd starts radar-log again
/// then, as its init script passes the switch).
fn radar_log_here(root: &Root) -> &'static str {
    let log = kept::radar_log(root);
    let other = if log == RADAR_LOG {
        RADAR_LOG_RAM
    } else {
        RADAR_LOG
    };
    let folder = |p: &'static str| p.rsplit_once('/').map_or(p, |(d, _)| d);
    if let Err(e) = kept::move_files(root, folder(other), folder(log)) {
        tracing::warn!("{} to {}: {e}", folder(other), folder(log));
    }
    log
}

/// `radar-log`: keeps hostapd's radar events (and the radar scan's).
///
/// In the radar log ([`kept::radar_log`]: in RAM unless the logs are kept
/// after a restart), up to 64 KB, then `.old`. Runs until logread stops
/// (logd restarted): procd starts it again.
pub async fn radar_log(_bus: &Bus) -> u8 {
    const MAX: u64 = 65_536;
    let root = Root::system();
    let log = radar_log_here(&root);
    if let Some((dir, _)) = log.rsplit_once('/') {
        std::fs::create_dir_all(root.path(dir)).unwrap_or(());
    }
    let since = last_ms(&root.read(log).ok().flatten().unwrap_or_default()).max(last_ms(
        &root
            .read(format!("{log}.old"))
            .ok()
            .flatten()
            .unwrap_or_default(),
    ));
    let path = root.path(log);
    let open = || {
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
    };
    let Ok(mut out) = open() else {
        tracing::error!("can't open {log}");
        return 1;
    };
    let cmd = Cmd::new("/sbin/logread").args(["-f", "-t", "-l", "1000000", "-e", "DFS-"]);
    let Ok(mut lines) = SystemRunner.raw_lines(cmd) else {
        tracing::error!("can't follow the system log");
        return 1;
    };
    while let Some(line) = lines.next().await {
        let Some((ms, kept)) = radar_line(&line).filter(|(ms, _)| *ms > since) else {
            continue;
        };
        let _ = ms;
        if out.write_all(&kept).is_err() {
            tracing::error!("can't write {log}");
        }
        if std::fs::metadata(&path).map_or(0, |m| m.len()) >= MAX {
            std::fs::rename(&path, root.path(format!("{log}.old"))).unwrap_or(());
            match open() {
                Ok(f) => out = f,
                Err(_) => return 1,
            }
        }
    }
    0
}

#[cfg(test)]
#[allow(
    clippy::panic_in_result_fn,
    clippy::let_underscore_must_use,
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    reason = "tests"
)]
mod tests {
    use super::*;

    #[test]
    fn the_radar_log_follows_the_logs_switch() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        // left on the storage by an older image: moved to RAM, as a router comes
        std::fs::create_dir_all(root.path("/root/milkflint-wifi")).unwrap();
        std::fs::write(root.path(RADAR_LOG), "a\n").unwrap();
        std::fs::write(root.path(format!("{RADAR_LOG}.old")), "old\n").unwrap();
        assert_eq!(radar_log_here(&root), RADAR_LOG_RAM);
        assert_eq!(root.read(RADAR_LOG_RAM).unwrap().as_deref(), Some("a\n"));
        assert_eq!(
            root.read(format!("{RADAR_LOG_RAM}.old"))
                .unwrap()
                .as_deref(),
            Some("old\n")
        );
        assert!(!root.exists("/root/milkflint-wifi"));
        // the logs kept after a restart: back on the storage
        std::fs::create_dir_all(root.path("/etc/config")).unwrap();
        std::fs::write(
            root.path("/etc/config/milkflint"),
            "config logs 'logs'\n\toption persist '1'\n",
        )
        .unwrap();
        assert_eq!(radar_log_here(&root), RADAR_LOG);
        assert_eq!(root.read(RADAR_LOG).unwrap().as_deref(), Some("a\n"));
        assert!(!root.exists("/tmp/milkflint-wifi"));
    }

    #[test]
    fn radar_lines_kept() {
        let l = b"Sun Nov 29 20:00:00 2026 [1792851635.123] daemon.notice hostapd: phy1-ap0: DFS-CAC-START freq=5260 chan=52";
        let (ms, kept) = radar_line(l).unwrap();
        assert_eq!(ms, 1_792_851_635_123);
        assert_eq!(kept, b"Sun Nov 29 20:00:00 2026 [1792851635.123] phy1-ap0: DFS-CAC-START freq=5260 chan=52\n");
        let scan = b"Sun Nov 29 20:00:00 2026 [1.5] user.notice radar-scan: radarscan0: DFS-SCAN-END freq=5260";
        assert!(radar_line(scan).is_some());
        let left = b"Sun Nov 29 20:00:00 2026 [1.5] daemon.notice hostapd: phy1-ap0: interface state DFS->DISABLED";
        assert!(radar_line(left).is_some());
        for other in [
            &b"Sun Nov 29 20:00:00 2026 [1.5] daemon.notice dnsmasq: phy1-ap0: DFS-CAC-START"[..],
            b"Sun Nov 29 20:00:00 2026 [1.5] daemon.notice hostapd: phy1-ap0: DFS-cac",
            b"Sun Nov 29 20:00:00 2026 [1.5] daemon.notice hostapd: phy1 ap0: DFS-CAC-START",
            b"short",
        ] {
            assert_eq!(
                radar_line(other),
                None,
                "{}",
                String::from_utf8_lossy(other)
            );
        }
        assert_eq!(
            last_ms("a [1.5] b\nSun Nov 29 20:00:00 2026 [12.034] x\n\n"),
            12_034
        );
        assert_eq!(last_ms(""), 0);
        assert_eq!(last_ms("x [y] [7.1] z"), 7001);
    }
}
