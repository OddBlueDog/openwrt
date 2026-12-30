//! The keeper's Wi-Fi samples: each radio's devices, the channel, the TWT
//! and MU/OFDMA counters, and 802.11k (how a device hears us).

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use crate::logs::stations::Station;
use crate::netdevs;
use milkflint_core::uc;
use milkflint_sys::{Cmd, Output, Runner};
use serde_json::{Value, json};

use super::super::model::fmt::{int, int_of, ms_of_us, number, s_arg};
use super::super::model::rrm::{beacon, beacon_text, lm_text};
use super::super::model::wifi::{
    Counters, Delta, Extra, Sleep, airtime_of, band, channel_text, delta, mu_counters, mu_text,
    phy_queued, queued, sleep_of, station_text, survey, trouble_of, twt_count,
};
use super::keeper::{DEBUGFS, Keeper};

/// A ubus call's deadline (ucode's `connect(null, 5)`).
pub(crate) const CALL: Duration = Duration::from_secs(5);
/// How long a station dump may take.
const DUMP: Duration = Duration::from_secs(10);
/// iw's survey.
const IW: &str = "/usr/sbin/iw";
/// ethtool.
pub(crate) const ETHTOOL: &str = "/usr/sbin/ethtool";

/// A radio's AP interface at the last sample.
#[derive(Debug, Clone)]
pub(crate) struct Radio {
    pub(crate) dev: String,
    pub(crate) phy: String,
    pub(crate) bssid: String,
    /// A device line was written for it.
    pub(crate) active: bool,
}

/// A device to ask how it hears us.
#[derive(Debug, Clone)]
pub(crate) struct Ask {
    dev: String,
    mac: String,
    bssid: String,
    /// Set when it's having a hard time.
    why: Option<String>,
}

/// A device at the last sample (for a snapshot).
#[derive(Debug, Clone)]
pub(crate) struct StationSample {
    pub(crate) phy: String,
    pub(crate) dev: String,
    pub(crate) s: Station,
    pub(crate) d: Option<Delta>,
    pub(crate) fresh: bool,
    pub(crate) sleep: Option<Sleep>,
}

/// A device doing well is asked how it hears us this often, in seconds.
const ASK_EVERY: u64 = 600;

/// An interface name read from ubus or sysfs, safe in a path.
fn safe(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\0'])
}

impl<R: Runner + 'static> Keeper<R> {
    /// A station's debugfs file.
    fn station_file(&self, phy: &str, dev: &str, mac: &str, name: &str) -> Vec<u8> {
        self.bytes_of(&format!(
            "{DEBUGFS}/{phy}/netdev:{dev}/stations/{mac}/{name}"
        ))
    }

    /// The access points hostapd runs, from its ubus objects and sysfs:
    /// nothing asks the driver.
    async fn access_points(&self) -> Vec<Radio> {
        let objs = self
            .env
            .bus
            .list(Some("hostapd.*"))
            .await
            .unwrap_or_default();
        let mut out = Vec::new();
        for o in objs {
            let dev = o.path.strip_prefix("hostapd.").unwrap_or_default();
            if !safe(dev) {
                continue;
            }
            let phy = self
                .env
                .root
                .read_line(format!("/sys/class/net/{dev}/phy80211/name"))
                .unwrap_or_default();
            if phy.is_empty() {
                continue;
            }
            let bssid = self
                .env
                .root
                .read_line(format!("/sys/class/net/{dev}/address"))
                .unwrap_or_default()
                .to_ascii_lowercase();
            out.push(Radio {
                dev: dev.to_owned(),
                phy,
                bssid,
                active: false,
            });
        }
        out
    }

    /// An access point's devices from the kernel's station table (nl80211),
    /// its VLANs' devices with them.
    async fn station_dump(&self, dev: &str) -> Vec<Station> {
        let mut out = Vec::new();
        for netdev in netdevs::with_vlans(&self.env.root, dev) {
            out.extend(self.netdev_stations(&netdev).await);
        }
        out
    }

    /// One netdev's.
    async fn netdev_stations(&self, dev: &str) -> Vec<Station> {
        let Some(ifindex) = self
            .env
            .root
            .read_line(format!("/sys/class/net/{dev}/ifindex"))
            .and_then(|i| i.parse::<u32>().ok())
        else {
            return Vec::new();
        };
        let source = std::sync::Arc::clone(&self.env.stations);
        let job = tokio::task::spawn_blocking(move || source.stations(ifindex));
        match tokio::time::timeout(DUMP, job).await {
            Ok(Ok(Ok(list))) => list,
            _ => Vec::new(),
        }
    }

    /// A device's line, its files read now.
    pub(crate) fn station_line(&self, st: &StationSample) -> (&'static str, String) {
        let mac = &st.s.mac;
        let q = queued(&self.station_file(&st.phy, &st.dev, mac, "aql"));
        let held = int_of(super::super::model::fmt::trim(&self.station_file(
            &st.phy,
            &st.dev,
            mac,
            "num_ps_buf_frames",
        )));
        station_text(
            &st.dev,
            &st.s,
            st.d.as_ref(),
            &Extra {
                name: self.names.get(mac).map(String::as_str),
                queued: q,
                sleep: st.sleep.as_ref(),
                held,
                fresh: st.fresh,
            },
        )
    }

    fn named(&self, mac: &str) -> String {
        self.names
            .get(mac)
            .filter(|n| !n.is_empty())
            .map_or_else(|| mac.to_owned(), |n| format!("{mac} {n}"))
    }

    /// Each radio's devices: their lines in the Wi-Fi log, and the devices
    /// that got NO TX.
    pub(crate) async fn sample(&mut self, minute: bool) -> Vec<String> {
        let mut seen: HashMap<String, Counters> = HashMap::new();
        let mut notx = Vec::new();
        let t = self.mono();
        self.stations.clear();
        self.radios.clear();
        self.to_ask.clear();
        let aps = self.access_points().await;
        for mut radio in aps {
            let (dev, phy) = (radio.dev.clone(), radio.phy.clone());
            let list = self.station_dump(&dev).await;
            if minute && self.wifi_log.is_some() {
                // hostapd's own state: its channel, without asking the driver
                let status: Value = self
                    .env
                    .bus
                    .call_with_timeout(&format!("hostapd.{dev}"), "get_status", &json!({}), CALL)
                    .await
                    .unwrap_or_else(|_| json!({}));
                let freq = status.get("freq").filter(|f| !f.is_null());
                let ch = status
                    .get("channel")
                    .filter(|c| !c.is_null())
                    .map_or_else(|| "?".to_owned(), |c| s_arg(Some(c)));
                let q = phy_queued(&self.bytes_of(&format!("{DEBUGFS}/{phy}/aql_pending")));
                let n = list.len();
                let noise = self
                    .noises
                    .get(&dev)
                    .copied()
                    .flatten()
                    .filter(|v| *v != 0)
                    .map_or_else(String::new, |v| format!(", noise {v} dBm"));
                let qd = q.map_or_else(String::new, |q| {
                    format!(", queued {}", ms_of_us(super::super::model::fmt::dbl(q)))
                });
                let line = format!(
                    "{dev}: {} ch {ch}, {n} device{}{noise}{qd}",
                    band(freq.map_or(0.0, |f| number(Some(f)))),
                    if n == 1 { "" } else { "s" }
                );
                self.wifi_line("info", &line);
            }
            for s in list {
                let mac = s.mac.to_ascii_lowercase();
                let key = format!("{dev} {mac}");
                let sl = sleep_of(&self.station_file(&phy, &dev, &mac, "ps"));
                let air = airtime_of(&self.station_file(&phy, &dev, &mac, "airtime"));
                let _ = self.signals.insert(mac.clone(), s.signal);
                drop(self.homes.insert(mac.clone(), dev.clone()));
                let cur = Counters::new(&s, sl.as_ref(), air, t);
                let d = delta(&cur, self.prev.get(&key));
                let _ = seen.insert(key, cur);
                let fresh = d.is_none();
                if d.is_some_and(|d| d.no_tx()) {
                    notx.push(format!("{dev} {}", self.named(&mac)));
                }
                let why = trouble_of(d.as_ref(), &s);
                if why.is_some() || d.is_some_and(|d| d.moved()) {
                    self.to_ask.push(Ask {
                        dev: dev.clone(),
                        mac: mac.clone(),
                        bssid: radio.bssid.clone(),
                        why,
                    });
                }
                let st = StationSample {
                    phy: phy.clone(),
                    dev: dev.clone(),
                    s: Station { mac, ..s },
                    d,
                    fresh,
                    sleep: sl,
                };
                let quiet = !minute && d.is_none_or(|d| d.idle());
                if self.wifi_log.is_some() && !quiet {
                    let (level, line) = self.station_line(&st);
                    self.wifi_line(level, &line);
                    radio.active = true;
                }
                self.stations.push(st);
            }
            self.radios.push(radio);
        }
        self.prev = seen;
        if minute {
            self.forget_departed();
        }
        notx
    }

    /// What's kept of the devices here now and of those asked lately, whose
    /// answers may still come; the others' goes, as phones come back with
    /// another address and guests don't come back.
    fn forget_departed(&mut self) {
        let now = self.now();
        let asked = &mut self.rrm.asked;
        asked.retain(|_, (t, _)| now.abs_diff(*t) < ASK_EVERY);
        let here: HashSet<&str> = self.stations.iter().map(|st| st.s.mac.as_str()).collect();
        let keep = |mac: &str| here.contains(mac) || asked.contains_key(mac);
        self.signals.retain(|mac, _| keep(mac));
        self.homes.retain(|mac, _| keep(mac));
    }

    /// The channel's survey (iw asks the firmware for its counters).
    async fn survey(&self, dev: &str) -> Option<super::super::model::wifi::Survey> {
        let out = self
            .env
            .run(
                Cmd::new(IW)
                    .args(["dev", dev, "survey", "dump"])
                    .timeout(CALL),
            )
            .await?;
        survey(&out.stdout)
    }

    /// Per radio, after its devices: how busy the channel was, and once a
    /// minute its TWT agreements and its MU/OFDMA counters over the minute.
    pub(crate) async fn radio_lines(&mut self, minute: bool) {
        let radios = self.radios.clone();
        for r in radios {
            if self.args.channel {
                let sv = self.survey(&r.dev).await;
                let ct = channel_text(self.chan_prev.get(&r.dev), sv.as_ref());
                if let Some(sv) = sv {
                    let _ = self.noises.insert(r.dev.clone(), sv.noise());
                    let _ = self.chan_prev.insert(r.dev.clone(), sv);
                }
                if let Some(ct) = ct
                    && (r.active || minute)
                {
                    self.wifi_line("info", &format!("{}: {ct}", r.dev));
                }
            }
            if !minute {
                continue;
            }
            let twt = twt_count(&self.bytes_of(&format!("{DEBUGFS}/{}/mt76/twt_stats", r.phy)));
            if twt > 0 {
                self.wifi_line(
                    "info",
                    &format!(
                        "{}: {twt} TWT agreement{} (devices that sleep on a schedule)",
                        r.dev,
                        if twt == 1 { "" } else { "s" }
                    ),
                );
            }
            if !self.args.mu {
                continue;
            }
            // the AP interface's ethtool stats, which only read the
            // driver's copy; ethtool needs rtnl, hence a bounded job
            let out = self
                .bounded(
                    vec![(
                        String::new(),
                        Cmd::new(ETHTOOL).args(["-S", r.dev.as_str()]),
                    )],
                    3000,
                )
                .await;
            let mu = out.and_then(|o| o.get("").and_then(|t| mu_counters(&t.stdout)));
            let mt = mu_text(self.mu_prev.get(&r.dev), mu.as_ref());
            if let Some(mu) = mu {
                drop(self.mu_prev.insert(r.dev.clone(), mu));
            }
            if let Some(mt) = mt {
                self.wifi_line("info", &format!("{} in the last minute: {mt}", r.dev));
            }
        }
    }

    /// The answers since the last sample: link measurements from hostapd's
    /// notifications, beacon reports from its log lines.
    pub(crate) fn rrm_replies(&mut self) {
        let events = std::mem::take(&mut self.rrm.events);
        for ev in events {
            let mac = match ev.get("address") {
                None | Some(Value::Null) => String::new(),
                Some(a) => uc::template(Some(a)).to_ascii_lowercase(),
            };
            if mac.is_empty() {
                continue;
            }
            let dev = self
                .rrm
                .asked
                .get(&mac)
                .map(|(_, d)| d.clone())
                .or_else(|| self.homes.get(&mac).cloned())
                .unwrap_or_else(|| "?".to_owned());
            let num = |k: &str| ev.get(k).and_then(Value::as_f64);
            #[allow(clippy::cast_precision_loss, reason = "a dBm value")]
            let ours = self.signals.get(&mac).copied().flatten().map(|v| v as f64);
            let heard = lm_text(num("rcpi"), num("rsni"), ours);
            let line = format!(
                "{dev} {}: says it hears us at {heard} (link measurement)",
                self.named(&mac)
            );
            self.wifi_line("info", &line);
        }
        let lines = std::mem::take(&mut self.beacon_lines);
        for l in lines {
            let Some(b) = beacon(&l) else {
                continue;
            };
            let line = format!("{} {}: {}", b.dev, self.named(&b.mac), beacon_text(&b));
            self.wifi_line("info", &line);
        }
    }

    /// A radio's devices' RM Enabled Capabilities, from hostapd.
    pub(crate) async fn rrm_caps(&mut self, dev: &str) {
        let reply: Value = self
            .env
            .bus
            .call_with_timeout(&format!("hostapd.{dev}"), "get_clients", &json!({}), CALL)
            .await
            .unwrap_or(Value::Null);
        let mut caps = HashMap::new();
        if let Some(clients) = reply.get("clients").and_then(Value::as_object) {
            for (mac, c) in clients {
                let first = c.get("rrm").and_then(|r| r.get(0)).filter(|v| !v.is_null());
                let _ = caps.insert(
                    mac.to_ascii_lowercase(),
                    first.map_or(0, |v| int(number(Some(v)))),
                );
            }
        }
        drop(self.rrm.caps.insert(dev.to_owned(), caps));
    }

    /// Asks a device how it hears us, if it can answer and wasn't asked
    /// lately (once a minute while it has a hard time, else every 10).
    pub(crate) async fn rrm_ask(&mut self, a: &Ask) {
        let caps = self
            .rrm
            .caps
            .get(&a.dev)
            .and_then(|c| c.get(&a.mac))
            .copied()
            .unwrap_or(0);
        let now = self.now();
        let wait = if a.why.is_some() { 60 } else { ASK_EVERY };
        let recent = self
            .rrm
            .asked
            .get(&a.mac)
            .is_some_and(|(t, _)| now.abs_diff(*t) < wait);
        if caps & 0x41 == 0 || recent {
            return;
        }
        let obj = format!("hostapd.{}", a.dev);
        let args = if caps & 1 != 0 {
            ("link_measurement_req", json!({ "addr": a.mac }))
        } else {
            (
                "rrm_beacon_req",
                json!({ "addr": a.mac, "mode": 2, "op_class": 0, "channel": 255, "duration": 0, "bssid": a.bssid }),
            )
        };
        drop(
            self.env
                .bus
                .call_with_timeout::<_, Value>(&obj, args.0, &args.1, CALL)
                .await,
        );
        let asked_at = self.now();
        drop(
            self.rrm
                .asked
                .insert(a.mac.clone(), (asked_at, a.dev.clone())),
        );
        if let Some(why) = &a.why {
            let line = format!(
                "{} {}: asked how it hears us ({why})",
                a.dev,
                self.named(&a.mac)
            );
            self.wifi_line("info", &line);
        }
    }

    /// Runs `cmds` (one after another) as a bounded job, waiting up to `ms`
    /// for them: their outputs by name, or `None` (a job still running
    /// from before, or this one past its time).
    pub(crate) async fn bounded(
        &mut self,
        cmds: Vec<(String, Cmd)>,
        ms: u64,
    ) -> Option<HashMap<String, Output>> {
        if let Some(h) = &self.job.pending {
            if !h.is_finished() {
                return None;
            }
            self.job.pending = None;
        }
        let runner = std::sync::Arc::clone(&self.env.runner);
        let mut handle = tokio::spawn(async move {
            let mut out = HashMap::new();
            for (name, cmd) in cmds {
                // stuck on the kernel's lock, it's waited for, not killed
                // soon: a new job starts only once it's done
                let got = runner
                    .run(cmd.timeout(Duration::from_secs(120)))
                    .await
                    .unwrap_or_default();
                drop(out.insert(name, got));
            }
            out
        });
        let waited = tokio::time::timeout(Duration::from_millis(ms), &mut handle).await;
        let now = self.env.steady();
        let Ok(ended) = waited else {
            self.job.pending = Some(handle);
            if self.job.stuck.is_none() {
                self.job.stuck = Some(now);
                let line = format!(
                    "RTNL tc and ethtool haven't answered within {} s: the kernel's network lock may be stuck (no CAKE numbers until they do)",
                    ms / 1000
                );
                self.debug_line("warn", "counters", &line);
            }
            return None;
        };
        if let Some(since) = self.job.stuck.take() {
            let after = super::super::model::fmt::span(now.saturating_sub(since));
            let line = format!("RTNL tc and ethtool answer again, after {after}");
            self.debug_line("warn", "counters", &line);
        }
        ended.ok()
    }
}
